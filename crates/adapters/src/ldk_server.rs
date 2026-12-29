use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use boltyard_core::{
    Balance, Capabilities, Channel, ChannelState, ConnectInfo, ContainerSpec, Driver, Error,
    Invoice, LightningNode, Login, NodeAccess, NodeContext, NodeInfo, NodeSpec, Offer, Payment,
    Result, Startup,
};
use ldk_server_client::{
    client::LdkServerClient,
    error::{LdkServerError, LdkServerErrorCode},
    ldk_server_grpc::{
        api::{
            Bolt11ReceiveRequest, Bolt11SendRequest, Bolt12ReceiveRequest, Bolt12SendRequest,
            CloseChannelRequest, ConnectPeerRequest, DecodeOfferRequest, ForceCloseChannelRequest,
            GetBalancesRequest, GetNodeInfoRequest, GetPaymentDetailsRequest, ListChannelsRequest,
            OnchainReceiveRequest, OpenChannelRequest, open_channel_request,
        },
        types::{
            Bolt11InvoiceDescription, PaymentStatus, bolt11_invoice_description, offer_amount,
            payment_kind,
        },
    },
};
use tokio::time::{Instant, sleep};

use crate::{P2P_PORT, bitcoind, connect};

const GRPC_PORT: u16 = 3536;
const DATA_DIR: &str = "/data";
const PAYMENT_TIMEOUT: Duration = Duration::from_secs(60);
const INVOICE_EXPIRY_SECS: u32 = 3600;

pub struct LdkServer;

#[async_trait]
impl Driver for LdkServer {
    fn capabilities(&self, _spec: &NodeSpec) -> Capabilities {
        Capabilities {
            create_offers: true,
            pay_offers: true,
            splicing: true,
            // It has them, but Boltyard does not use them yet.
            hold_invoices: false,
            remote_port: None,
            lnc: false,
            lnc_built_in: false,
        }
    }

    fn startup(&self) -> Startup {
        let mut options: Vec<String> = [
            "--node-network=regtest",
            "--node-alias={{name}}",
            // Otherwise an unfunded node rejects every inbound anchor channel. Raise it to test
            // realistic force-close fee bumping.
            "--node-anchor-per-channel-reserve-sats=0",
            "--log-to-file=false",
        ]
        .map(String::from)
        .into();
        options.extend([
            format!("--node-listening-addresses=0.0.0.0:{P2P_PORT}"),
            format!("--node-announcement-addresses={{{{name}}}}:{P2P_PORT}"),
            format!("--node-grpc-service-address=0.0.0.0:{GRPC_PORT}"),
            format!(
                "--bitcoind-rpc-address={{{{backendName}}}}:{}",
                bitcoind::RPC_PORT
            ),
            "--bitcoind-rpc-user={{rpcUser}}".into(),
            "--bitcoind-rpc-password={{rpcPass}}".into(),
            format!("--storage-dir-path={DATA_DIR}"),
        ]);
        let required = [
            ("--node-network", "regtest"),
            ("--node-listening-addresses", ":9735"),
            ("--node-grpc-service-address", ":3536"),
            ("--bitcoind-rpc-address", ""),
            ("--bitcoind-rpc-user", bitcoind::RPC_USER),
            ("--bitcoind-rpc-password", bitcoind::RPC_PASSWORD),
            ("--storage-dir-path", DATA_DIR),
        ];
        Startup {
            program: "ldk-server",
            options,
            required: required.map(|(o, end)| (o.into(), end)).into(),
        }
    }

    fn container(&self, ctx: &NodeContext<'_>) -> Result<ContainerSpec> {
        let spec = ctx.spec;
        let mut cmd = crate::options(spec, ctx.bitcoind_host)?;
        cmd.extend(spec.args.iter().cloned());
        Ok(ContainerSpec {
            image: crate::image(spec),
            entrypoint: None,
            cmd,
            env: spec.env.clone(),
            ports: vec![P2P_PORT, GRPC_PORT],
            data_dir: DATA_DIR.into(),
        })
    }

    async fn connect(&self, name: &str, access: &dyn NodeAccess) -> Result<Arc<dyn LightningNode>> {
        let starting = |e| Error::unreachable(name, e);
        let cert = access
            .read_file(&format!("{DATA_DIR}/tls.crt"))
            .await
            .map_err(starting)?;
        let macaroon = access
            .read_file(&format!("{DATA_DIR}/regtest/macaroons/admin.macaroon"))
            .await
            .map_err(starting)?;
        let macaroon = String::from_utf8(macaroon).map_err(|e| Error::node(name, e))?;
        let address = format!("127.0.0.1:{}", access.host_port(GRPC_PORT)?);
        let client = LdkServerClient::new(address, macaroon.trim().to_owned(), &cert)
            .map_err(|e| Error::unreachable(name, e))?;
        let node = LdkNode {
            name: name.into(),
            client,
        };
        node.info().await.map_err(starting)?;
        Ok(Arc::new(node))
    }

    async fn connect_info(&self, access: &dyn NodeAccess) -> Result<ConnectInfo> {
        let cert = access.read_file(&format!("{DATA_DIR}/tls.crt")).await?;
        let macaroon = access
            .read_file(&format!("{DATA_DIR}/regtest/macaroons/admin.macaroon"))
            .await?;
        // The file holds hex, which is also what its clients take.
        let macaroon = String::from_utf8_lossy(&macaroon).trim().to_owned();
        let grpc = connect::address(access, "gRPC", "", "localhost", GRPC_PORT)?;
        let cert = connect::pem("TLS certificate", "tls.crt", cert);
        let mut secret = connect::text("Macaroon", Some("admin.macaroon"), &macaroon);
        secret.formats[0].label = "Hex".into();
        Ok(ConnectInfo {
            logins: vec![Login {
                name: "Admin".into(),
                about: "Can do everything.".into(),
                secrets: vec![secret],
                links: Vec::new(),
                env: connect::env(&[
                    ("LDK_BASE_URL", &grpc.value),
                    ("LDK_MACAROON", &macaroon),
                    (
                        "LDK_TLS_CERT_BASE64",
                        cert.format("Base64").unwrap_or_default(),
                    ),
                ]),
                curl: None,
            }],
            addresses: vec![grpc],
            certificates: vec![cert],
            ..ConnectInfo::default()
        })
    }
}

struct LdkNode {
    name: String,
    client: LdkServerClient,
}

impl LdkNode {
    fn err(&self, e: LdkServerError) -> Error {
        match e.error_code {
            // The client reports transport failures this way.
            LdkServerErrorCode::InternalError => Error::unreachable(&self.name, e.message),
            _ => Error::node(&self.name, e.message),
        }
    }
}

impl LdkNode {
    /// Waits for the final outcome of a payment.
    async fn finished(&self, id: String) -> Result<Payment> {
        let deadline = Instant::now() + PAYMENT_TIMEOUT;
        while Instant::now() < deadline {
            let request = GetPaymentDetailsRequest {
                payment_id: id.clone(),
            };
            let reply = self
                .client
                .get_payment_details(request)
                .await
                .map_err(|e| self.err(e))?;
            if let Some(payment) = reply.payment {
                if payment.status == PaymentStatus::Succeeded as i32 {
                    let hash = match payment.kind.and_then(|k| k.kind) {
                        Some(payment_kind::Kind::Bolt12Offer(offer)) => offer.hash,
                        _ => None,
                    };
                    return Ok(Payment {
                        // For BOLT 11 payments, the ID is the hash.
                        payment_hash: hash.unwrap_or(id),
                        amount_msat: payment.amount_msat.unwrap_or(0),
                        fee_msat: payment.fee_paid_msat.unwrap_or(0),
                        held: false,
                    });
                }
                if payment.status == PaymentStatus::Failed as i32 {
                    return Err(Error::node(&self.name, "payment failed"));
                }
            }
            sleep(Duration::from_millis(100)).await;
        }
        Err(Error::Timeout(format!(
            "{} to complete the payment",
            self.name
        )))
    }
}

#[async_trait]
impl LightningNode for LdkNode {
    async fn info(&self) -> Result<NodeInfo> {
        let info = self
            .client
            .get_node_info(GetNodeInfoRequest {})
            .await
            .map_err(|e| self.err(e))?;
        Ok(NodeInfo {
            pubkey: info.node_id,
            alias: info.node_alias.unwrap_or_default(),
            version: info.version,
            onion: None,
            block_height: info.current_best_block.map_or(0, |b| b.height),
            // Channel and wallet state advance together with the reported block.
            synced: true,
        })
    }

    async fn balance(&self) -> Result<Balance> {
        let b = self
            .client
            .get_balances(GetBalancesRequest {})
            .await
            .map_err(|e| self.err(e))?;
        Ok(Balance {
            onchain_sat: b.total_onchain_balance_sats,
            onchain_spendable_sat: b.spendable_onchain_balance_sats,
            lightning_sat: b.total_lightning_balance_sats,
        })
    }

    async fn new_address(&self) -> Result<String> {
        let reply = self.client.onchain_receive(OnchainReceiveRequest {}).await;
        Ok(reply.map_err(|e| self.err(e))?.address)
    }

    async fn connect_peer(&self, pubkey: &str, address: &str) -> Result<()> {
        let request = ConnectPeerRequest {
            node_pubkey: pubkey.into(),
            address: address.into(),
            persist: true,
        };
        self.client
            .connect_peer(request)
            .await
            .map_err(|e| self.err(e))?;
        Ok(())
    }

    async fn open_channel(
        &self,
        pubkey: &str,
        address: &str,
        capacity_sat: u64,
        push_sat: u64,
    ) -> Result<()> {
        let request = OpenChannelRequest {
            node_pubkey: pubkey.into(),
            address: address.into(),
            amount: Some(open_channel_request::Amount::ChannelAmountSats(
                capacity_sat,
            )),
            push_to_counterparty_msat: Some(push_sat * 1000),
            announce_channel: true,
            ..Default::default()
        };
        self.client
            .open_channel(request)
            .await
            .map_err(|e| self.err(e))?;
        Ok(())
    }

    async fn channels(&self) -> Result<Vec<Channel>> {
        let reply = self.client.list_channels(ListChannelsRequest {}).await;
        let channels = reply.map_err(|e| self.err(e))?.channels;
        Ok(channels
            .into_iter()
            .map(|c| {
                // LDK reports spendable capacity, which excludes each side's reserve. Add it back
                // so balances mean the same thing for every implementation.
                let reserve = c.unspendable_punishment_reserve.unwrap_or(0) * 1000;
                let capacity_msat = c.channel_value_sats * 1000;
                let local_msat = match c.outbound_capacity_msat {
                    0 => capacity_msat.saturating_sub(
                        c.inbound_capacity_msat
                            + c.counterparty_unspendable_punishment_reserve * 1000,
                    ),
                    outbound => outbound + reserve,
                };
                Channel {
                    id: c.user_channel_id,
                    short_id: None,
                    funding_outpoint: c.funding_txo.map(|o| format!("{}:{}", o.txid, o.vout)),
                    peer_pubkey: c.counterparty_node_id,
                    capacity_sat: c.channel_value_sats,
                    local_msat,
                    remote_msat: capacity_msat.saturating_sub(local_msat),
                    state: match (c.is_channel_ready, c.is_usable) {
                        (false, _) => ChannelState::Pending,
                        (true, true) => ChannelState::Active,
                        (true, false) => ChannelState::Inactive,
                    },
                    opened_by_us: c.is_outbound,
                }
            })
            .collect())
    }

    async fn close_channel(&self, channel: &Channel, force: bool) -> Result<()> {
        let user_channel_id = channel.id.clone();
        let counterparty_node_id = channel.peer_pubkey.clone();
        let result = if force {
            let request = ForceCloseChannelRequest {
                user_channel_id,
                counterparty_node_id,
                force_close_reason: None,
            };
            self.client.force_close_channel(request).await.map(drop)
        } else {
            let request = CloseChannelRequest {
                user_channel_id,
                counterparty_node_id,
            };
            self.client.close_channel(request).await.map(drop)
        };
        result.map_err(|e| self.err(e))
    }

    async fn create_invoice(&self, amount_msat: u64, memo: &str) -> Result<Invoice> {
        let request = Bolt11ReceiveRequest {
            amount_msat: Some(amount_msat),
            description: Some(Bolt11InvoiceDescription {
                kind: Some(bolt11_invoice_description::Kind::Direct(memo.into())),
            }),
            expiry_secs: INVOICE_EXPIRY_SECS,
        };
        let reply = self
            .client
            .bolt11_receive(request)
            .await
            .map_err(|e| self.err(e))?;
        Ok(Invoice {
            bolt11: reply.invoice,
            payment_hash: reply.payment_hash,
        })
    }

    async fn pay_invoice(&self, bolt11: &str) -> Result<Payment> {
        let request = Bolt11SendRequest {
            invoice: bolt11.into(),
            ..Default::default()
        };
        let id = self
            .client
            .bolt11_send(request)
            .await
            .map_err(|e| self.err(e))?
            .payment_id;
        self.finished(id).await
    }

    async fn create_offer(&self, amount_msat: Option<u64>, description: &str) -> Result<Offer> {
        let request = Bolt12ReceiveRequest {
            description: description.into(),
            amount_msat,
            ..Default::default()
        };
        let reply = self.client.bolt12_receive(request).await;
        Ok(Offer {
            bolt12: reply.map_err(|e| self.err(e))?.offer,
            amount_msat,
            description: description.into(),
        })
    }

    async fn decode_offer(&self, bolt12: &str) -> Result<Offer> {
        let request = DecodeOfferRequest {
            offer: bolt12.into(),
        };
        let reply = self.client.decode_offer(request).await;
        let offer = reply.map_err(|e| self.err(e))?;
        let amount_msat = match offer.amount.and_then(|a| a.amount) {
            None => None,
            Some(offer_amount::Amount::BitcoinAmountMsats(msat)) => Some(msat),
            Some(offer_amount::Amount::CurrencyAmount(_)) => {
                return Err(Error::invalid("only offers in bitcoin can be paid"));
            }
        };
        Ok(Offer {
            bolt12: bolt12.into(),
            amount_msat,
            description: offer.description.unwrap_or_default(),
        })
    }

    async fn pay_offer(&self, bolt12: &str, amount_msat: Option<u64>) -> Result<Payment> {
        let request = Bolt12SendRequest {
            offer: bolt12.into(),
            amount_msat,
            ..Default::default()
        };
        let reply = self.client.bolt12_send(request).await;
        self.finished(reply.map_err(|e| self.err(e))?.payment_id)
            .await
    }
}

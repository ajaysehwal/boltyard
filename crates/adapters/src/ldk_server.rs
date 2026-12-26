use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use boltyard_core::{
    Balance, Capabilities, Chain, Channel, ChannelState, ContainerSpec, Credential, Driver, Error,
    Invoice, LightningNode, NodeAccess, NodeContext, NodeInfo, Payment, Result, Startup,
};
use ldk_server_client::{
    client::LdkServerClient,
    error::{LdkServerError, LdkServerErrorCode},
    ldk_server_grpc::{
        api::{
            Bolt11ReceiveRequest, Bolt11SendRequest, CloseChannelRequest, ConnectPeerRequest,
            ForceCloseChannelRequest, GetBalancesRequest, GetNodeInfoRequest,
            GetPaymentDetailsRequest, ListChannelsRequest, OnchainReceiveRequest,
            OpenChannelRequest, open_channel_request,
        },
        types::{Bolt11InvoiceDescription, PaymentStatus, bolt11_invoice_description},
    },
};
use tokio::{
    sync::Mutex,
    time::{Instant, sleep},
};

use crate::{P2P_PORT, bitcoind};

const GRPC_PORT: u16 = 3536;
const DATA_DIR: &str = "/data";
/// Part of the image. Holds what cannot be set in any other way.
const MUTINYNET_CONFIG: &str = "/etc/ldk-server/mutinynet.toml";
const PAYMENT_TIMEOUT: Duration = Duration::from_secs(60);
const INVOICE_EXPIRY_SECS: u32 = 3600;

pub struct LdkServer;

/// Mutinynet is a signet with its own signer.
fn network(chain: Chain) -> &'static str {
    match chain {
        Chain::Regtest => "regtest",
        Chain::Mutinynet => "signet",
    }
}

pub fn macaroon_path(chain: Chain) -> String {
    format!("{DATA_DIR}/{}/macaroons/admin.macaroon", network(chain))
}

#[async_trait]
impl Driver for LdkServer {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            bolt12: true,
            splicing: true,
            // It has them, but Boltyard does not use them yet.
            hold_invoices: false,
            seed_phrase: true,
            remote_port: None,
            lnc: false,
            lnc_built_in: false,
        }
    }

    fn startup(&self, chain: Chain) -> Startup {
        let mut options = vec![
            format!("--node-network={}", network(chain)),
            "--node-alias={{name}}".into(),
            // Otherwise an unfunded node rejects every inbound anchor channel. Raise it to test
            // realistic force-close fee bumping.
            "--node-anchor-per-channel-reserve-sats=0".into(),
            "--log-to-file=false".into(),
            format!("--node-listening-addresses=0.0.0.0:{P2P_PORT}"),
            format!("--node-grpc-service-address=0.0.0.0:{GRPC_PORT}"),
            format!("--storage-dir-path={DATA_DIR}"),
        ];
        let mut required = vec![
            ("--node-network".into(), network(chain)),
            ("--node-listening-addresses".into(), ":9735"),
            ("--node-grpc-service-address".into(), ":3536"),
            ("--storage-dir-path".into(), DATA_DIR),
        ];
        match chain {
            Chain::Regtest => {
                options.extend([
                    format!("--node-announcement-addresses={{{{name}}}}:{P2P_PORT}"),
                    format!(
                        "--bitcoind-rpc-address={{{{backendName}}}}:{}",
                        bitcoind::RPC_PORT
                    ),
                    "--bitcoind-rpc-user={{rpcUser}}".into(),
                    "--bitcoind-rpc-password={{rpcPass}}".into(),
                ]);
                required.extend([
                    ("--bitcoind-rpc-address".into(), ""),
                    ("--bitcoind-rpc-user".into(), bitcoind::RPC_USER),
                    ("--bitcoind-rpc-password".into(), bitcoind::RPC_PASSWORD),
                ]);
            }
            Chain::Mutinynet => {
                options.insert(0, MUTINYNET_CONFIG.into());
                required.push((MUTINYNET_CONFIG.into(), ""));
            }
        }
        Startup {
            program: "ldk-server",
            options,
            required,
        }
    }

    fn container(&self, ctx: &NodeContext<'_>) -> Result<ContainerSpec> {
        let spec = ctx.spec;
        let mut cmd = crate::options(spec, ctx.chain, ctx.bitcoind_host)?;
        cmd.extend(spec.args.iter().cloned());
        Ok(ContainerSpec {
            image: crate::image(spec),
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
            .read_file(&macaroon_path(access.chain()))
            .await
            .map_err(starting)?;
        let macaroon = String::from_utf8(macaroon).map_err(|e| Error::node(name, e))?;
        let address = format!("127.0.0.1:{}", access.host_port(GRPC_PORT)?);
        let client = LdkServerClient::new(address, macaroon.trim().to_owned(), &cert)
            .map_err(|e| Error::unreachable(name, e))?;
        let node = LdkNode {
            name: name.into(),
            // Announcing a node that only this computer can reach would be of no use to others, and
            // would tell all of them about it.
            announce_channels: !access.chain().is_public(),
            client: Mutex::new(client),
        };
        node.info().await.map_err(starting)?;
        Ok(Arc::new(node))
    }

    async fn credentials(&self, access: &dyn NodeAccess) -> Result<Vec<Credential>> {
        let cert = access.read_file(&format!("{DATA_DIR}/tls.crt")).await?;
        let macaroon = access.read_file(&macaroon_path(access.chain())).await?;
        Ok(vec![
            Credential::new("Admin macaroon", String::from_utf8_lossy(&macaroon).trim()),
            Credential::new("TLS certificate", String::from_utf8_lossy(&cert).trim()),
        ])
    }

    async fn seed_phrase(&self, access: &dyn NodeAccess) -> Result<Option<String>> {
        let words = access
            .read_file(&format!("{DATA_DIR}/keys_mnemonic"))
            .await?;
        Ok(Some(String::from_utf8_lossy(&words).trim().to_owned()))
    }
}

struct LdkNode {
    name: String,
    announce_channels: bool,
    /// LDK Server turns down all but two requests at a time from one computer, so only one is sent
    /// at a time. That leaves room for another client, such as the command line.
    client: Mutex<LdkServerClient>,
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

#[async_trait]
impl LightningNode for LdkNode {
    async fn info(&self) -> Result<NodeInfo> {
        let info = self
            .client
            .lock()
            .await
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
            .lock()
            .await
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
        let reply = self
            .client
            .lock()
            .await
            .onchain_receive(OnchainReceiveRequest {})
            .await;
        Ok(reply.map_err(|e| self.err(e))?.address)
    }

    async fn connect_peer(&self, pubkey: &str, address: &str) -> Result<()> {
        let request = ConnectPeerRequest {
            node_pubkey: pubkey.into(),
            address: address.into(),
            persist: true,
        };
        self.client
            .lock()
            .await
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
            announce_channel: self.announce_channels,
            ..Default::default()
        };
        self.client
            .lock()
            .await
            .open_channel(request)
            .await
            .map_err(|e| self.err(e))?;
        Ok(())
    }

    async fn channels(&self) -> Result<Vec<Channel>> {
        let reply = self
            .client
            .lock()
            .await
            .list_channels(ListChannelsRequest {})
            .await;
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
            self.client
                .lock()
                .await
                .force_close_channel(request)
                .await
                .map(drop)
        } else {
            let request = CloseChannelRequest {
                user_channel_id,
                counterparty_node_id,
            };
            self.client
                .lock()
                .await
                .close_channel(request)
                .await
                .map(drop)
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
            .lock()
            .await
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
            .lock()
            .await
            .bolt11_send(request)
            .await
            .map_err(|e| self.err(e))?
            .payment_id;
        let deadline = Instant::now() + PAYMENT_TIMEOUT;
        while Instant::now() < deadline {
            let request = GetPaymentDetailsRequest {
                payment_id: id.clone(),
            };
            let reply = self
                .client
                .lock()
                .await
                .get_payment_details(request)
                .await
                .map_err(|e| self.err(e))?;
            if let Some(payment) = reply.payment {
                if payment.status == PaymentStatus::Succeeded as i32 {
                    return Ok(Payment {
                        // For BOLT11 payments, these are the same.
                        payment_hash: id,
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

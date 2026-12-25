use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use boltyard_core::{
    Balance, Capabilities, Channel, ChannelState, ContainerSpec, Credential, Driver, Error,
    Forward, Hop, Invoice, LightningNode, NodeAccess, NodeContext, NodeInfo, Payment, Result,
    SentPayment,
};
use serde_json::{Value, json};

use crate::{P2P_PORT, bitcoind, http, lnd::unless_syncing};

const REST_PORT: u16 = 3010;
const GRPC_PORT: u16 = 9736;
const DATA_DIR: &str = "/root/.lightning";
const CERT_PATH: &str = "/root/.lightning/regtest/server.pem";
const PAYMENT_TIMEOUT_SECS: u32 = 60;

pub struct Cln;

#[async_trait]
impl Driver for Cln {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            bolt12: true,
            splicing: false,
            hold_invoices: false,
            remote_port: Some(REST_PORT),
            lnc: false,
            lnc_built_in: false,
        }
    }

    fn container(&self, ctx: &NodeContext<'_>) -> ContainerSpec {
        let NodeContext {
            spec,
            bitcoind_host,
            tor,
        } = ctx;
        let mut cmd: Vec<String> = [
            // The defaults poll for blocks every 30 seconds and batch gossip for minutes.
            "--developer",
            "--dev-bitcoind-poll=1",
            "--dev-fast-gossip",
            "--dev-fast-reconnect",
            // Regtest has no fee history to estimate from. Without a rate CLN refuses to open
            // channels, and below LND's fallback of 6250 the two never agree on a closing fee.
            "--force-feerates=7000",
            "--clnrest-host=0.0.0.0",
            "--grpc-host=0.0.0.0",
        ]
        .map(String::from)
        .into();
        cmd.extend([
            format!("--alias={}", spec.name),
            format!("--clnrest-port={REST_PORT}"),
            format!("--grpc-port={GRPC_PORT}"),
            format!("--bitcoin-rpcconnect={bitcoind_host}"),
            format!("--bitcoin-rpcport={}", bitcoind::RPC_PORT),
            format!("--bitcoin-rpcuser={}", bitcoind::RPC_USER),
            format!("--bitcoin-rpcpassword={}", bitcoind::RPC_PASSWORD),
        ]);
        match tor {
            Some(tor) => cmd.extend([
                format!("--bind-addr=0.0.0.0:{P2P_PORT}"),
                format!("--proxy={}:{}", tor.host, tor.socks_port),
                format!("--tor-service-password={}", tor.password),
                // Derived from the node's key, so the address never changes.
                format!(
                    "--addr=statictor:{}:{}/torport={P2P_PORT}",
                    tor.host, tor.control_port
                ),
            ]),
            None => cmd.push(format!("--addr=0.0.0.0:{P2P_PORT}")),
        }
        cmd.extend(spec.args.iter().cloned());
        let mut env = spec.env.clone();
        env.insert("LIGHTNINGD_NETWORK".into(), "regtest".into());
        ContainerSpec {
            image: crate::image(spec),
            cmd,
            env,
            ports: vec![P2P_PORT, REST_PORT, GRPC_PORT],
            data_dir: DATA_DIR.into(),
        }
    }

    async fn connect(&self, name: &str, access: &dyn NodeAccess) -> Result<Arc<dyn LightningNode>> {
        let starting = |e| Error::unreachable(name, e);
        let cert = access.read_file(CERT_PATH).await.map_err(starting)?;
        let node = ClnNode {
            name: name.into(),
            url: format!("https://127.0.0.1:{}", access.host_port(REST_PORT)?),
            rune: rune(access).await.map_err(starting)?,
            http: http::pinned_client(name, &cert).map_err(starting)?,
        };
        node.info().await.map_err(starting)?;
        Ok(Arc::new(node))
    }

    async fn credentials(&self, access: &dyn NodeAccess) -> Result<Vec<Credential>> {
        let cert = access.read_file(CERT_PATH).await?;
        Ok(vec![
            Credential::new("Rune", rune(access).await?),
            Credential::new("TLS certificate", String::from_utf8_lossy(&cert).trim()),
        ])
    }

    async fn wallet_link(
        &self,
        access: &dyn NodeAccess,
        address: &str,
    ) -> Result<(String, Credential)> {
        let rune = rune(access).await?;
        // Runes are URL-safe base64, where only the padding needs escaping.
        let encoded = rune.replace('=', "%3D");
        let link = format!("clnrest+https://{address}?rune={encoded}");
        Ok((link, Credential::new("Rune", rune)))
    }
}

/// CLN's API token. Reuses an unrestricted one, so reconnecting does not pile up new ones.
async fn rune(access: &dyn NodeAccess) -> Result<String> {
    let call = async |method| -> Result<Value> {
        let reply = access
            .exec(&["lightning-cli", "--network=regtest", method])
            .await?;
        serde_json::from_str(&reply).map_err(|e| Error::node("lightning-cli", e))
    };
    let known = call("showrunes").await?;
    let usable = array(&known["runes"]).iter().find(|r| {
        array(&r["restrictions"]).is_empty() && r["blacklisted"] != true && r["stored"] != false
    });
    match usable {
        Some(rune) => Ok(text(&rune["rune"])),
        None => Ok(text(&call("createrune").await?["rune"])),
    }
}

struct ClnNode {
    name: String,
    url: String,
    rune: String,
    http: reqwest::Client,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn msat(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// CLN does not remember routes, only what it handed to its own channels.
fn sent(parts: &[Value], htlcs: &[Value]) -> Vec<SentPayment> {
    let mut htlcs: Vec<_> = htlcs.iter().filter(|h| h["direction"] == "out").collect();
    let mut payments: Vec<SentPayment> = Vec::new();
    // Failed attempts look the same but come before the successful one, so start with the latest.
    for part in parts.iter().rev() {
        let (hash, sent_msat) = (text(&part["payment_hash"]), msat(&part["amount_sent_msat"]));
        let found = htlcs.iter().rposition(|h| {
            h["payment_hash"] == part["payment_hash"] && msat(&h["amount_msat"]) == sent_msat
        });
        let path = found.map(|at| htlcs.remove(at)).map(|htlc| Hop {
            channel: text(&htlc["short_channel_id"]),
            htlc: htlc["id"].as_u64(),
            amount_msat: sent_msat,
            to: None,
        });
        let amount_msat = msat(&part["amount_msat"]);
        let payment = match payments.iter().position(|p| p.payment_hash == hash) {
            Some(at) => &mut payments[at],
            None => {
                payments.push(SentPayment {
                    payment_hash: hash,
                    destination: text(&part["destination"]),
                    created_at: part["created_at"].as_u64().unwrap_or(0),
                    amount_msat: 0,
                    fee_msat: 0,
                    paths: Vec::new(),
                });
                payments.last_mut().expect("just added")
            }
        };
        payment.amount_msat += amount_msat;
        payment.fee_msat += sent_msat.saturating_sub(amount_msat);
        payment.paths.extend(path.map(|hop| vec![hop]));
    }
    payments
}

impl ClnNode {
    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let request = self
            .http
            .post(format!("{}/v1/{method}", self.url))
            .header("Rune", &self.rune)
            .json(&params);
        let response = request
            .send()
            .await
            .map_err(|e| Error::unreachable(&self.name, e))?;
        let ok = response.status().is_success();
        let body: Value = response
            .json()
            .await
            .map_err(|e| Error::unreachable(&self.name, e))?;
        if ok {
            return Ok(body);
        }
        let message = body["message"]
            .as_str()
            .map_or_else(|| body.to_string(), String::from);
        Err(Error::node(&self.name, message))
    }
}

#[async_trait]
impl LightningNode for ClnNode {
    async fn info(&self) -> Result<NodeInfo> {
        let info = self.call("getinfo", json!({})).await?;
        Ok(NodeInfo {
            pubkey: text(&info["id"]),
            alias: text(&info["alias"]),
            version: text(&info["version"]),
            onion: array(&info["address"])
                .iter()
                .find(|a| a["type"] == "torv3")
                .map(|a| format!("{}:{}", text(&a["address"]), a["port"])),
            block_height: info["blockheight"].as_u64().unwrap_or(0) as u32,
            synced: info.get("warning_bitcoind_sync").is_none()
                && info.get("warning_lightningd_sync").is_none(),
        })
    }

    async fn balance(&self) -> Result<Balance> {
        let funds = self.call("listfunds", json!({})).await?;
        let mut total = 0;
        let mut spendable = 0;
        for output in array(&funds["outputs"])
            .iter()
            .filter(|o| o["status"] != "spent")
        {
            let sat = msat(&output["amount_msat"]) / 1000;
            total += sat;
            if output["status"] == "confirmed" && output["reserved"] != true {
                spendable += sat;
            }
        }
        let lightning: u64 = array(&funds["channels"])
            .iter()
            .filter(|c| c["state"] == "CHANNELD_NORMAL")
            .map(|c| msat(&c["our_amount_msat"]))
            .sum();
        Ok(Balance {
            onchain_sat: total,
            onchain_spendable_sat: spendable,
            lightning_sat: lightning / 1000,
        })
    }

    async fn new_address(&self) -> Result<String> {
        let reply = self
            .call("newaddr", json!({ "addresstype": "bech32" }))
            .await?;
        Ok(text(&reply["bech32"]))
    }

    async fn connect_peer(&self, pubkey: &str, address: &str) -> Result<()> {
        let (host, port) = address
            .rsplit_once(':')
            .ok_or_else(|| Error::invalid(format!("bad address `{address}`")))?;
        let port: u16 = port
            .parse()
            .map_err(|e| Error::invalid(format!("bad port: {e}")))?;
        let params = json!({ "id": pubkey, "host": host, "port": port });
        self.call("connect", params).await.map(drop)
    }

    async fn open_channel(
        &self,
        pubkey: &str,
        address: &str,
        capacity_sat: u64,
        push_sat: u64,
    ) -> Result<()> {
        let params = json!({ "id": pubkey, "amount": capacity_sat, "push_msat": push_sat * 1000 });
        // What LND tells its peers while it is syncing. Only its own log has the reason.
        unless_syncing("funding failed due to internal error", || async {
            self.connect_peer(pubkey, address).await?;
            self.call("fundchannel", params.clone()).await
        })
        .await
        .map(drop)
    }

    async fn channels(&self) -> Result<Vec<Channel>> {
        let reply = self.call("listpeerchannels", json!({})).await?;
        Ok(array(&reply["channels"])
            .iter()
            // CLN remembers closed channels for another 100 blocks.
            .filter(|c| c["state"] != "ONCHAIN")
            .map(|c| {
                let total = msat(&c["total_msat"]);
                let local = msat(&c["to_us_msat"]);
                let funding = c["funding_txid"].as_str().zip(c["funding_outnum"].as_u64());
                Channel {
                    id: text(&c["channel_id"]),
                    funding_outpoint: funding.map(|(txid, index)| format!("{txid}:{index}")),
                    short_id: c["short_channel_id"].as_str().map(String::from),
                    peer_pubkey: text(&c["peer_id"]),
                    capacity_sat: total / 1000,
                    local_msat: local,
                    remote_msat: total.saturating_sub(local),
                    state: match (c["state"].as_str(), c["peer_connected"] == true) {
                        (Some("CHANNELD_NORMAL"), true) => ChannelState::Active,
                        (Some("CHANNELD_NORMAL"), false) => ChannelState::Inactive,
                        (
                            Some(
                                "CHANNELD_SHUTTING_DOWN"
                                | "CLOSINGD_SIGEXCHANGE"
                                | "CLOSINGD_COMPLETE"
                                | "AWAITING_UNILATERAL"
                                | "FUNDING_SPEND_SEEN",
                            ),
                            _,
                        ) => ChannelState::Closing,
                        _ => ChannelState::Pending,
                    },
                    opened_by_us: c["opener"] == "local",
                }
            })
            .collect())
    }

    async fn knows_channel(&self, short_id: &str) -> Result<bool> {
        let params = json!({ "short_channel_id": short_id });
        // One entry for each side that has told its fees.
        Ok(array(&self.call("listchannels", params).await?["channels"]).len() == 2)
    }

    async fn close_channel(&self, channel: &Channel, force: bool) -> Result<()> {
        // CLN has no immediate force close. It always asks the peer first, so the closest thing
        // is to give the peer one second to agree.
        let timeout = if force { 1 } else { 0 };
        let params = json!({
            "id": channel.id,
            "unilateraltimeout": timeout,
            // The default limit is CLN's own estimate, which rejects any peer that wants more.
            "feerange": ["253perkw", "50000perkw"],
        });
        self.call("close", params).await.map(drop)
    }

    async fn create_invoice(&self, amount_msat: u64, memo: &str) -> Result<Invoice> {
        // Labels must be unique for the lifetime of the node.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let label = format!("boltyard-{}", now.as_nanos());
        let params = json!({ "amount_msat": amount_msat, "label": label, "description": memo });
        let reply = self.call("invoice", params).await?;
        Ok(Invoice {
            bolt11: text(&reply["bolt11"]),
            payment_hash: text(&reply["payment_hash"]),
        })
    }

    async fn pay_invoice(&self, bolt11: &str) -> Result<Payment> {
        let invoice = self.call("decode", json!({ "string": bolt11 })).await?;
        let params = json!({ "invstring": bolt11, "retry_for": PAYMENT_TIMEOUT_SECS });
        let paid = self.call("xpay", params).await?;
        let amount_msat = msat(&paid["amount_msat"]);
        let sent = msat(&paid["amount_sent_msat"]);
        Ok(Payment {
            payment_hash: text(&invoice["payment_hash"]),
            amount_msat,
            fee_msat: sent.saturating_sub(amount_msat),
            held: false,
        })
    }

    async fn sent_payments(&self) -> Result<Vec<SentPayment>> {
        let (parts, htlcs) = tokio::try_join!(
            self.call("listsendpays", json!({ "status": "complete" })),
            self.call("listhtlcs", json!({})),
        )?;
        Ok(sent(array(&parts["payments"]), array(&htlcs["htlcs"])))
    }

    async fn forwards(&self) -> Result<Vec<Forward>> {
        let params = json!({ "status": "settled" });
        let reply = self.call("listforwards", params).await?;
        let hop = |forward: &Value, channel: &str, htlc: &str, amount: &str| Hop {
            channel: text(&forward[channel]),
            htlc: forward[htlc].as_u64(),
            amount_msat: msat(&forward[amount]),
            to: None,
        };
        Ok(array(&reply["forwards"])
            .iter()
            .map(|f| Forward {
                incoming: hop(f, "in_channel", "in_htlc_id", "in_msat"),
                outgoing: hop(f, "out_channel", "out_htlc_id", "out_msat"),
            })
            .collect())
    }
}

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD},
};
use boltyard_core::{
    Balance, Capabilities, Channel, ChannelState, ConnectInfo, ContainerSpec, Credential, Driver,
    Error, FailedHop, Failure, FailureReason, Forward, HoldInvoice, HoldStatus, Hop, Invoice,
    LightningNode, Login, NodeAccess, NodeContext, NodeInfo, NodeSpec, Offer, Outcome, Payment,
    Result, SentPayment, Startup, TorAccess,
};
use reqwest::Method;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::{P2P_PORT, bitcoind, connect, http, preimage};

const REST_PORT: u16 = 8080;
const GRPC_PORT: u16 = 10009;
/// The most forwards that LND reports at once. It starts with the oldest.
const FORWARDS: usize = 50_000;
/// How many of its latest payments to ask a node for.
const HISTORY: usize = 100;
const DATA_DIR: &str = "/root/.lnd";
const CERT_PATH: &str = "/root/.lnd/tls.cert";
const MACAROON_PATH: &str = "/root/.lnd/data/chain/bitcoin/regtest/admin.macaroon";
/// Where LND keeps all of them.
const MACAROON_DIR: &str = "/root/.lnd/data/chain/bitcoin/regtest";
/// The certificate is valid for this name of the computer.
const HOST: &str = "127.0.0.1";
const PAYMENT_TIMEOUT_SECS: u32 = 60;
/// How long to wait for the outcome of a payment. LND only knows it once every part is back, and a
/// receiver holds the parts that arrived for two minutes before it gives up on the others. The last
/// one can arrive just before LND stops trying.
const OUTCOME_TIMEOUT: Duration = Duration::from_secs(200);

/// A macaroon that LND creates by itself.
struct Macaroon {
    file: &'static str,
    name: &'static str,
    about: &'static str,
    /// Something to ask the REST API that it allows.
    ask: Option<&'static str>,
}

const MACAROONS: [Macaroon; 8] = [
    Macaroon {
        file: "admin",
        name: "Admin",
        about: "Can do everything.",
        ask: Some("/v1/getinfo"),
    },
    Macaroon {
        file: "readonly",
        name: "Read-only",
        about: "Can see everything, but change nothing.",
        ask: Some("/v1/getinfo"),
    },
    Macaroon {
        file: "invoice",
        name: "Invoices",
        about: "Can create and see invoices and addresses, but cannot pay.",
        ask: Some("/v1/invoices"),
    },
    Macaroon {
        file: "invoices",
        name: "Hold invoices",
        about: "Can create, settle and cancel hold invoices.",
        ask: None,
    },
    Macaroon {
        file: "router",
        name: "Router",
        about: "Can send payments and find routes.",
        ask: Some("/v2/router/mc"),
    },
    Macaroon {
        file: "walletkit",
        name: "Wallet",
        about: "Can use the on-chain wallet.",
        ask: Some("/v2/wallet/accounts"),
    },
    Macaroon {
        file: "signer",
        name: "Signer",
        about: "Can sign with the keys of the node.",
        ask: None,
    },
    Macaroon {
        file: "chainnotifier",
        name: "Chain notifier",
        about: "Can follow blocks and transactions.",
        ask: None,
    },
];

/// Asks the REST API at `url` for something. The certificate is not checked, because it is on this
/// computer and curl would need it as a file.
pub fn curl(url: &str, macaroon: &str, path: &str) -> String {
    format!("curl --insecure --header 'Grpc-Metadata-macaroon: {macaroon}' {url}{path}")
}

/// The option that lets LND receive payments to offers.
const OFFERS: &str = "protocol.bolt12-offers";

const NEEDS_OPTIONS: &str = "this LND node cannot create BOLT 12 offers. They need LND 0.22 and a \
    new node that has never been started, with --db.backend=sqlite, --db.use-native-sql and \
    --protocol.bolt12-offers in its startup command. In Lightning Terminal, they start with --lnd.";

/// Whether a node starts with the option for offers, which is off by default.
fn receives_offers(spec: &NodeSpec) -> bool {
    let options = crate::options(spec, "").unwrap_or_default();
    options.iter().chain(&spec.args).any(|option| {
        let option = option.trim_start_matches('-');
        let (name, value) = option.split_once('=').unwrap_or((option, "true"));
        // Lightning Terminal passes on what starts with `lnd.`.
        name.trim_start_matches("lnd.") == OFFERS && !matches!(value, "false" | "0")
    })
}

pub struct Lnd;

#[async_trait]
impl Driver for Lnd {
    fn capabilities(&self, spec: &NodeSpec) -> Capabilities {
        Capabilities {
            create_offers: receives_offers(spec),
            // LND 0.22 can only receive them.
            pay_offers: false,
            splicing: false,
            hold_invoices: true,
            remote_port: Some(REST_PORT),
            lnc: true,
            lnc_built_in: false,
        }
    }

    fn startup(&self) -> Startup {
        Startup {
            program: "lnd",
            options: options(),
            required: required().map(|(o, end)| (o.into(), end)).into(),
        }
    }

    fn container(&self, ctx: &NodeContext<'_>) -> Result<ContainerSpec> {
        let mut cmd = with_tor(crate::options(ctx.spec, ctx.bitcoind_host)?, ctx.tor, "--");
        if ctx.spec.lnc {
            // Lightning Terminal needs this to limit what each app can do.
            cmd.push("--rpcmiddleware.enable".into());
        }
        cmd.extend(ctx.spec.args.iter().cloned());
        Ok(container(ctx.spec, cmd))
    }

    async fn connect(&self, name: &str, access: &dyn NodeAccess) -> Result<Arc<dyn LightningNode>> {
        // Both files appear partway through startup, and are empty for a moment.
        let starting = |e| Error::unreachable(name, e);
        let cert = access.read_file(CERT_PATH).await.map_err(starting)?;
        let macaroon = access.read_file(MACAROON_PATH).await.map_err(starting)?;
        let node = LndNode {
            name: name.into(),
            url: format!("https://127.0.0.1:{}", access.host_port(REST_PORT)?),
            macaroon: hex::encode(macaroon),
            http: http::pinned_client(name, &cert).map_err(starting)?,
            routable: Mutex::default(),
            receivers: Mutex::default(),
            forwards: Mutex::default(),
        };
        node.info().await.map_err(starting)?;
        Ok(Arc::new(node))
    }

    async fn connect_info(&self, access: &dyn NodeAccess) -> Result<ConnectInfo> {
        let cert = access.read_file(CERT_PATH).await?;
        let addresses = vec![
            connect::address(access, "gRPC", "", HOST, GRPC_PORT)?,
            connect::address(access, "REST", "https://", HOST, REST_PORT)?,
        ];
        let der = URL_SAFE_NO_PAD.encode(http::first_certificate("lnd", &cert)?);
        let encoded_cert = BASE64.encode(&cert);
        let (grpc, rest) = (&addresses[0].value, &addresses[1].value);
        let rest_host = rest.trim_start_matches("https://");
        let mut logins = Vec::new();
        for macaroon in &MACAROONS {
            let file = format!("{}.macaroon", macaroon.file);
            let content = match access.read_file(&format!("{MACAROON_DIR}/{file}")).await {
                Ok(content) => content,
                // Older versions do not have all of the others.
                Err(_) if !logins.is_empty() => continue,
                Err(error) => return Err(error),
            };
            let hex = hex::encode(&content);
            let query = format!("cert={der}&macaroon={}", URL_SAFE_NO_PAD.encode(&content));
            let link = |host: &str| format!("lndconnect://{host}?{query}");
            logins.push(Login {
                name: macaroon.name.into(),
                about: macaroon.about.into(),
                links: vec![
                    Credential::new("LND Connect (gRPC)", link(grpc)),
                    Credential::new("LND Connect (REST)", link(rest_host)),
                ],
                env: connect::env(&[
                    ("LND_NETWORK", "regtest"),
                    ("LND_GRPC_HOST", grpc),
                    ("LND_REST_URL", rest),
                    ("LND_MACAROON_HEX", &hex),
                    ("LND_TLS_CERT_BASE64", &encoded_cert),
                ]),
                curl: macaroon.ask.map(|path| curl(rest, &hex, path)),
                secrets: vec![connect::binary("Macaroon", &file, content)],
            });
        }
        Ok(ConnectInfo {
            addresses,
            logins,
            certificates: vec![connect::pem("TLS certificate", "tls.cert", cert)],
            ..ConnectInfo::default()
        })
    }

    async fn wallet_link(
        &self,
        access: &dyn NodeAccess,
        address: &str,
    ) -> Result<(String, Credential)> {
        let macaroon = access.read_file(MACAROON_PATH).await?;
        // No certificate: phones already trust a tunnel's, and an onion address proves itself.
        let encoded = URL_SAFE_NO_PAD.encode(&macaroon);
        let link = format!("lndconnect://{address}?macaroon={encoded}");
        let secret = Credential::new("Admin macaroon (hex)", hex::encode(&macaroon));
        Ok((link, secret))
    }
}

/// Opens a channel, again and again for a while if an LND node refuses it with this `reason`.
///
/// LND does that for a moment after every block, at the very beginning, so nothing has been opened.
pub async fn unless_syncing<T, F: Future<Output = Result<T>>>(
    reason: &str,
    open: impl Fn() -> F,
) -> Result<T> {
    let mut tries = 0;
    loop {
        match open().await {
            Err(Error::Node { message, .. }) if message.contains(reason) && tries < 50 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            other => return other,
        }
    }
}

/// How LND is set up, whether it runs on its own or inside Lightning Terminal.
pub fn options() -> Vec<String> {
    let mut options: Vec<String> = [
        "--bitcoin.regtest",
        "--bitcoin.node=bitcoind",
        // Creates and unlocks a wallet automatically. Only acceptable because this is regtest.
        "--noseedbackup",
        "--accept-keysend",
        "--debuglevel=info",
        // Announce channels right away instead of batching for 90 seconds.
        "--trickledelay=500",
        // Without them, nothing tells how far a failed payment got.
        "--keep-failed-payment-attempts",
        // Looking for more peers connects again to ones it already has, which takes their channels
        // offline for a moment.
        "--nobootstrap",
        "--alias={{name}}",
        "--tlsextradomain={{name}}",
    ]
    .map(String::from)
    .into();
    options.extend([
        format!("--listen=0.0.0.0:{P2P_PORT}"),
        format!("--rpclisten=0.0.0.0:{GRPC_PORT}"),
        format!("--restlisten=0.0.0.0:{REST_PORT}"),
        format!(
            "--bitcoind.rpchost={{{{backendName}}}}:{}",
            bitcoind::RPC_PORT
        ),
        "--bitcoind.rpcuser={{rpcUser}}".into(),
        "--bitcoind.rpcpass={{rpcPass}}".into(),
        format!(
            "--bitcoind.zmqpubrawblock=tcp://{{{{backendName}}}}:{}",
            bitcoind::ZMQ_BLOCK_PORT
        ),
        format!(
            "--bitcoind.zmqpubrawtx=tcp://{{{{backendName}}}}:{}",
            bitcoind::ZMQ_TX_PORT
        ),
        format!("--externalip={{{{name}}}}:{P2P_PORT}"),
    ]);
    options
}

/// What Boltyard cannot use LND without, and what the values have to end with.
pub fn required() -> [(&'static str, &'static str); 11] {
    [
        ("--bitcoin.regtest", ""),
        ("--bitcoin.node", "bitcoind"),
        ("--noseedbackup", ""),
        ("--listen", ":9735"),
        ("--rpclisten", ":10009"),
        ("--restlisten", ":8080"),
        ("--bitcoind.rpchost", ""),
        ("--bitcoind.rpcuser", bitcoind::RPC_USER),
        ("--bitcoind.rpcpass", bitcoind::RPC_PASSWORD),
        ("--bitcoind.zmqpubrawblock", ":28334"),
        ("--bitcoind.zmqpubrawtx", ":28335"),
    ]
}

/// Lets LND use Tor. `prefix` comes before the name of every option.
pub fn with_tor(mut options: Vec<String>, tor: Option<TorAccess<'_>>, prefix: &str) -> Vec<String> {
    let Some(tor) = tor else { return options };
    // LND looks every host name up through Tor, which does not know this network's names.
    // It announces its onion address instead.
    options.retain(|option| !option.starts_with(&format!("{prefix}externalip=")));
    let added = [
        "tor.active".into(),
        "tor.v3".into(),
        "tor.skip-proxy-for-clearnet-targets".into(),
        format!("tor.socks={}:{}", tor.host, tor.socks_port),
        format!("tor.control={}:{}", tor.host, tor.control_port),
        format!("tor.password={}", tor.password),
    ];
    options.extend(added.map(|option| format!("{prefix}{option}")));
    options
}

pub fn container(spec: &NodeSpec, cmd: Vec<String>) -> ContainerSpec {
    ContainerSpec {
        image: crate::image(spec),
        entrypoint: None,
        cmd,
        env: spec.env.clone(),
        ports: vec![P2P_PORT, REST_PORT, GRPC_PORT],
        data_dir: DATA_DIR.into(),
    }
}

struct LndNode {
    name: String,
    url: String,
    macaroon: String,
    http: reqwest::Client,
    /// Channels already seen in the graph. They never leave it while open, so ask only once.
    routable: Mutex<HashSet<String>>,
    /// Receivers of invoices whose payment never left this node, which LND does not repeat.
    receivers: Mutex<HashMap<String, String>>,
    /// Everything it passed on, oldest first. It never changes, so only what is new is read.
    forwards: Mutex<Vec<Forward>>,
}

/// LND encodes 64-bit integers as JSON strings and 32-bit ones as numbers.
fn uint(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .unwrap_or(0)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// LND packs the three parts of a short channel ID into one number.
fn short_id(chan_id: &str) -> String {
    let id: u64 = chan_id.parse().unwrap_or(0);
    format!("{}x{}x{}", id >> 40, (id >> 16) & 0xff_ffff, id & 0xffff)
}

/// The reverse of [`short_id`].
fn chan_id(short_id: &str) -> Option<u64> {
    let mut parts = short_id.split('x').map(|part| part.parse::<u64>().ok());
    let mut next = || parts.next().flatten();
    Some(next()? << 40 | next()? << 16 | next()?)
}

/// The whole way of one part of a payment, however far it got.
fn path(htlc: &Value) -> Vec<Hop> {
    // Each hop says what it passes on, which is what enters the channel after it.
    let mut amount_msat = uint(&htlc["route"]["total_amt_msat"]);
    array(&htlc["route"]["hops"])
        .iter()
        .map(|hop| Hop {
            channel: short_id(hop["chan_id"].as_str().unwrap_or_default()),
            htlc: None,
            amount_msat: std::mem::replace(&mut amount_msat, uint(&hop["amt_to_forward_msat"])),
            to: Some(text(&hop["pub_key"])),
        })
        .collect()
}

/// `None` for a payment that is still on its way. The destination is empty if LND does not say it.
fn sent(payment: &Value) -> Option<SentPayment> {
    let htlcs = array(&payment["htlcs"]);
    let (paths, destination, failure) = match payment["status"].as_str()? {
        "SUCCEEDED" => {
            let succeeded = htlcs.iter().filter(|h| h["status"] == "SUCCEEDED");
            let paths: Vec<_> = succeeded.map(path).collect();
            let destination = paths.first().and_then(|p| p.last()?.to.clone());
            (paths, destination, None)
        }
        "FAILED" => {
            let (path, destination, failure) = failure(payment);
            (path.into_iter().collect(), destination, Some(failure))
        }
        _ => return None,
    };
    Some(SentPayment {
        payment_hash: text(&payment["payment_hash"]),
        destination: destination.unwrap_or_default(),
        created_at: uint(&payment["creation_date"]),
        amount_msat: uint(&payment["value_msat"]),
        fee_msat: uint(&payment["fee_msat"]),
        paths,
        failure,
    })
}

/// How far a failed payment got, where it was going, and why it failed.
fn failure(payment: &Value) -> (Option<Vec<Hop>>, Option<String>, Failure) {
    // LND splits a payment into ever smaller parts, so the largest one tells most. Parts that
    // arrive while others fail run into a timeout, which says nothing about the cause.
    let attempt = array(&payment["htlcs"])
        .iter()
        .filter(|h| h["status"] == "FAILED" && h["failure"].is_object())
        .max_by_key(|h| {
            let code = &h["failure"]["code"];
            (
                code == "INCORRECT_OR_UNKNOWN_PAYMENT_DETAILS",
                code != "MPP_TIMEOUT",
                uint(&h["route"]["total_amt_msat"]),
            )
        });
    let Some(attempt) = attempt else {
        let reason = match payment["failure_reason"].as_str().unwrap_or_default() {
            "FAILURE_REASON_INSUFFICIENT_BALANCE" => Some(FailureReason::Balance),
            "FAILURE_REASON_NO_ROUTE" => Some(FailureReason::NoRoute),
            "FAILURE_REASON_TIMEOUT" => Some(FailureReason::Timeout),
            "FAILURE_REASON_INCORRECT_PAYMENT_DETAILS" => Some(FailureReason::Refused),
            _ => None,
        };
        return (None, None, Failure { reason, at: None });
    };
    let reason = match attempt["failure"]["code"].as_str().unwrap_or_default() {
        "TEMPORARY_CHANNEL_FAILURE" => FailureReason::Balance,
        "UNKNOWN_NEXT_PEER" | "CHANNEL_DISABLED" => FailureReason::Offline,
        "INCORRECT_OR_UNKNOWN_PAYMENT_DETAILS" => FailureReason::Refused,
        "MPP_TIMEOUT" => FailureReason::Timeout,
        code => FailureReason::Other(code.to_lowercase().replace('_', " ")),
    };
    let mut path = path(attempt);
    let destination = path.last().and_then(|h| h.to.clone());
    // Counts the nodes, starting with the sender, so it is also the place of the next channel.
    let source = uint(&attempt["failure"]["failure_source_index"]) as usize;
    let failed = path.drain(source.min(path.len())..).next();
    let at = failed.map(|hop| FailedHop {
        channel: hop.channel,
        from: path.last().and_then(|h| h.to.clone()),
        to: hop.to.unwrap_or_default(),
    });
    let reason = Some(reason);
    (Some(path), destination, Failure { reason, at })
}

/// `None` for an ordinary invoice.
fn hold_invoice(raw: &Value, secret: &str) -> Option<HoldInvoice> {
    let payment_hash = hex::encode(BASE64.decode(text(&raw["r_hash"])).ok()?);
    let can_settle = preimage::find(secret, uint(&raw["add_index"]), &payment_hash).is_some();
    // LND knows the secret of its ordinary invoices from the start.
    let is_unknown = text(&raw["r_preimage"]).is_empty() && raw["is_amp"] != true;
    if !can_settle && !is_unknown {
        return None;
    }
    Some(HoldInvoice {
        bolt11: text(&raw["payment_request"]),
        payment_hash,
        amount_msat: uint(&raw["value_msat"]),
        memo: text(&raw["memo"]),
        status: match raw["state"].as_str()? {
            "OPEN" => HoldStatus::Waiting,
            "ACCEPTED" => HoldStatus::Held,
            "SETTLED" => HoldStatus::Settled,
            _ => HoldStatus::Canceled,
        },
        can_settle,
    })
}

/// A payment that LND passed on. It only remembers those that arrived.
fn forwarded(event: &Value) -> Forward {
    let hop = |channel: &str, htlc: &str, amount: &str| Hop {
        channel: short_id(event[channel].as_str().unwrap_or_default()),
        htlc: event[htlc].as_str().and_then(|id| id.parse().ok()),
        amount_msat: uint(&event[amount]),
        to: None,
    };
    Forward {
        incoming: hop("chan_id_in", "incoming_htlc_id", "amt_in_msat"),
        outgoing: hop("chan_id_out", "outgoing_htlc_id", "amt_out_msat"),
        outcome: Outcome::Settled,
    }
}

impl LndNode {
    /// Everything this node passed on, asking for at most `page` of it at a time.
    async fn forwards_by(&self, page: usize) -> Result<Vec<Forward>> {
        let mut known = self.forwards.lock().await;
        loop {
            // Without a start time, LND only looks at the last day.
            let body = json!({
                "start_time": "1",
                "index_offset": known.len(),
                "num_max_events": page,
            });
            let reply = self.post("/v1/switch", body).await?;
            let new = array(&reply["forwarding_events"]);
            known.extend(new.iter().map(forwarded));
            if new.len() < page {
                return Ok(known.clone());
            }
        }
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.url))
            .header("Grpc-Metadata-macaroon", &self.macaroon)
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value> {
        let response = request
            .send()
            .await
            .map_err(|e| Error::unreachable(&self.name, e))?;
        let failed = !response.status().is_success();
        let body = response
            .json()
            .await
            .map_err(|e| Error::unreachable(&self.name, e))?;
        self.check(body, failed)
    }

    /// Unwraps LND's error shapes: `{message}` for unary calls and `{error: {message}}` in streams.
    fn check(&self, body: Value, failed: bool) -> Result<Value> {
        let error = body
            .get("error")
            .and_then(|e| e.get("message"))
            .or_else(|| body.get("message"));
        match error.and_then(Value::as_str) {
            Some(message) if failed || body.get("error").is_some() => {
                Err(Error::node(&self.name, message))
            }
            _ if failed => Err(Error::node(&self.name, body)),
            _ => Ok(body),
        }
    }

    async fn get(&self, path: &str) -> Result<Value> {
        self.send(self.request(Method::GET, path)).await
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.send(self.request(Method::POST, path).json(&body))
            .await
    }

    /// Reads the first message of a streaming call, then drops the stream.
    async fn first(&self, request: reqwest::RequestBuilder) -> Result<Value> {
        let unreachable = |e| Error::unreachable(&self.name, e);
        let mut response = request.send().await.map_err(unreachable)?;
        let mut buffer = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
            buffer.extend_from_slice(&chunk);
            if buffer.contains(&b'\n') {
                break;
            }
        }
        let line = buffer.split(|b| *b == b'\n').next().unwrap_or_default();
        let body = serde_json::from_slice(line).map_err(|e| Error::node(&self.name, e))?;
        Ok(self.check(body, false)?["result"].take())
    }

    /// LND marks a channel active slightly before its router can use it, and payments sent in
    /// between fail with a misleading "insufficient balance".
    async fn is_routable(&self, chan_id: &str) -> Result<bool> {
        if self.routable.lock().await.contains(chan_id) {
            return Ok(true);
        }
        let edge = match self.get(&format!("/v1/graph/edge/{chan_id}")).await {
            Ok(edge) => edge,
            // Not in the graph yet.
            Err(Error::Node { .. }) => return Ok(false),
            Err(e) => return Err(e),
        };
        let known = edge["node1_policy"].is_object() && edge["node2_policy"].is_object();
        if known {
            self.routable.lock().await.insert(chan_id.into());
        }
        Ok(known)
    }

    /// Who gets the money of an invoice. Empty if there is no invoice.
    async fn receiver(&self, bolt11: &str) -> Result<String> {
        if bolt11.is_empty() {
            return Ok(String::new());
        }
        if let Some(known) = self.receivers.lock().await.get(bolt11) {
            return Ok(known.clone());
        }
        let receiver = match self.get(&format!("/v1/payreq/{bolt11}")).await {
            Ok(invoice) => text(&invoice["destination"]),
            // One odd payment must not hide all others.
            Err(Error::Node { .. }) => String::new(),
            Err(e) => return Err(e),
        };
        let mut receivers = self.receivers.lock().await;
        receivers.insert(bolt11.into(), receiver.clone());
        Ok(receiver)
    }

    fn channel(&self, raw: &Value, state: ChannelState, peer_key: &str) -> Channel {
        let outpoint = text(&raw["channel_point"]);
        Channel {
            id: outpoint.clone(),
            funding_outpoint: Some(outpoint),
            short_id: raw["chan_id"].as_str().map(short_id),
            peer_pubkey: text(&raw[peer_key]),
            capacity_sat: uint(&raw["capacity"]),
            local_msat: uint(&raw["local_balance"]) * 1000,
            remote_msat: uint(&raw["remote_balance"]) * 1000,
            state,
            opened_by_us: raw["initiator"] == true || raw["initiator"] == "INITIATOR_LOCAL",
        }
    }
}

#[async_trait]
impl LightningNode for LndNode {
    async fn info(&self) -> Result<NodeInfo> {
        let info = self.get("/v1/getinfo").await?;
        Ok(NodeInfo {
            pubkey: text(&info["identity_pubkey"]),
            alias: text(&info["alias"]),
            version: text(&info["version"]),
            onion: array(&info["uris"])
                .iter()
                .filter_map(|uri| uri.as_str()?.split_once('@'))
                .map(|(_, address)| address.to_owned())
                .find(|address| address.contains(".onion:")),
            block_height: uint(&info["block_height"]) as u32,
            synced: info["synced_to_chain"] == true,
        })
    }

    async fn balance(&self) -> Result<Balance> {
        let chain = self.get("/v1/balance/blockchain").await?;
        let channels = self.get("/v1/balance/channels").await?;
        Ok(Balance {
            onchain_sat: uint(&chain["total_balance"]),
            onchain_spendable_sat: uint(&chain["confirmed_balance"])
                .saturating_sub(uint(&chain["reserved_balance_anchor_chan"])),
            lightning_sat: uint(&channels["local_balance"]["sat"]),
        })
    }

    async fn new_address(&self) -> Result<String> {
        Ok(text(
            &self.get("/v1/newaddress?type=WITNESS_PUBKEY_HASH").await?["address"],
        ))
    }

    async fn connect_peer(&self, pubkey: &str, address: &str) -> Result<()> {
        let body = json!({ "addr": { "pubkey": pubkey, "host": address }, "perm": false });
        match self.post("/v1/peers", body).await {
            Err(Error::Node { message, .. }) if message.contains("already connected") => Ok(()),
            other => other.map(drop),
        }
    }

    async fn open_channel(
        &self,
        pubkey: &str,
        address: &str,
        capacity_sat: u64,
        push_sat: u64,
    ) -> Result<()> {
        self.connect_peer(pubkey, address).await?;
        let key = hex::decode(pubkey).map_err(|e| Error::invalid(format!("bad pubkey: {e}")))?;
        let body = json!({
            "node_pubkey": BASE64.encode(key),
            "local_funding_amount": capacity_sat.to_string(),
            "push_sat": push_sat.to_string(),
        });
        unless_syncing("before the wallet is fully synced", || {
            self.post("/v1/channels", body.clone())
        })
        .await
        .map(drop)
    }

    async fn channels(&self) -> Result<Vec<Channel>> {
        let open = self.get("/v1/channels").await?;
        let pending = self.get("/v1/channels/pending").await?;
        let mut channels = Vec::new();
        for raw in array(&open["channels"]) {
            let state = match raw["active"] == true {
                false => ChannelState::Inactive,
                true if self.is_routable(&text(&raw["chan_id"])).await? => ChannelState::Active,
                true => ChannelState::Pending,
            };
            channels.push(self.channel(raw, state, "remote_pubkey"));
        }
        for (group, state) in [
            ("pending_open_channels", ChannelState::Pending),
            ("waiting_close_channels", ChannelState::Closing),
            ("pending_force_closing_channels", ChannelState::Closing),
        ] {
            channels.extend(
                array(&pending[group])
                    .iter()
                    .map(|c| self.channel(&c["channel"], state, "remote_node_pub")),
            );
        }
        Ok(channels)
    }

    async fn knows_channel(&self, short_id: &str) -> Result<bool> {
        let id = chan_id(short_id)
            .ok_or_else(|| Error::invalid(format!("`{short_id}` is not a short channel ID")))?;
        self.is_routable(&id.to_string()).await
    }

    async fn close_channel(&self, channel: &Channel, force: bool) -> Result<()> {
        let (txid, index) = channel
            .id
            .split_once(':')
            .ok_or_else(|| Error::invalid(format!("bad channel id `{}`", channel.id)))?;
        // Without `no_wait`, LND refuses to close while a payment is still settling.
        let mode = if force { "force=true" } else { "no_wait=true" };
        let path = format!("/v1/channels/{txid}/{index}?{mode}");
        self.first(self.request(Method::DELETE, &path))
            .await
            .map(drop)
    }

    async fn create_invoice(&self, amount_msat: u64, memo: &str) -> Result<Invoice> {
        let body = json!({ "value_msat": amount_msat.to_string(), "memo": memo });
        let reply = self.post("/v1/invoices", body).await?;
        let hash = BASE64
            .decode(text(&reply["r_hash"]))
            .map_err(|e| Error::node(&self.name, e))?;
        Ok(Invoice {
            bolt11: text(&reply["payment_request"]),
            payment_hash: hex::encode(hash),
        })
    }

    async fn create_hold_invoice(&self, amount_msat: u64, memo: &str) -> Result<Invoice> {
        let path = "/v1/invoices?reversed=true&num_max_invoices=1";
        let last = uint(&self.get(path).await?["last_index_offset"]);
        let hash = preimage::hash(&preimage::derive(&self.macaroon, last + 1));
        let body = json!({
            "hash": BASE64.encode(&hash),
            "value_msat": amount_msat.to_string(),
            "memo": memo,
        });
        let reply = self.post("/v2/invoices/hodl", body).await?;
        Ok(Invoice {
            bolt11: text(&reply["payment_request"]),
            payment_hash: hex::encode(hash),
        })
    }

    async fn hold_invoices(&self) -> Result<Vec<HoldInvoice>> {
        let path = format!("/v1/invoices?reversed=true&num_max_invoices={HISTORY}");
        let reply = self.get(&path).await?;
        let invoices = array(&reply["invoices"]).iter().rev();
        Ok(invoices
            .filter_map(|raw| hold_invoice(raw, &self.macaroon))
            .collect())
    }

    async fn settle_invoice(&self, payment_hash: &str) -> Result<()> {
        let raw = self.get(&format!("/v1/invoice/{payment_hash}")).await?;
        let preimage = preimage::find(&self.macaroon, uint(&raw["add_index"]), payment_hash)
            .ok_or_else(|| {
                Error::invalid("only the software that created this invoice can settle it")
            })?;
        let body = json!({ "preimage": BASE64.encode(preimage) });
        self.post("/v2/invoices/settle", body).await.map(drop)
    }

    async fn cancel_invoice(&self, payment_hash: &str) -> Result<()> {
        let hash = hex::decode(payment_hash)
            .map_err(|e| Error::invalid(format!("bad payment hash: {e}")))?;
        let body = json!({ "payment_hash": BASE64.encode(hash) });
        self.post("/v2/invoices/cancel", body).await.map(drop)
    }

    async fn create_offer(&self, amount_msat: Option<u64>, description: &str) -> Result<Offer> {
        // LND wants a description for every offer with an amount.
        let description = match description {
            "" if amount_msat.is_some() => format!("Offer of {}", self.name),
            _ => description.into(),
        };
        // LND would rather hide behind a neighbor, which only works if that one has more channels.
        let mut body = json!({ "description": description, "public_node_id": true });
        if let Some(amount) = amount_msat {
            body["amount_msat"] = json!(amount.to_string());
        }
        let reply = self.post("/v2/invoices/createoffer", body).await;
        let reply = reply.map_err(|e| match e {
            Error::Node { message, .. } if message == "Not Found" => Error::invalid(NEEDS_OPTIONS),
            e => e,
        })?;
        Ok(Offer {
            bolt12: text(&reply["offer"]),
            amount_msat,
            description,
        })
    }

    async fn paid_offers(&self) -> Result<Vec<String>> {
        let path = format!("/v1/invoices?reversed=true&num_max_invoices={HISTORY}");
        let reply = self.get(&path).await?;
        Ok(array(&reply["invoices"])
            .iter()
            .filter(|raw| raw["bolt12_detail"].is_object())
            .filter_map(|raw| BASE64.decode(raw["r_hash"].as_str()?).ok())
            .map(hex::encode)
            .collect())
    }

    async fn pay_invoice(&self, bolt11: &str) -> Result<Payment> {
        let request = self.request(Method::POST, "/v2/router/send").json(&json!({
            "payment_request": bolt11,
            "timeout_seconds": PAYMENT_TIMEOUT_SECS,
            // LND's default fee limit is zero, which rules out every multi-hop route.
            "fee_limit_sat": "100000",
            "no_inflight_updates": true,
        }));
        // The wait for the outcome ends first, and says what that means.
        let request = request.timeout(OUTCOME_TIMEOUT * 2);
        let result = crate::outcome(&self.name, OUTCOME_TIMEOUT, self.first(request)).await?;
        if result["status"] != "SUCCEEDED" {
            let reason = match result["failure_reason"].as_str().unwrap_or_default() {
                "FAILURE_REASON_INSUFFICIENT_BALANCE" => "not enough balance in active channels",
                "FAILURE_REASON_NO_ROUTE" => "no route could carry it",
                "FAILURE_REASON_TIMEOUT" => "it took too long",
                "FAILURE_REASON_INCORRECT_PAYMENT_DETAILS" => "the receiver did not accept it",
                other => other,
            };
            return Err(Error::node(&self.name, format!("payment failed: {reason}")));
        }
        Ok(Payment {
            payment_hash: text(&result["payment_hash"]),
            amount_msat: uint(&result["value_msat"]),
            fee_msat: uint(&result["fee_msat"]),
            held: false,
        })
    }

    async fn sent_payments(&self, latest: usize) -> Result<Vec<SentPayment>> {
        let path =
            format!("/v1/payments?include_incomplete=true&reversed=true&max_payments={latest}");
        let reply = self.get(&path).await?;
        let mut payments = Vec::new();
        for raw in array(&reply["payments"]) {
            let Some(mut payment) = sent(raw) else {
                continue;
            };
            if payment.destination.is_empty() {
                payment.destination = self.receiver(&text(&raw["payment_request"])).await?;
            }
            payments.push(payment);
        }
        Ok(payments)
    }

    async fn forwards(&self) -> Result<Vec<Forward>> {
        self.forwards_by(FORWARDS).await
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn offers_depend_on_an_option() {
        use boltyard_core::{NodeKind, NodeSpec};
        for kind in [NodeKind::Lnd, NodeKind::Litd] {
            let mut node = NodeSpec::new("alice", kind);
            assert!(!super::receives_offers(&node));
            let prefix = if kind == NodeKind::Litd { "lnd." } else { "" };
            node.args = vec![format!("--{prefix}protocol.bolt12-offers")];
            assert!(super::receives_offers(&node));
            node.args = vec![format!("--{prefix}protocol.bolt12-offers=false")];
            assert!(!super::receives_offers(&node));
            let own = crate::startup(kind).text();
            node.args.clear();
            node.command = Some(format!("{own}\n  --{prefix}protocol.bolt12-offers"));
            assert!(super::receives_offers(&node));
        }
    }

    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn attempt(sat: u64, code: &str, source: u64) -> Value {
        let hop = |id: u64, to: &str| json!({ "chan_id": (id << 40).to_string(), "pub_key": to });
        json!({
            "status": "FAILED",
            "route": {
                "total_amt_msat": (sat * 1000).to_string(),
                "hops": [hop(1, "bob"), hop(2, "carol"), hop(3, "dave")],
            },
            "failure": { "code": code, "failure_source_index": source },
        })
    }

    fn failed(reason: &str, htlcs: &[Value]) -> SentPayment {
        let raw = json!({ "status": "FAILED", "failure_reason": reason, "htlcs": htlcs });
        sent(&raw).unwrap()
    }

    #[test]
    fn a_failed_payment_ends_before_the_channel_that_failed() {
        // The last part arrived, and waited for the others until it ran into a timeout.
        let htlcs = [
            attempt(500, "TEMPORARY_CHANNEL_FAILURE", 2),
            attempt(250, "TEMPORARY_CHANNEL_FAILURE", 1),
            attempt(900, "MPP_TIMEOUT", 3),
        ];
        let payment = failed("FAILURE_REASON_TIMEOUT", &htlcs);
        assert_eq!(payment.destination, "dave");
        let channels: Vec<_> = payment.paths[0].iter().map(|h| &*h.channel).collect();
        assert_eq!(channels, ["1x0x0", "2x0x0"]);
        let failure = payment.failure.unwrap();
        assert_eq!(failure.reason, Some(FailureReason::Balance));
        let at = failure.at.unwrap();
        assert_eq!((&*at.channel, &*at.to), ("3x0x0", "dave"));
        assert_eq!(at.from.as_deref(), Some("carol"));
    }

    #[test]
    fn a_refused_payment_went_all_the_way() {
        let htlcs = [attempt(500, "INCORRECT_OR_UNKNOWN_PAYMENT_DETAILS", 3)];
        let payment = failed("FAILURE_REASON_INCORRECT_PAYMENT_DETAILS", &htlcs);
        assert_eq!(payment.paths[0].len(), 3);
        let failure = payment.failure.unwrap();
        assert_eq!(
            (failure.reason, failure.at),
            (Some(FailureReason::Refused), None)
        );
    }

    #[test]
    fn a_payment_can_fail_before_it_leaves() {
        let payment = failed("FAILURE_REASON_INSUFFICIENT_BALANCE", &[]);
        assert!(payment.paths.is_empty());
        assert_eq!(
            payment.failure.unwrap().reason,
            Some(FailureReason::Balance)
        );
        assert_eq!(sent(&json!({ "status": "IN_FLIGHT" })), None);
    }

    #[test]
    fn short_channel_ids_convert_both_ways() {
        let id = 118_747_255_865_345;
        assert_eq!(short_id(&id.to_string()), "108x1x1");
        assert_eq!(chan_id("108x1x1"), Some(id));
        assert_eq!(chan_id("108x1"), None);
        assert_eq!(chan_id("one"), None);
    }

    #[tokio::test]
    async fn only_a_syncing_node_is_asked_again() {
        let asked = AtomicUsize::new(0);
        let answers = |answers: &'static [Option<&str>]| {
            asked.store(0, Ordering::Relaxed);
            unless_syncing("syncing", || async {
                match answers[asked.fetch_add(1, Ordering::Relaxed)] {
                    Some(message) => Err(Error::node("alice", message)),
                    None => Ok(()),
                }
            })
        };
        assert!(answers(&[Some("still syncing"), None]).await.is_ok());
        assert_eq!(asked.load(Ordering::Relaxed), 2);
        assert!(answers(&[Some("no money"), None]).await.is_err());
        assert_eq!(asked.load(Ordering::Relaxed), 1);
    }

    /// Answers like LND with three forwards, and tells which ones it was asked for.
    async fn passes_on_three(server: tokio::net::TcpListener, asked: &Mutex<Vec<u64>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        loop {
            let (mut stream, _) = server.accept().await.unwrap();
            let mut request = Vec::new();
            let body: Value = loop {
                stream.read_buf(&mut request).await.unwrap();
                let text = String::from_utf8_lossy(&request);
                let body = text.split_once("\r\n\r\n").map(|(_, body)| body);
                if let Some(body) = body.and_then(|b| serde_json::from_str(b).ok()) {
                    break body;
                }
            };
            let (from, most) = (uint(&body["index_offset"]), uint(&body["num_max_events"]));
            asked.lock().await.push(from);
            let events: Vec<_> = (from..3.min(from + most))
                .map(|n| json!({ "amt_in_msat": n.to_string() }))
                .collect();
            let reply = json!({ "forwarding_events": events }).to_string();
            let head = "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length:";
            let reply = format!("{head} {}\r\n\r\n{reply}", reply.len());
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    }

    #[tokio::test]
    async fn every_forward_is_read_once() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let node = LndNode {
            name: "alice".into(),
            url: format!("http://{}", server.local_addr().unwrap()),
            macaroon: String::new(),
            http: http::plain_client("alice").unwrap(),
            routable: Mutex::default(),
            receivers: Mutex::default(),
            forwards: Mutex::default(),
        };
        let asked = Mutex::default();
        let read = async {
            for _ in 0..2 {
                let all = node.forwards_by(2).await.unwrap();
                let amounts: Vec<_> = all.iter().map(|f| f.incoming.amount_msat).collect();
                assert_eq!(amounts, [0, 1, 2]);
            }
        };
        tokio::select! {
            () = read => {}
            () = passes_on_three(server, &asked) => {}
        }
        assert_eq!(*asked.lock().await, [0, 2, 3]);
    }
}

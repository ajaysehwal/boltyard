use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE};
use boltyard_core::{
    Balance, Capabilities, Channel, ChannelState, ConnectInfo, ContainerSpec, Credential, Driver,
    Error, FailedHop, Failure, FailureReason, Forward, Hop, Invoice, LightningNode, Login, Micros,
    NodeAccess, NodeContext, NodeInfo, NodeSpec, Offer, Outcome, Payment, Report, Result,
    SentPayment, Startup,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{P2P_PORT, bitcoind, cln_events, connect, http, lnd::unless_syncing};

const REST_PORT: u16 = 3010;
const GRPC_PORT: u16 = 9736;
const DATA_DIR: &str = "/root/.lightning";
const CERT_PATH: &str = "/root/.lightning/regtest/server.pem";
/// Signed the certificates of both APIs. They are valid for `localhost`, but not for `127.0.0.1`.
const CA_PATH: &str = "/root/.lightning/regtest/ca.pem";
const CLIENT_CERT_PATH: &str = "/root/.lightning/regtest/client.pem";
const CLIENT_KEY_PATH: &str = "/root/.lightning/regtest/client-key.pem";
const PAYMENT_TIMEOUT_SECS: u32 = 60;
/// How long to wait for the receiver of an offer to answer with an invoice.
const OFFER_TIMEOUT_SECS: u64 = 20;
/// How long to wait for the outcome of a payment. Shorter than any call may take. CLN reports a
/// failure without waiting for the parts that arrived, so only a node that hangs reaches it.
const OUTCOME_TIMEOUT: Duration = Duration::from_secs(80);
/// Where failed payments are kept in the node's own database, because CLN forgets why they failed,
/// and forgets those that never left the node altogether.
pub(crate) const FAILED: [&str; 2] = ["boltyard", "failed"];

/// The certificates are valid for this name of the computer, but not for its IP address.
const HOST: &str = "localhost";

/// What a rune can be used for.
struct Rune {
    name: &'static str,
    about: &'static str,
    file: &'static str,
    /// The conditions, each a list of alternatives. Without any, it can be used for everything.
    only: &'static [&'static [&'static str]],
    /// Something to ask the REST API that it allows.
    ask: &'static str,
}

const RUNES: [Rune; 3] = [
    Rune {
        name: "Full",
        about: "Can do everything.",
        file: "admin.rune",
        only: &[],
        ask: "getinfo",
    },
    Rune {
        name: "Read-only",
        about: "Can see everything, but change nothing.",
        file: "readonly.rune",
        // What Core Lightning itself calls read-only. The data store can hold secrets.
        only: &[
            &["method^list", "method^get", "method=summary"],
            &["method/listdatastore"],
        ],
        ask: "getinfo",
    },
    Rune {
        name: "Invoices",
        about: "Can create and see invoices, but cannot pay.",
        file: "invoice.rune",
        only: &[&[
            "method=invoice",
            "method=listinvoices",
            "method=waitinvoice",
            "method=waitanyinvoice",
            "method=decode",
        ]],
        ask: "listinvoices",
    },
];

/// What wallets such as Zeus scan.
fn link(address: &str, rune: &str) -> String {
    // Runes are URL-safe base64, where only the padding needs escaping.
    let encoded = rune.replace('=', "%3D");
    format!("clnrest+https://{address}?rune={encoded}")
}

pub struct Cln;

#[async_trait]
impl Driver for Cln {
    fn capabilities(&self, _spec: &NodeSpec) -> Capabilities {
        Capabilities {
            create_offers: true,
            pay_offers: true,
            splicing: false,
            hold_invoices: false,
            remote_port: Some(REST_PORT),
            lnc: false,
            lnc_built_in: false,
        }
    }

    fn startup(&self) -> Startup {
        let mut options: Vec<String> = [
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
            "--alias={{name}}",
        ]
        .map(String::from)
        .into();
        options.extend([
            format!("--clnrest-port={REST_PORT}"),
            format!("--grpc-port={GRPC_PORT}"),
            "--bitcoin-rpcconnect={{backendName}}".into(),
            format!("--bitcoin-rpcport={}", bitcoind::RPC_PORT),
            "--bitcoin-rpcuser={{rpcUser}}".into(),
            "--bitcoin-rpcpassword={{rpcPass}}".into(),
            format!("--addr=0.0.0.0:{P2P_PORT}"),
        ]);
        let required = [
            ("--clnrest-host", ""),
            ("--clnrest-port", "3010"),
            ("--grpc-host", ""),
            ("--grpc-port", "9736"),
            ("--bitcoin-rpcconnect", ""),
            ("--bitcoin-rpcuser", bitcoind::RPC_USER),
            ("--bitcoin-rpcpassword", bitcoind::RPC_PASSWORD),
            ("--addr", ":9735"),
        ];
        Startup {
            program: "lightningd",
            options,
            required: required.map(|(o, end)| (o.into(), end)).into(),
        }
    }

    fn container(&self, ctx: &NodeContext<'_>) -> Result<ContainerSpec> {
        let spec = ctx.spec;
        let mut cmd = crate::options(spec, ctx.bitcoind_host)?;
        if let Some(tor) = ctx.tor {
            // It announces its onion address instead.
            cmd.retain(|option| !option.starts_with("--addr="));
            cmd.extend([
                format!("--bind-addr=0.0.0.0:{P2P_PORT}"),
                format!("--proxy={}:{}", tor.host, tor.socks_port),
                format!("--tor-service-password={}", tor.password),
                // Derived from the node's key, so the address never changes.
                format!(
                    "--addr=statictor:{}:{}/torport={P2P_PORT}",
                    tor.host, tor.control_port
                ),
            ]);
        }
        cmd.extend(spec.args.iter().cloned());
        let mut env = spec.env.clone();
        env.insert("LIGHTNINGD_NETWORK".into(), "regtest".into());
        Ok(ContainerSpec {
            image: crate::image(spec),
            cmd,
            env,
            ports: vec![P2P_PORT, REST_PORT, GRPC_PORT],
            data_dir: DATA_DIR.into(),
        })
    }

    async fn connect(&self, name: &str, access: &dyn NodeAccess) -> Result<Arc<dyn LightningNode>> {
        let starting = |e| Error::unreachable(name, e);
        let files = async {
            let cert = access.read_file(CERT_PATH).await?;
            Ok((cert, rune(access).await?))
        };
        let (cert, rune) = match files.await {
            Ok(files) => files,
            Err(error) => {
                // Fails when the container has stopped by now, which is what this is for.
                let _ = access.exec(&["sh", "-c", GIVE_UP]).await;
                return Err(starting(error));
            }
        };
        let node = ClnNode {
            name: name.into(),
            url: format!("https://127.0.0.1:{}", access.host_port(REST_PORT)?),
            rune,
            http: http::pinned_client(name, &cert).map_err(starting)?,
        };
        node.info().await.map_err(starting)?;
        Ok(Arc::new(node))
    }

    async fn connect_info(&self, access: &dyn NodeAccess) -> Result<ConnectInfo> {
        let mut certificates = Vec::new();
        for (label, path) in [
            ("CA certificate", CA_PATH),
            ("Client certificate (gRPC)", CLIENT_CERT_PATH),
            ("Client key (gRPC)", CLIENT_KEY_PATH),
        ] {
            let file = path.rsplit('/').next().unwrap_or(path);
            let pem = access.read_file(path).await?;
            certificates.push(connect::pem(label, file, pem));
        }
        let addresses = vec![
            connect::address(access, "gRPC", "", HOST, GRPC_PORT)?,
            connect::address(access, "REST", "https://", HOST, REST_PORT)?,
        ];
        let base64 = |at: usize| certificates[at].format("Base64").unwrap_or_default();
        let (grpc, rest) = (&addresses[0].value, &addresses[1].value);
        let mut runes = Vec::new();
        for kind in &RUNES {
            let rune = limited_rune(access, kind.only).await?;
            let mut lines = vec![
                ("CLN_NETWORK", "regtest"),
                ("CLN_REST_URL", rest),
                ("CLN_RUNE", &rune),
                ("CLN_CA_CERT_BASE64", base64(0)),
            ];
            // gRPC knows no limits: whoever has the client certificate can do everything.
            if kind.only.is_empty() {
                lines.extend([
                    ("CLN_GRPC_HOST", grpc.as_str()),
                    ("CLN_CLIENT_CERT_BASE64", base64(1)),
                    ("CLN_CLIENT_KEY_BASE64", base64(2)),
                ]);
            }
            let mut secret = connect::text("Rune", Some(kind.file), &rune);
            // A rune is base64 already, of the kind that is safe in links.
            if let Ok(bytes) = URL_SAFE.decode(&rune) {
                secret
                    .formats
                    .push(Credential::new("Hex", hex::encode(bytes)));
            }
            runes.push(Login {
                name: kind.name.into(),
                about: kind.about.into(),
                secrets: vec![secret],
                links: vec![Credential::new(
                    "Wallet link (REST)",
                    link(rest.trim_start_matches("https://"), &rune),
                )],
                env: connect::env(&lines),
                curl: Some(format!(
                    "curl --insecure --request POST --header 'Rune: {rune}' {rest}/v1/{}",
                    kind.ask
                )),
            });
        }
        Ok(ConnectInfo {
            addresses,
            logins: runes,
            certificates,
            ..ConnectInfo::default()
        })
    }

    async fn wallet_link(
        &self,
        access: &dyn NodeAccess,
        address: &str,
    ) -> Result<(String, Credential)> {
        let rune = rune(access).await?;
        Ok((link(address, &rune), Credential::new("Rune", rune)))
    }
}

/// Stops the container if CLN has exited.
///
/// When its data exists already, the image waits for CLN to start, even if that refused its
/// configuration and will never do so. Without the wait, the image stops by itself.
const GIVE_UP: &str = r#"
runs() { grep -qsx "$1" /proc/[0-9]*/comm; }
gone() { runs inotifywait && ! runs lightningd; }
gone && sleep 0.5 && gone || exit 0
for process in /proc/[0-9]*; do
  if grep -qsx inotifywait "$process/comm"; then kill "${process#/proc/}"; fi
done
"#;

/// CLN's API token, which can do everything.
async fn rune(access: &dyn NodeAccess) -> Result<String> {
    limited_rune(access, &[]).await
}

/// A rune with these conditions. Reuses one that exists, so that new ones do not pile up.
async fn limited_rune(access: &dyn NodeAccess, only: &[&[&str]]) -> Result<String> {
    let call = async |args: &[&str]| -> Result<Value> {
        let command = [&["lightning-cli", "--network=regtest"], args].concat();
        let reply = access.exec(&command).await?;
        serde_json::from_str(&reply).map_err(|e| Error::node("lightning-cli", e))
    };
    let known = call(&["showrunes"]).await?;
    let usable = array(&known["runes"])
        .iter()
        .find(|r| r["blacklisted"] != true && r["stored"] != false && conditions(r) == only);
    if let Some(rune) = usable {
        return Ok(text(&rune["rune"]));
    }
    let restrictions = format!("restrictions={}", json!(only));
    let created = match only {
        [] => call(&["createrune"]).await?,
        _ => call(&["createrune", "-k", &restrictions]).await?,
    };
    Ok(text(&created["rune"]))
}

/// The conditions of a rune, written the way they are given to `createrune`.
fn conditions(rune: &Value) -> Vec<Vec<String>> {
    let condition = |c: &Value| {
        ["fieldname", "condition", "value"]
            .map(|part| text(&c[part]))
            .concat()
    };
    array(&rune["restrictions"])
        .iter()
        .map(|r| array(&r["alternatives"]).iter().map(condition).collect())
        .collect()
}

pub(crate) struct ClnNode {
    pub(crate) name: String,
    url: String,
    rune: String,
    http: reqwest::Client,
}

pub(crate) fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

pub(crate) fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn msat(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// CLN does not remember routes, only what it handed to its own channels.
fn sent(parts: &[Value], htlcs: &[Value], notes: &[Note]) -> Vec<SentPayment> {
    let mut attempts: HashMap<&str, Vec<&Value>> = HashMap::new();
    for part in parts {
        let hash = part["payment_hash"].as_str().unwrap_or_default();
        attempts.entry(hash).or_default().push(part);
    }
    let mut payments = Vec::new();
    for (hash, parts) in &attempts {
        let with = |status: &str| -> Vec<&Value> {
            let parts = parts.iter().filter(|p| p["status"] == status);
            parts.copied().collect()
        };
        let complete = with("complete");
        if !complete.is_empty() {
            payments.push(succeeded(hash, &complete, htlcs));
        } else if with("pending").is_empty() {
            let note = notes.iter().find(|n| n.payment_hash == *hash);
            payments.extend(failed(hash, parts, htlcs, note));
        }
    }
    let unsent = notes
        .iter()
        .filter(|n| !attempts.contains_key(&*n.payment_hash));
    payments.extend(unsent.map(|note| SentPayment {
        payment_hash: note.payment_hash.clone(),
        destination: note.destination.clone(),
        created_at: note.failed_at,
        amount_msat: note.amount_msat,
        fee_msat: 0,
        paths: Vec::new(),
        failure: Some(note.failure()),
    }));
    payments
}

fn succeeded(hash: &str, parts: &[&Value], htlcs: &[Value]) -> SentPayment {
    let mut htlcs: Vec<_> = htlcs.iter().collect();
    let sum = |key: &str| parts.iter().map(|p| msat(&p[key])).sum::<u64>();
    let amount_msat = sum("amount_msat");
    // Failed attempts look the same but come before the successful one, so start with the latest.
    let paths = parts.iter().rev().filter_map(|part| {
        let at = first_hop(part, &htlcs)?;
        Some(vec![hop(htlcs.remove(at))])
    });
    SentPayment {
        payment_hash: hash.into(),
        destination: text(&parts[0]["destination"]),
        created_at: created_at(parts[parts.len() - 1]),
        amount_msat,
        fee_msat: sum("amount_sent_msat").saturating_sub(amount_msat),
        paths: paths.collect(),
        failure: None,
    }
}

fn failed(
    hash: &str,
    parts: &[&Value],
    htlcs: &[Value],
    note: Option<&Note>,
) -> Option<SentPayment> {
    let latest = parts.last()?;
    // Other software can have tried again since.
    let note = note.filter(|n| n.failed_at >= created_at(latest));
    let largest = parts.iter().max_by_key(|p| msat(&p["amount_msat"]))?;
    let htlcs: Vec<_> = htlcs.iter().collect();
    let path = first_hop(largest, &htlcs).map(|at| vec![hop(htlcs[at])]);
    Some(SentPayment {
        payment_hash: hash.into(),
        destination: text(&latest["destination"]),
        created_at: created_at(latest),
        amount_msat: note.map_or_else(|| msat(&largest["amount_msat"]), |n| n.amount_msat),
        fee_msat: 0,
        paths: path.into_iter().collect(),
        failure: Some(note.map(Note::failure).unwrap_or_default()),
    })
}

fn created_at(part: &Value) -> u64 {
    part["created_at"].as_u64().unwrap_or(0)
}

/// The place of the latest payment on a channel that belongs to this part.
fn first_hop(part: &Value, htlcs: &[&Value]) -> Option<usize> {
    htlcs.iter().rposition(|h| {
        h["direction"] == "out"
            && h["payment_hash"] == part["payment_hash"]
            && h["amount_msat"] == part["amount_sent_msat"]
    })
}

fn hop(htlc: &Value) -> Hop {
    Hop {
        channel: text(&htlc["short_channel_id"]),
        htlc: htlc["id"].as_u64(),
        amount_msat: msat(&htlc["amount_msat"]),
        to: None,
    }
}

/// What Boltyard saves about a payment that failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Note {
    pub(crate) payment_hash: String,
    pub(crate) destination: String,
    pub(crate) amount_msat: u64,
    /// In seconds since 1970.
    pub(crate) failed_at: u64,
    /// In CLN's own words.
    message: String,
    /// The public keys of both ends of the channel that failed.
    ends: Option<(String, String)>,
}

impl Note {
    /// `None` for what has no payment hash of its own, such as a BOLT 12 offer. CLN crashes when a
    /// key that ends in an empty text is written twice.
    fn new(invoice: &Value, message: &str) -> Option<Self> {
        let payment_hash = invoice["payment_hash"].as_str().filter(|h| !h.is_empty())?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Some(Self {
            payment_hash: payment_hash.into(),
            destination: text(&invoice["payee"]),
            amount_msat: msat(&invoice["amount_msat"]),
            failed_at: now.as_secs(),
            message: message.into(),
            ends: None,
        })
    }

    pub(crate) fn failure(&self) -> Failure {
        let blamed = blamed_channel(&self.message);
        if blamed.is_some() && self.ends.is_none() {
            // Without its ends, nobody can be named.
            return Failure {
                reason: Some(FailureReason::NoRoute),
                at: None,
            };
        }
        let at = blamed.zip(self.ends.clone());
        Failure {
            reason: Some(reason(&self.message)),
            at: at.map(|((channel, _), (from, to))| FailedHop {
                channel: channel.into(),
                from: Some(from),
                to,
            }),
        }
    }
}

/// The channel that a message of `xpay` blames, and its direction. It reads like
/// `We got temporary_channel_failure for 138x1x0/0` or `but 138x1x0/0 layer xpay says max is`.
fn blamed_channel(message: &str) -> Option<(&str, u64)> {
    let (_, rest) = message
        .rsplit_once("We got ")
        .or_else(|| message.rsplit_once(", but "))?;
    rest.split([' ', '(', ')', ',', '.']).find_map(|word| {
        let (channel, direction) = word.split_once('/')?;
        let is_id = channel.split('x').count() == 3
            && channel.split('x').all(|part| part.parse::<u32>().is_ok());
        is_id.then_some((channel, direction.parse().ok()?))
    })
}

/// CLN only explains itself in words, so what they do not say clearly stays in its words.
fn reason(message: &str) -> FailureReason {
    let has = |words| message.contains(words);
    if let Some((_, rest)) = message.rsplit_once("We got ") {
        let code = rest.split(' ').next().unwrap_or_default();
        return match code {
            // Sent for both, but a channel whose peer is gone is also disabled.
            "temporary_channel_failure" if has("disabled") => FailureReason::Offline,
            "temporary_channel_failure" => FailureReason::Balance,
            "unknown_next_peer" | "channel_disabled" => FailureReason::Offline,
            _ => FailureReason::Other(code.replace('_', " ")),
        };
    }
    if has("incorrect_or_unknown_payment_details") {
        FailureReason::Refused
    } else if has("Total source capacity") || has("source has maximum") || has("says max is") {
        FailureReason::Balance
    } else if has("channels to the source are disabled") {
        FailureReason::Offline
    } else if has("Timed out") {
        FailureReason::Timeout
    } else if has("could not find a usable set of paths") {
        FailureReason::NoRoute
    } else {
        FailureReason::Other(message.into())
    }
}

/// Why the receiver of an offer did not send an invoice. It repeats the whole request first.
fn refusal(answer: &str) -> String {
    let words = match answer.split_once(": ") {
        Some((request, words)) if request.starts_with("lnr1") => words,
        _ => answer,
    };
    format!("the receiver did not send an invoice for this offer: {words}")
}

/// Where a payment came from, and where it was passed on to.
pub(crate) fn hops(raw: &Value) -> (Hop, Hop) {
    let hop = |channel: &str, htlc: &str, amount: &str| Hop {
        channel: text(&raw[channel]),
        htlc: raw[htlc].as_u64(),
        amount_msat: msat(&raw[amount]),
        to: None,
    };
    (
        hop("in_channel", "in_htlc_id", "in_msat"),
        hop("out_channel", "out_htlc_id", "out_msat"),
    )
}

/// `None` for a payment that is still on its way.
pub(crate) fn forwarded(raw: &Value) -> Option<Forward> {
    let outcome = match raw["status"].as_str()? {
        "settled" => Outcome::Settled,
        "failed" => Outcome::Returned,
        "local_failed" => Outcome::Failed(match raw["failure_reason"].as_str() {
            Some("outgoing_peer_offline") => FailureReason::Offline,
            _ => match raw["failreason"].as_str().unwrap_or_default() {
                "WIRE_TEMPORARY_CHANNEL_FAILURE" => FailureReason::Balance,
                "WIRE_UNKNOWN_NEXT_PEER" => FailureReason::Offline,
                code => {
                    let words = code.trim_start_matches("WIRE_").to_lowercase();
                    FailureReason::Other(words.replace('_', " "))
                }
            },
        }),
        _ => return None,
    };
    let (incoming, outgoing) = hops(raw);
    Some(Forward {
        incoming,
        outgoing,
        outcome,
    })
}

impl ClnNode {
    fn request(&self, method: &str, params: &Value) -> reqwest::RequestBuilder {
        self.http
            .post(format!("{}/v1/{method}", self.url))
            .header("Rune", &self.rune)
            .json(params)
    }

    pub(crate) async fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.send(method, self.request(method, &params)).await
    }

    /// Answers when something happens that has at least the given number.
    pub(crate) async fn wait(&self, params: Value) -> Result<Value> {
        self.send("wait", self.request("wait", &params).timeout(http::ENDLESS))
            .await
    }

    async fn send(&self, method: &str, request: reqwest::RequestBuilder) -> Result<Value> {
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
        let message = match (body["data"]["error"].as_str(), body["message"].as_str()) {
            (Some(answer), _) if method == "fetchinvoice" => refusal(answer),
            (_, Some(message)) => message.into(),
            _ => body.to_string(),
        };
        Err(Error::node(&self.name, message))
    }

    async fn note_failure(&self, invoice: &Value, message: &str) -> Result<()> {
        let Some(mut note) = Note::new(invoice, message) else {
            return Ok(());
        };
        if let Some((channel, direction)) = blamed_channel(message) {
            let known = self
                .call("listchannels", json!({ "short_channel_id": channel }))
                .await?;
            let side = array(&known["channels"])
                .iter()
                .find(|c| c["direction"] == direction);
            note.ends = side.map(|c| (text(&c["source"]), text(&c["destination"])));
        }
        let params = json!({
            "key": [FAILED[0], FAILED[1], note.payment_hash],
            "string": json!(note).to_string(),
            "mode": "create-or-replace",
        });
        self.call("datastore", params).await.map(drop)
    }

    /// Pays an invoice of either kind. `invoice` is what it says.
    async fn pay(&self, invstring: &str, invoice: &Value) -> Result<Payment> {
        let params = json!({ "invstring": invstring, "retry_for": PAYMENT_TIMEOUT_SECS });
        let paid = self.call("xpay", params);
        let paid = match crate::outcome(&self.name, OUTCOME_TIMEOUT, paid).await {
            Err(Error::Node { node, message }) => {
                // Failing to save it must not hide why the payment failed.
                let _ = self.note_failure(invoice, &message).await;
                return Err(Error::Node { node, message });
            }
            result => result?,
        };
        let amount_msat = msat(&paid["amount_msat"]);
        let sent = msat(&paid["amount_sent_msat"]);
        Ok(Payment {
            payment_hash: text(&invoice["payment_hash"]),
            amount_msat,
            fee_msat: sent.saturating_sub(amount_msat),
            held: false,
        })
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
        self.pay(bolt11, &invoice).await
    }

    async fn create_offer(&self, amount_msat: Option<u64>, description: &str) -> Result<Offer> {
        let amount = amount_msat.map_or_else(|| json!("any"), |msat| json!(msat));
        let params = json!({ "amount": amount, "description": description });
        let reply = self.call("offer", params).await?;
        Ok(Offer {
            bolt12: text(&reply["bolt12"]),
            amount_msat,
            description: description.into(),
        })
    }

    async fn decode_offer(&self, bolt12: &str) -> Result<Offer> {
        let offer = self.call("decode", json!({ "string": bolt12 })).await?;
        if offer["type"] != "bolt12 offer" || offer["valid"] != true {
            return Err(Error::invalid("this is not a valid BOLT 12 offer"));
        }
        if let Some(currency) = offer["offer_currency"].as_str() {
            return Err(Error::invalid(format!(
                "this offer asks for {currency}, but only offers in bitcoin can be paid"
            )));
        }
        Ok(Offer {
            bolt12: bolt12.into(),
            amount_msat: offer["offer_amount_msat"].as_u64(),
            description: text(&offer["offer_description"]),
        })
    }

    async fn pay_offer(&self, bolt12: &str, amount_msat: Option<u64>) -> Result<Payment> {
        // Paying the offer itself would not tell the payment hash.
        let mut params = json!({ "offer": bolt12, "timeout": OFFER_TIMEOUT_SECS });
        if let Some(amount) = amount_msat {
            params["amount_msat"] = json!(amount);
        }
        let silent = |message: &str| {
            message.contains("Timeout waiting") || message.contains("unknown next peer")
        };
        let reply = self.call("fetchinvoice", params).await;
        let reply = reply.map_err(|e| match e {
            Error::Node { node, message } if silent(&message) => Error::node(
                &node,
                "the receiver of this offer did not answer. It may be stopped",
            ),
            e => e,
        })?;
        let bolt12 = text(&reply["invoice"]);
        let invoice = self.call("decode", json!({ "string": bolt12 })).await?;
        let invoice = json!({
            "payment_hash": invoice["invoice_payment_hash"],
            "payee": invoice["invoice_node_id"],
            "amount_msat": invoice["invoice_amount_msat"],
        });
        self.pay(&bolt12, &invoice).await
    }

    async fn follow(&self, since: Micros, report: &Report<'_>) -> Result<()> {
        cln_events::follow(self, since, report).await
    }

    async fn sent_payments(&self, _latest: usize) -> Result<Vec<SentPayment>> {
        let (parts, htlcs, notes) = tokio::try_join!(
            self.call("listsendpays", json!({})),
            self.call("listhtlcs", json!({})),
            self.call("listdatastore", json!({ "key": FAILED })),
        )?;
        let notes: Vec<Note> = array(&notes["datastore"])
            .iter()
            .filter_map(|entry| serde_json::from_str(entry["string"].as_str()?).ok())
            .collect();
        Ok(sent(
            array(&parts["payments"]),
            array(&htlcs["htlcs"]),
            &notes,
        ))
    }

    async fn forwards(&self) -> Result<Vec<Forward>> {
        let reply = self.call("listforwards", json!({})).await?;
        Ok(array(&reply["forwards"])
            .iter()
            .filter_map(forwarded)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_BALANCE: &str = "Failed after 1 attempts. We got temporary_channel_failure for the \
        invoice's route hint (138x1x0/0), assuming it can't carry 500000000msat. Then routing \
        failed: We could not find a usable set of paths.";

    fn note(hash: &str, failed_at: u64, message: &str) -> Note {
        Note {
            payment_hash: hash.into(),
            destination: "dave".into(),
            amount_msat: 500,
            failed_at,
            message: message.into(),
            ends: Some(("carol".into(), "dave".into())),
        }
    }

    fn part(hash: &str, status: &str) -> Value {
        json!({
            "payment_hash": hash, "status": status, "destination": "dave", "created_at": 10,
            "amount_msat": 500, "amount_sent_msat": 501,
        })
    }

    #[test]
    fn a_refused_offer_says_why() {
        let end = "for this offer: Amount must be at least 10000msat";
        for request in ["", "lnr1qqgdnjc8: "] {
            let words = refusal(&format!("{request}Amount must be at least 10000msat"));
            assert!(words.ends_with(end), "{words}");
        }
    }

    #[test]
    fn messages_of_xpay_are_understood() {
        use FailureReason::*;
        for (message, reason_, channel) in [
            (NO_BALANCE, Balance, Some(("138x1x0", 0))),
            (
                "Failed after 1 attempts. We got temporary_channel_failure for 138x1x0/1, \
                 containing a channel_update: updating our map. Then routing failed: We could not \
                 find a usable set of paths. All 1 channels to the destination are disabled.",
                Offline,
                Some(("138x1x0", 1)),
            ),
            (
                "Failed: We could not find a usable set of paths. The shortest path is \
                 144x1x0->132x1x0, but 132x1x0/1 layer xpay says max is 499999999msat",
                Balance,
                Some(("132x1x0", 1)),
            ),
            (
                "Failed: We could not find a usable set of paths. Total source capacity is only \
                 1000msat (in 1 channels).",
                Balance,
                None,
            ),
            (
                "Failed: We could not find a usable set of paths. We know from auto.localchans \
                 that source has maximum capacity 970183000msat (in 2 channels).",
                Balance,
                None,
            ),
            (
                "Failed: We could not find a usable set of paths. All 1 channels to the source \
                 are disabled.",
                Offline,
                None,
            ),
            (
                "Destination said it doesn't know invoice: incorrect_or_unknown_payment_details",
                Refused,
                None,
            ),
            ("Invoice expired", Other("Invoice expired".into()), None),
        ] {
            assert_eq!(reason(message), reason_, "{message}");
            assert_eq!(blamed_channel(message), channel, "{message}");
        }
    }

    #[test]
    fn failed_payments_are_told_from_others() {
        let parts = [
            part("retried", "failed"),
            part("retried", "complete"),
            part("underway", "failed"),
            part("underway", "pending"),
            part("failed", "failed"),
        ];
        let htlc = json!({
            "payment_hash": "failed", "direction": "out", "amount_msat": 501,
            "short_channel_id": "1x1x0", "id": 3,
        });
        let notes = [
            note("retried", 9, NO_BALANCE),
            note("failed", 11, NO_BALANCE),
            note("unsent", 12, "Failed: Total source capacity is only 1msat"),
        ];
        let mut payments = sent(&parts, &[htlc], &notes);
        payments.sort_by(|a, b| a.payment_hash.cmp(&b.payment_hash));
        let [failed, retried, unsent] = &payments[..] else {
            panic!("{payments:?}");
        };
        assert_eq!(retried.failure, None);
        assert_eq!((retried.amount_msat, retried.fee_msat), (500, 1));
        assert_eq!(failed.paths[0][0].channel, "1x1x0");
        let at = failed.failure.as_ref().unwrap().at.as_ref().unwrap();
        assert_eq!(
            (&*at.channel, at.from.as_deref()),
            ("138x1x0", Some("carol"))
        );
        assert!(unsent.paths.is_empty());
        let reason = &unsent.failure.as_ref().unwrap().reason;
        assert_eq!(*reason, Some(FailureReason::Balance));
    }

    #[test]
    fn only_what_has_a_payment_hash_is_noted() {
        let invoice = json!({ "payment_hash": "ab", "payee": "dave", "amount_msat": 5 });
        let note = Note::new(&invoice, "words").unwrap();
        assert_eq!((&*note.payment_hash, note.amount_msat), ("ab", 5));
        let offer = json!({ "type": "bolt12 offer", "offer_amount_msat": 5 });
        assert_eq!(Note::new(&offer, "words"), None);
        assert_eq!(Note::new(&json!({ "payment_hash": "" }), "words"), None);
    }

    #[test]
    fn an_old_note_does_not_explain_a_later_attempt() {
        let notes = [note("failed", 9, NO_BALANCE)];
        let payments = sent(&[part("failed", "failed")], &[], &notes);
        assert_eq!(payments[0].failure, Some(Failure::default()));
    }
}

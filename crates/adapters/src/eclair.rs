use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use boltyard_core::{
    Balance, Capabilities, Channel, ChannelState, ConnectInfo, ContainerSpec, Driver, Error,
    FailedHop, Failure, FailureReason, Forward, Hop, Invoice, LightningNode, Login, NodeAccess,
    NodeContext, NodeInfo, NodeSpec, Offer, Outcome, Payment, Result, SentPayment, Startup,
};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::{P2P_PORT, bitcoind, connect, http};

/// The release in `images/eclair`.
pub const VERSION: &str = "0.14.10";
/// The Bitcoin Core version that new networks with this release use. Eclair refuses older major
/// versions.
pub const BITCOIND: &str = "32.1";

const API_PORT: u16 = 8080;
const DATA_DIR: &str = "/data";
/// Made up by the start script.
const PASSWORD_PATH: &str = "/data/boltyard/password";
/// The hashes of the payments made here, the latest last. Eclair lists those that succeeded, but
/// tells about others only when it is asked for a hash.
const TRIED_PATH: &str = "/data/boltyard/tried";
/// Adds a hash to that file, and keeps the file short.
const NOTE_TRIED: &str = r#"
cd /data/boltyard && echo "$1" >>tried
if [ "$(wc -l <tried)" -gt 2000 ]; then tail -n 1000 tried >tried.new && mv tried.new tried; fi
"#;
/// How long to wait for the outcome of a payment.
const PAYMENT_TIMEOUT: Duration = Duration::from_secs(60);
/// How long Eclair itself waits. Longer, because it reports running out of time as a failure,
/// although the payment goes on.
const API_TIMEOUT_SECS: &str = "80";
/// How long Eclair gets to list a new channel by itself, and to do so after a new connection.
const LISTING_TIME: Duration = Duration::from_millis(500);
const RECONNECT_TIME: Duration = Duration::from_secs(5);
/// The year 2100. Eclair lists nothing without an end.
const FOREVER: &str = "4102444800";
/// How much of the past is read again each time. Eclair writes a payment down a moment after it
/// was made.
const OVERLAP_SECS: u64 = 30;

/// What builds the image of a release, or `None` for one that Boltyard does not know. Releases stay
/// here for the networks that use them.
pub fn dockerfile(version: &str) -> Option<&'static str> {
    match version {
        VERSION => Some(include_str!("../../../images/eclair/Dockerfile")),
        _ => None,
    }
}

/// Fails if Eclair could not start with this Bitcoin Core node, and says what to do about it.
pub fn check_bitcoind(bitcoind: &NodeSpec) -> Result<()> {
    let name = &bitcoind.name;
    let version = bitcoind
        .version
        .as_deref()
        .unwrap_or_else(|| crate::default_version(bitcoind.kind));
    // Nobody knows what other images contain. Eclair says so itself if they are too old.
    if bitcoind.image.is_none() && is_older(version, BITCOIND) {
        return Err(Error::invalid(format!(
            "Eclair needs Bitcoin Core {} or newer, and `{name}` runs {version}. Change its version \
             to {BITCOIND} first. Its blocks and wallets are kept",
            major(BITCOIND).unwrap_or_default(),
        )));
    }
    let options = bitcoind::Bitcoind::container(bitcoind)?.cmd;
    let options = options.iter().map(|option| {
        let (name, value) = option.split_once('=').unwrap_or((option, ""));
        (name.trim_start_matches('-'), value)
    });
    let missing = |option: &str| {
        Error::invalid(format!(
            "Eclair needs `{option}` in the startup command of `{name}`"
        ))
    };
    // The last one counts. Bitcoin Core takes values that are not numbers for no.
    let is_yes = |value: &str| value.is_empty() || value.parse().is_ok_and(|v: i64| v != 0);
    let index = options.clone().rev().find_map(|(name, value)| match name {
        "txindex" => Some(is_yes(value)),
        "notxindex" => Some(!is_yes(value)),
        _ => None,
    });
    if index != Some(true) {
        return Err(missing("-txindex"));
    }
    let blocks = format!(":{}", bitcoind::ZMQ_BLOCK_PORT);
    // There can be several, for other programs.
    if !options
        .into_iter()
        .any(|(name, value)| name == "zmqpubhashblock" && value.ends_with(&blocks))
    {
        return Err(missing(&format!("-zmqpubhashblock=tcp://0.0.0.0{blocks}")));
    }
    Ok(())
}

/// `None` for tags such as `latest`.
fn major(version: &str) -> Option<u32> {
    version.split(['.', '-']).next()?.parse().ok()
}

/// Whether the first number of a version is lower.
pub fn is_older(version: &str, than: &str) -> bool {
    major(version)
        .zip(major(than))
        .is_some_and(|(version, than)| version < than)
}

pub struct Eclair;

#[async_trait]
impl Driver for Eclair {
    fn capabilities(&self, _spec: &NodeSpec) -> Capabilities {
        Capabilities {
            create_offers: true,
            pay_offers: true,
            splicing: true,
            hold_invoices: false,
            // Its API has no encryption of its own.
            remote_port: None,
            lnc: false,
            lnc_built_in: false,
        }
    }

    fn startup(&self) -> Startup {
        let mut options: Vec<String> = [
            "chain=regtest",
            "node-alias={{name}}",
            "api.enabled=true",
            "api.binding-ip=0.0.0.0",
            // Coins that a payment locked before the node stopped are free again.
            "bitcoind.startup-locked-utxos-behavior=unlock",
            // As few as Eclair allows. The default is 8.
            "channel.min-depth-blocks=6",
            // The same as LND, instead of 100000.
            "channel.min-public-funding-satoshis=20000",
            // How long the other side waits for its money after it closed by force. The default is 720.
            "channel.to-remote-delay-blocks=144",
            // Without these, a payment can use less than half of a channel.
            "channel.max-htlc-value-in-flight-percent=100",
            "channel.max-htlc-value-in-flight-msat=2100000000000000000",
            "relay.peer-reputation.enabled=false",
            "relay.reserved-for-accountable=0",
            // Otherwise it announces how much a channel can carry, and corrects that once an hour.
            "channel.channel-update.balance-thresholds.0.available-sat=-1",
            "channel.channel-update.balance-thresholds.0.max-htlc-sat=0",
            // Regtest has no fee history, so every implementation makes up its own rates.
            "on-chain-fees.feerate-tolerance.ratio-low=0.00001",
            "on-chain-fees.feerate-tolerance.ratio-high=10000",
            "on-chain-fees.max-closing-feerate=100",
            // The defaults spread work over a minute or more, which is meant for large nodes.
            "channel.max-block-processing-delay=1ms",
            "channel.max-restart-watch-delay=1ms",
            "channel.max-tx-publish-retry-delay=1s",
            "router.broadcast-interval=1s",
            "router.watch-spent-window=1s",
            "initial-random-reconnect-delay=1s",
            "max-reconnect-interval=5s",
            "onion-messages.reply-timeout=5s",
        ]
        .map(|option| format!("-Declair.{option}"))
        .into();
        let backend = "{{backendName}}";
        options.extend(
            [
                format!("api.port={API_PORT}"),
                format!("bitcoind.host={backend}"),
                format!("bitcoind.rpcport={}", bitcoind::RPC_PORT),
                "bitcoind.rpcuser={{rpcUser}}".into(),
                "bitcoind.rpcpassword={{rpcPass}}".into(),
                format!(
                    "bitcoind.zmqblock=tcp://{backend}:{}",
                    bitcoind::ZMQ_BLOCK_PORT
                ),
                format!("bitcoind.zmqtx=tcp://{backend}:{}", bitcoind::ZMQ_TX_PORT),
                format!("datadir={DATA_DIR}"),
            ]
            .map(|option| format!("-Declair.{option}")),
        );
        let required = [
            ("chain", "regtest"),
            ("api.enabled", "true"),
            ("api.binding-ip", ""),
            ("api.port", "8080"),
            ("bitcoind.host", ""),
            ("bitcoind.rpcuser", bitcoind::RPC_USER),
            ("bitcoind.rpcpassword", bitcoind::RPC_PASSWORD),
            ("bitcoind.zmqblock", ":28334"),
            ("bitcoind.zmqtx", ":28335"),
            ("datadir", DATA_DIR),
        ];
        Startup {
            program: "eclair-node.sh",
            options,
            required: required
                .map(|(o, end)| (format!("-Declair.{o}"), end))
                .into(),
        }
    }

    fn container(&self, ctx: &NodeContext<'_>) -> Result<ContainerSpec> {
        let spec = ctx.spec;
        let mut cmd = crate::options(spec, ctx.bitcoind_host)?;
        cmd.extend(spec.args.iter().cloned());
        let mut env = spec.env.clone();
        // Java would take a quarter of the memory of the computer before it cleans up.
        env.entry("JAVA_OPTS".into())
            .or_insert_with(|| "-Xmx256m -XX:+UseSerialGC".into());
        // For the start script.
        env.insert(
            "RPC_HOST".into(),
            format!("{}:{}", ctx.bitcoind_host, bitcoind::RPC_PORT),
        );
        env.insert(
            "RPC_LOGIN".into(),
            format!("{}:{}", bitcoind::RPC_USER, bitcoind::RPC_PASSWORD),
        );
        let script = include_str!("eclair.sh");
        Ok(ContainerSpec {
            image: crate::image(spec),
            entrypoint: Some(["bash", "-c", script, "eclair"].map(String::from).into()),
            cmd,
            env,
            ports: vec![P2P_PORT, API_PORT],
            data_dir: DATA_DIR.into(),
        })
    }

    async fn connect(&self, name: &str, access: &dyn NodeAccess) -> Result<Arc<dyn LightningNode>> {
        let starting = |e| Error::unreachable(name, e);
        let mut node = EclairNode {
            name: name.into(),
            pubkey: String::new(),
            url: format!("http://127.0.0.1:{}", access.host_port(API_PORT)?),
            password: password(name, access).await.map_err(starting)?,
            http: http::plain_client(name)?,
            access: access.share(),
            past: Mutex::default(),
            listing: Mutex::default(),
        };
        node.pubkey = node.info().await.map_err(starting)?.pubkey;
        Ok(Arc::new(node))
    }

    async fn connect_info(&self, access: &dyn NodeAccess) -> Result<ConnectInfo> {
        const HOST: &str = "127.0.0.1";
        let password = password("eclair", access).await?;
        let api = connect::address(access, "API", "http://", HOST, API_PORT)?;
        let events = connect::address(access, "WebSocket", "ws://", HOST, API_PORT)?;
        let events = boltyard_core::Credential::new(events.label, format!("{}/ws", events.value));
        Ok(ConnectInfo {
            logins: vec![Login {
                name: "Full".into(),
                about: "Can do everything. The user name is empty.".into(),
                secrets: vec![connect::text("Password", Some("api.password"), &password)],
                links: Vec::new(),
                env: connect::env(&[
                    ("ECLAIR_NETWORK", "regtest"),
                    ("ECLAIR_API_URL", &api.value),
                    ("ECLAIR_API_PASSWORD", &password),
                ]),
                curl: Some(format!(
                    "curl --user :{password} --request POST {}/getinfo",
                    api.value
                )),
            }],
            addresses: vec![api, events],
            ..ConnectInfo::default()
        })
    }
}

/// The password of the API. Commands to copy contain it, and the data of a node can come from a
/// file that somebody else made, so it is only used if a shell cannot misread it.
async fn password(name: &str, access: &dyn NodeAccess) -> Result<String> {
    let password = access.read_file(PASSWORD_PATH).await?;
    String::from_utf8(password)
        .ok()
        .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()))
        .ok_or_else(|| Error::node(name, "it has no password for its API yet"))
}

struct EclairNode {
    name: String,
    pubkey: String,
    url: String,
    password: String,
    http: reqwest::Client,
    access: Arc<dyn NodeAccess>,
    past: Mutex<Past>,
    listing: Mutex<Listing>,
}

/// Which open channels Eclair can use for payments, by their long ID.
#[derive(Default)]
struct Listing {
    known: HashSet<String>,
    /// When to do something about the others.
    missing: HashMap<String, Instant>,
}

/// What Eclair said about payments so far. It has no way to ask for the latest ones only.
#[derive(Default)]
struct Past {
    /// When the latest of them ended, in seconds since 1970 by the clock of the node. That of this
    /// computer can be ahead, such as after it was asleep.
    until: u64,
    /// Entries of the last answer, because the next one repeats some of them.
    seen: HashSet<String>,
    sent: Vec<SentPayment>,
    forwards: Vec<Forward>,
    /// Channels by their long ID, which is all that Eclair reports for payments.
    short_ids: HashMap<String, String>,
    /// How the latest payments went in detail, by their hash and how often it was tried.
    details: HashMap<(String, usize), SentPayment>,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// What a channel is worth. After a splice there can be several of these, the latest first.
fn commitment(channel: &Value) -> &Value {
    &channel["data"]["commitments"]["active"][0]
}

/// `None` for channels that are gone. Eclair lists them until it restarts.
fn channel(raw: &Value) -> Option<Channel> {
    let commitment = commitment(raw);
    let balance = &commitment["localCommit"]["spec"];
    let params = &raw["data"]["commitments"]["channelParams"];
    let state = raw["state"].as_str()?;
    if state == "CLOSED" || !commitment.is_object() {
        return None;
    }
    let kind = text(&raw["data"]["type"]);
    // Others cannot use it before that.
    let announced = !is_public(raw) || raw["data"]["lastAnnouncement_opt"].is_object();
    Some(Channel {
        id: text(&raw["channelId"]),
        funding_outpoint: commitment["fundingInput"].as_str().map(Into::into),
        short_id: short_id(raw),
        peer_pubkey: text(&raw["nodeId"]),
        capacity_sat: number(&commitment["fundingAmount"]),
        // Money that just arrived can be spent once both sides have signed for it. The other side sees
        // the balances the other way around.
        local_msat: number(&balance["toLocal"])
            .min(number(&commitment["remoteCommit"]["spec"]["toRemote"])),
        remote_msat: number(&balance["toRemote"]),
        state: match (kind.as_str(), state) {
            ("DATA_NORMAL", "NORMAL") if announced => ChannelState::Active,
            ("DATA_NORMAL", "NORMAL") => ChannelState::Pending,
            ("DATA_NORMAL", _) => ChannelState::Inactive,
            (kind, _) if kind.starts_with("DATA_WAIT_FOR_REMOTE_PUBLISH") => ChannelState::Closing,
            (kind, _) if kind.starts_with("DATA_WAIT") => ChannelState::Pending,
            _ => ChannelState::Closing,
        },
        opened_by_us: params["localParams"]["isChannelOpener"] == true,
    })
}

fn is_public(raw: &Value) -> bool {
    raw["data"]["commitments"]["channelParams"]["channelFlags"]["announceChannel"] == true
}

fn short_id(raw: &Value) -> Option<String> {
    let id = &commitment(raw)["localFunding"]["shortChannelId"];
    id.as_str().map(Into::into)
}

/// What goes through each channel of a route. Eclair only remembers the total fee, so the fees in the
/// middle are worked out from what the nodes announce.
fn amounts(route: &[Value], amount_msat: u64, updates: &[Value]) -> Vec<u64> {
    let mut amounts = vec![amount_msat; route.len()];
    for at in (1..route.len()).rev() {
        let hop = &route[at];
        // The first node of a channel is the one with the lower key.
        let is_first = hop["nodeId"].as_str() < hop["nextNodeId"].as_str();
        let update = updates.iter().find(|u| {
            u["shortChannelId"] == hop["shortChannelId"] && u["channelFlags"]["isNode1"] == is_first
        });
        let fee = update.map_or(0, |u| {
            let share =
                u128::from(amounts[at]) * u128::from(number(&u["feeProportionalMillionths"]));
            number(&u["feeBaseMsat"]) + (share / 1_000_000) as u64
        });
        amounts[at - 1] = amounts[at] + fee;
    }
    amounts
}

/// The channels of a route, up to where the receiver hides the rest.
fn path(route: &[Value], amounts: &[u64]) -> Vec<Hop> {
    route
        .iter()
        .zip(amounts)
        .take_while(|(hop, _)| hop["shortChannelId"].is_string())
        .map(|(hop, amount_msat)| Hop {
            channel: text(&hop["shortChannelId"]),
            htlc: None,
            amount_msat: *amount_msat,
            to: Some(text(&hop["nextNodeId"])),
        })
        .collect()
}

/// A payment that succeeded, from its parts.
fn succeeded(parts: &[&Value], updates: &[Value]) -> Option<SentPayment> {
    let first = parts.first()?;
    let fee = |part: &Value| number(&part["status"]["feesPaid"]);
    let paths = parts.iter().map(|part| {
        let route = array(&part["status"]["route"]);
        let amount_msat = number(&part["amount"]);
        let mut amounts = amounts(route, amount_msat, updates);
        if let Some(first) = amounts.first_mut() {
            *first = amount_msat + fee(part);
        }
        path(route, &amounts)
    });
    Some(SentPayment {
        payment_hash: text(&first["paymentHash"]),
        destination: text(&first["recipientNodeId"]),
        created_at: number(&first["createdAt"]["unix"]),
        amount_msat: number(&first["recipientAmount"]),
        fee_msat: parts.iter().map(|part| fee(part)).sum(),
        paths: paths.filter(|p| !p.is_empty()).collect(),
        failure: None,
    })
}

/// A payment that failed, from the attempts to make it.
fn failed(attempts: &[&Value], updates: &[Value]) -> Option<SentPayment> {
    let last = attempts.last()?;
    let failures = attempts.iter().rev().filter_map(|attempt| {
        let failure = array(&attempt["status"]["failures"]).last()?;
        Some((*attempt, failure))
    });
    // After a node on the way has refused, Eclair often finds no other route, which says less.
    let (attempt, failure) = failures
        .clone()
        .find(|(_, failure)| !array(&failure["failedRoute"]).is_empty())
        .or_else(|| failures.clone().next())?;
    let route = array(&failure["failedRoute"]);
    // It got as far as the node that failed it, which can be the receiver.
    let from = failure["failedNode"].as_str();
    let reached = from.map_or(0, |node| {
        let at = route.iter().position(|hop| hop["nodeId"] == node);
        at.unwrap_or(route.len())
    });
    let mut hops = path(route, &amounts(route, number(&attempt["amount"]), updates));
    hops.truncate(reached);
    let at = route.get(reached).filter(|_| from.is_some());
    Some(SentPayment {
        payment_hash: text(&last["paymentHash"]),
        destination: text(&last["recipientNodeId"]),
        created_at: number(&last["createdAt"]["unix"]),
        amount_msat: number(&last["recipientAmount"]),
        fee_msat: 0,
        paths: Some(hops).into_iter().filter(|p| !p.is_empty()).collect(),
        failure: Some(Failure {
            reason: Some(reason(&text(&failure["failureMessage"]))),
            at: at.map(|hop| FailedHop {
                channel: text(&hop["shortChannelId"]),
                from: Some(text(&hop["nodeId"])),
                to: text(&hop["nextNodeId"]),
            }),
        }),
    })
}

/// Eclair explains itself in sentences.
fn reason(message: &str) -> FailureReason {
    let has = |words: &str| message.contains(words);
    if has("route not found") {
        FailureReason::NoRoute
    } else if has("balance is too low")
        || has("balance too low")
        || has("insufficient funds")
        || has("currently unavailable")
    {
        FailureReason::Balance
    } else if has("currently disabled") || has("does not know the next peer") {
        FailureReason::Offline
    } else if has("incorrect payment details") {
        FailureReason::Refused
    } else {
        FailureReason::Other(message.into())
    }
}

/// The latest time in an entry, in seconds since 1970.
fn latest_time(entry: &Value) -> u64 {
    match entry {
        Value::Object(fields) => {
            let inner = fields.values().map(latest_time).max();
            number(&entry["unix"]).max(inner.unwrap_or(0))
        }
        Value::Array(entries) => entries.iter().map(latest_time).max().unwrap_or(0),
        _ => 0,
    }
}

/// The payments that a node passed on in one go. Eclair does not number them.
fn forwarded(raw: &Value, short_ids: &HashMap<String, String>) -> Vec<Forward> {
    let hop = |part: &Value| {
        let id = text(&part["channelId"]);
        Hop {
            channel: short_ids.get(&id).cloned().unwrap_or(id),
            htlc: None,
            amount_msat: number(&part["amount"]),
            to: None,
        }
    };
    let parts = array(&raw["incoming"]).iter().zip(array(&raw["outgoing"]));
    parts
        .map(|(incoming, outgoing)| Forward {
            incoming: hop(incoming),
            outgoing: hop(outgoing),
            outcome: Outcome::Settled,
        })
        .collect()
}

/// What an offer asks for. Eclair writes it in satoshis with decimals, such as `5.000`. Those in
/// other currencies count as open, because only the payer knows the rate.
fn offered_msat(offer: &Value) -> Option<u64> {
    if offer["currency"] != "satoshi" {
        return None;
    }
    let (sat, rest) = offer["amount"].as_str()?.split_once('.')?;
    let msat: u64 = format!("{rest:0<3}").get(..3)?.parse().ok()?;
    sat.parse::<u64>()
        .ok()?
        .checked_mul(1000)?
        .checked_add(msat)
}

/// The payment hashes in a file with one in each line. It can come from an import, and Eclair would
/// refuse anything else.
fn hashes(file: &[u8]) -> Vec<String> {
    let lines = String::from_utf8_lossy(file);
    let hashes = lines.lines().filter(|line| is_hash(line));
    hashes.map(Into::into).collect()
}

fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Why Eclair refused a request.
fn refusal(method: &str, body: &Value) -> String {
    let error = text(&body["error"]);
    if let Some((field, why)) = error
        .strip_prefix("The form field '")
        .and_then(|rest| rest.split_once("' was malformed:"))
    {
        return format!("this is not a valid {field}: {}", why.trim());
    }
    match error.as_str() {
        "" => format!("Eclair refused `{method}`"),
        // It keeps the reason to itself.
        "API call failed: check logs for more details" => {
            format!("Eclair could not do this (`{method}`). Its logs say why")
        }
        _ => error,
    }
}

impl EclairNode {
    async fn call(&self, method: &str, params: &[(&str, &str)]) -> Result<Value> {
        let response = self
            .http
            .post(format!("{}/{method}", self.url))
            .basic_auth("", Some(&self.password))
            .form(params)
            .send()
            .await
            .map_err(|e| Error::unreachable(&self.name, e))?;
        let ok = response.status().is_success();
        let body: Value = response
            .json()
            .await
            .map_err(|e| Error::unreachable(&self.name, e))?;
        match ok {
            true => Ok(body),
            false => Err(Error::node(&self.name, refusal(method, &body))),
        }
    }

    /// For requests that Eclair answers with a sentence, also when they fail.
    async fn told(&self, method: &str, params: &[(&str, &str)], good: &[&str]) -> Result<()> {
        let reply = self.call(method, params).await?;
        // Those about channels answer for each of them.
        let answer = match &reply {
            Value::Object(channels) => channels.values().next().map(text),
            reply => Some(text(reply)),
        };
        let answer = answer.unwrap_or_default();
        if good.iter().any(|start| answer.starts_with(start)) {
            return Ok(());
        }
        Err(Error::node(
            &self.name,
            match answer.as_str() {
                "channel funding error" => {
                    "it cannot pay for this channel. It needs enough confirmed coins, also for the \
                     fee"
                }
                answer => answer,
            },
        ))
    }

    /// Whether Eclair can use a channel for payments, and makes it if it cannot.
    ///
    /// Eclair 0.14.10 loses what it knows about a new channel if the other node announces it while
    /// Eclair does so as well, which LND always does. Payments then fail with "balance too low" until
    /// the nodes connect again.
    async fn is_listed(&self, channel: &Channel, raw: &[Value]) -> Result<bool> {
        let mut listing = self.listing.lock().await;
        if listing.known.contains(&channel.id) {
            return Ok(true);
        }
        let updates = self.call("allupdates", &[]).await?;
        // The node with the lower key is the first one of a channel.
        let is_first = self.pubkey < channel.peer_pubkey;
        if array(&updates).iter().any(|u| {
            u["shortChannelId"].as_str() == channel.short_id.as_deref()
                && u["channelFlags"]["isNode1"] == is_first
        }) {
            listing.missing.remove(&channel.id);
            listing.known.insert(channel.id.clone());
            return Ok(true);
        }
        let now = Instant::now();
        let due = *listing
            .missing
            .entry(channel.id.clone())
            .or_insert(now + LISTING_TIME);
        // A channel that is just being opened would not survive a new connection.
        let mut others = raw.iter().filter(|c| c["nodeId"] == *channel.peer_pubkey);
        if now >= due && others.all(|c| commitment(c).is_object() || c["state"] == "CLOSED") {
            listing
                .missing
                .insert(channel.id.clone(), now + RECONNECT_TIME);
            // Both nodes connect again by themselves.
            self.call("disconnect", &[("nodeId", &channel.peer_pubkey)])
                .await?;
        }
        Ok(false)
    }

    /// Pays, and waits for the outcome.
    async fn pay(&self, method: &str, params: &[(&str, &str)]) -> Result<Payment> {
        let waits = [("blocking", "true"), ("timeoutSeconds", API_TIMEOUT_SECS)];
        let params = [params, &waits].concat();
        let pay = self.call(method, &params);
        let paid = crate::outcome(&self.name, PAYMENT_TIMEOUT, pay).await?;
        let payment_hash = text(&paid["paymentHash"]);
        if paid["type"] == "payment-sent" {
            let parts = array(&paid["parts"]).iter();
            return Ok(Payment {
                payment_hash,
                amount_msat: number(&paid["recipientAmount"]),
                fee_msat: parts.map(|part| number(&part["fees"])).sum(),
                held: false,
            });
        }
        if method == "payoffer" {
            self.note_tried(&payment_hash).await;
        }
        let failures = array(&paid["failures"]).iter().rev();
        let told = failures
            .clone()
            .find_map(|f| f["e"]["failureMessage"].as_str());
        let told = told.or_else(|| failures.clone().find_map(|f| f["t"].as_str()));
        Err(Error::node(
            &self.name,
            format!("the payment failed: {}", told.unwrap_or("no reason given")),
        ))
    }

    /// Remembers a payment, in case it fails. A problem with that must not stop the payment.
    async fn note_tried(&self, hash: &str) {
        if is_hash(hash) {
            let note = ["sh", "-c", NOTE_TRIED, "sh", hash];
            let _ = self.access.exec(&note).await;
        }
    }

    /// Reads what happened since the last time.
    async fn catch_up(&self, past: &mut Past) -> Result<()> {
        let from = past.until.saturating_sub(OVERLAP_SECS).to_string();
        let audit = self
            .call("audit", &[("from", &from), ("to", FOREVER)])
            .await?;
        let new = |key: &str| {
            let entries = array(&audit[key]).iter();
            let entries = entries.filter(|e| !past.seen.contains(&e.to_string()));
            entries.collect::<Vec<_>>()
        };
        let (sent, relayed) = (new("sent"), new("relayed"));

        let mut short_ids = HashMap::new();
        let parts = |entries: &[&Value], key: &str| -> Vec<String> {
            let parts = entries.iter().flat_map(|e| array(&e[key]));
            parts.map(|part| text(&part["channelId"])).collect()
        };
        let used = [
            parts(&sent, "parts"),
            parts(&relayed, "incoming"),
            parts(&relayed, "outgoing"),
        ]
        .concat();
        if used.iter().any(|id| !past.short_ids.contains_key(id)) {
            let closed = [("count", "1000"), ("skip", "0")];
            let (open, closed) = tokio::try_join!(
                self.call("channels", &[]),
                self.call("closedchannels", &closed)
            )?;
            for raw in array(&closed).iter().chain(array(&open)) {
                if let Some(id) = short_id(raw) {
                    short_ids.insert(text(&raw["channelId"]), id);
                }
            }
        }

        // Nothing is awaited from here on, so giving up on this never leaves half of it behind.
        past.short_ids.extend(short_ids);
        for raw in &sent {
            let paths = array(&raw["parts"]).iter().map(|part| {
                let id = text(&part["channelId"]);
                vec![Hop {
                    channel: past.short_ids.get(&id).cloned().unwrap_or(id),
                    htlc: None,
                    amount_msat: number(&part["amountWithFees"]),
                    to: Some(text(&part["nextNodeId"])),
                }]
            });
            past.sent.push(SentPayment {
                payment_hash: text(&raw["paymentHash"]),
                destination: text(&raw["recipientNodeId"]),
                created_at: number(&raw["startedAt"]["unix"]),
                amount_msat: number(&raw["recipientAmount"]),
                fee_msat: number(&raw["fees"]),
                paths: paths.collect(),
                failure: None,
            });
        }
        let forwards = relayed
            .iter()
            .flat_map(|raw| forwarded(raw, &past.short_ids));
        let forwards: Vec<_> = forwards.collect();
        past.forwards.extend(forwards);
        let entries = ["sent", "relayed"]
            .into_iter()
            .flat_map(|key| array(&audit[key]));
        past.seen = entries.map(Value::to_string).collect();
        let entries = ["sent", "relayed"]
            .into_iter()
            .flat_map(|key| array(&audit[key]));
        past.until = entries.map(latest_time).fold(past.until, u64::max);
        Ok(())
    }

    /// The hashes of payments that may have failed, the latest last.
    async fn tried(&self) -> Vec<String> {
        // There is no file until the first payment.
        let file = self.access.read_file(TRIED_PATH).await.unwrap_or_default();
        hashes(&file)
    }

    /// How a payment went, from every attempt to make it. `None` if it is still on its way.
    async fn details(&self, hash: &str, updates: &[Value]) -> Result<Option<SentPayment>> {
        let info = self.call("getsentinfo", &[("paymentHash", hash)]).await?;
        let with = |status: &str| {
            let attempts = array(&info).iter();
            let attempts = attempts.filter(|a| a["status"]["type"] == status);
            attempts.collect::<Vec<_>>()
        };
        let (sent, failures) = (with("sent"), with("failed"));
        Ok(match (sent.is_empty(), with("pending").is_empty()) {
            (false, _) => succeeded(&sent, updates),
            (true, true) => {
                // Each time somebody tried to pay has an ID of its own.
                let parent = failures.last().map(|a| &a["parentId"]);
                let latest = failures.iter().filter(|a| Some(&a["parentId"]) == parent);
                failed(&latest.copied().collect::<Vec<_>>(), updates)
            }
            (true, false) => None,
        })
    }
}

#[async_trait]
impl LightningNode for EclairNode {
    async fn info(&self) -> Result<NodeInfo> {
        let info = self.call("getinfo", &[]).await?;
        let version = text(&info["version"]);
        Ok(NodeInfo {
            pubkey: text(&info["nodeId"]),
            alias: text(&info["alias"]),
            // Without the commit.
            version: version.split('-').next().unwrap_or_default().into(),
            onion: None,
            block_height: number(&info["blockHeight"]).try_into().unwrap_or(0),
            // Its wallet is in Bitcoin Core, which is always up to date.
            synced: true,
        })
    }

    async fn balance(&self) -> Result<Balance> {
        let (onchain, channels) =
            tokio::try_join!(self.call("onchainbalance", &[]), self.channels())?;
        let confirmed = number(&onchain["confirmed"]);
        let open = channels.iter().filter(|c| c.state != ChannelState::Closing);
        Ok(Balance {
            onchain_sat: confirmed + number(&onchain["unconfirmed"]),
            onchain_spendable_sat: confirmed,
            lightning_sat: open.map(|c| c.local_msat).sum::<u64>() / 1000,
        })
    }

    async fn new_address(&self) -> Result<String> {
        Ok(text(&self.call("getnewaddress", &[]).await?))
    }

    async fn connect_peer(&self, pubkey: &str, address: &str) -> Result<()> {
        let uri = format!("{pubkey}@{address}");
        let good = ["connected", "already connected"];
        self.told("connect", &[("uri", &uri)], &good).await
    }

    async fn open_channel(
        &self,
        pubkey: &str,
        address: &str,
        capacity_sat: u64,
        push_sat: u64,
    ) -> Result<()> {
        self.connect_peer(pubkey, address).await?;
        let (capacity, push) = (capacity_sat.to_string(), (push_sat * 1000).to_string());
        let params = [
            ("nodeId", pubkey),
            ("fundingSatoshis", &capacity),
            ("pushMsat", &push),
            ("announceChannel", "true"),
        ];
        self.told("open", &params, &["created channel"]).await
    }

    async fn channels(&self) -> Result<Vec<Channel>> {
        let raw = self.call("channels", &[]).await?;
        let raw = array(&raw);
        let mut channels = Vec::new();
        for (mut channel, raw_channel) in raw.iter().filter_map(|c| Some((channel(c)?, c))) {
            // Eclair does not list private channels there.
            let is_ready = channel.state == ChannelState::Active && is_public(raw_channel);
            if is_ready && !self.is_listed(&channel, raw).await? {
                channel.state = ChannelState::Pending;
            }
            channels.push(channel);
        }
        Ok(channels)
    }

    async fn knows_channel(&self, short_id: &str) -> Result<bool> {
        let updates = self.call("allupdates", &[]).await?;
        let updates = array(&updates).iter();
        Ok(updates.filter(|u| u["shortChannelId"] == short_id).count() == 2)
    }

    async fn close_channel(&self, channel: &Channel, force: bool) -> Result<()> {
        let id = ("channelId", channel.id.as_str());
        let (method, params) = match force {
            true => ("forceclose", vec![id]),
            // Without fees to go by on regtest, LND insists on 25 satoshis per byte, which is more than
            // Eclair accepts by itself. The two would never agree.
            false => (
                "close",
                vec![
                    id,
                    ("preferredFeerateSatByte", "25"),
                    ("minFeerateSatByte", "1"),
                    ("maxFeerateSatByte", "100"),
                ],
            ),
        };
        self.told(method, &params, &["closed channel"]).await
    }

    async fn create_invoice(&self, amount_msat: u64, memo: &str) -> Result<Invoice> {
        let amount = amount_msat.to_string();
        let params = [("description", memo), ("amountMsat", &amount)];
        let invoice = self.call("createinvoice", &params).await?;
        Ok(Invoice {
            bolt11: text(&invoice["serialized"]),
            payment_hash: text(&invoice["paymentHash"]),
        })
    }

    async fn pay_invoice(&self, bolt11: &str) -> Result<Payment> {
        let params = [("invoice", bolt11)];
        let hash = text(&self.call("parseinvoice", &params).await?["paymentHash"]);
        // At the same time, because a payment on hold can fail long after nobody waits for it.
        let (paid, ()) = tokio::join!(self.pay("payinvoice", &params), self.note_tried(&hash));
        paid
    }

    async fn create_offer(&self, amount_msat: Option<u64>, description: &str) -> Result<Offer> {
        // Eclair wants a description for every offer with an amount.
        let shown = match description {
            "" if amount_msat.is_some() => format!("Offer of {}", self.name),
            description => description.into(),
        };
        // It refuses to make the same offer again.
        let offers = self.call("listoffers", &[]).await?;
        let known = array(&offers).iter().find(|offer| {
            offer["disabled"] == false
                && offer["amountMsat"].as_u64() == amount_msat
                && text(&offer["description"]) == shown
        });
        let bolt12 = match known {
            Some(offer) => text(&offer["encoded"]),
            None => {
                let amount = amount_msat.map(|a| a.to_string());
                let mut params = Vec::new();
                params.extend((!shown.is_empty()).then_some(("description", shown.as_str())));
                params.extend(amount.as_deref().map(|a| ("amountMsat", a)));
                text(&self.call("createoffer", &params).await?["encoded"])
            }
        };
        Ok(Offer {
            bolt12,
            amount_msat,
            description: shown,
        })
    }

    async fn decode_offer(&self, bolt12: &str) -> Result<Offer> {
        let offer = self.call("parseoffer", &[("offer", bolt12)]).await?;
        Ok(Offer {
            bolt12: bolt12.into(),
            amount_msat: offered_msat(&offer),
            description: text(&offer["description"]),
        })
    }

    async fn pay_offer(&self, bolt12: &str, amount_msat: Option<u64>) -> Result<Payment> {
        // Eclair always wants to be told how much.
        let amount = match amount_msat {
            Some(amount) => amount,
            None => self
                .decode_offer(bolt12)
                .await?
                .amount_msat
                .ok_or_else(|| Error::invalid("this offer needs an amount"))?,
        };
        let params = [
            ("offer", bolt12),
            ("amountMsat", &*amount.to_string()),
            // Asks the receiver itself for an invoice. Nodes on the way may not pass that on.
            ("connectDirectly", "true"),
        ];
        self.pay("payoffer", &params).await
    }

    async fn sent_payments(&self, latest: usize) -> Result<Vec<SentPayment>> {
        let mut past = self.past.lock().await;
        self.catch_up(&mut past).await?;
        let hashes = self.tried().await;
        let mut times: HashMap<&str, usize> = HashMap::new();
        for hash in &hashes {
            *times.entry(hash).or_default() += 1;
        }
        // What was paid in the end has not failed.
        let paid: HashSet<_> = past.sent.iter().map(|p| p.payment_hash.as_str()).collect();
        let failed = hashes.iter().rev().filter(|h| !paid.contains(h.as_str()));
        let mut known = HashSet::new();
        let failed = failed.filter(|h| known.insert(h.as_str())).take(latest);
        let sent = past.sent.iter().rev().take(latest);
        let wanted: Vec<_> = sent
            .map(|p| p.payment_hash.as_str())
            .chain(failed.map(String::as_str))
            .map(|hash| (hash.to_owned(), times.get(hash).copied().unwrap_or(0)))
            .collect();
        let missing = wanted.iter().filter(|key| !past.details.contains_key(*key));
        let missing: Vec<_> = missing.cloned().collect();
        if !missing.is_empty() {
            let updates = self.call("allupdates", &[]).await?;
            for key in missing {
                // Asked again next time if it is still on its way.
                if let Some(details) = self.details(&key.0, array(&updates)).await? {
                    past.details.insert(key, details);
                }
            }
        }
        let known: HashSet<_> = wanted.iter().collect();
        past.details.retain(|key, _| known.contains(key));
        let detailed = wanted
            .iter()
            .filter_map(|key| past.details.get(key).cloned());
        let mut payments: Vec<_> = detailed.collect();
        payments.sort_by_key(|p| p.created_at);
        Ok(payments)
    }

    async fn forwards(&self) -> Result<Vec<Forward>> {
        let mut past = self.past.lock().await;
        self.catch_up(&mut past).await?;
        Ok(past.forwards.clone())
    }
}

#[cfg(test)]
mod tests {
    use boltyard_core::NodeKind;
    use serde_json::json;

    use super::*;

    #[test]
    fn bitcoin_core_must_be_new_enough_and_send_what_eclair_needs() {
        let with = |version: &str, command: Option<&str>| {
            let mut node = NodeSpec::new("bitcoind", NodeKind::Bitcoind);
            node.version = Some(version.into());
            node.command = command.map(Into::into);
            check_bitcoind(&node)
        };
        for version in ["32.0", "32.1", "33", "latest"] {
            with(version, None).unwrap();
        }
        for version in ["31.3", "9.0", "31.3-alpine"] {
            assert!(with(version, None).is_err(), "{version}");
        }
        let full = bitcoind::startup().text();
        with("32.1", Some(&full)).unwrap();
        for option in ["-txindex", "-zmqpubhashblock"] {
            let lines = full.lines().filter(|l| !l.contains(option));
            let less = lines.collect::<Vec<_>>().join("\n");
            let error = with("32.1", Some(&less)).unwrap_err().to_string();
            assert!(error.contains(option), "{error}");
        }

        let and = |more: &str| with("32.1", Some(&format!("{}\n  {more}\n", full.trim_end())));
        and("-zmqpubhashblock=tcp://0.0.0.0:5555").unwrap();
        and("-notxindex=0").unwrap();
        for more in ["-txindex=0", "-txindex=false", "-notxindex"] {
            assert!(and(more).is_err(), "{more}");
        }

        let mut own = NodeSpec::new("bitcoind", NodeKind::Bitcoind);
        assert!(check_bitcoind(&own).is_err(), "the default is older");
        own.image = Some("mine/bitcoin:latest".into());
        check_bitcoind(&own).unwrap();
    }

    #[test]
    fn amounts_of_offers_are_read_exactly() {
        let read = |amount: &str, currency| {
            offered_msat(&json!({ "amount": amount, "currency": currency }))
        };
        assert_eq!(read("0.001", "satoshi"), Some(1));
        assert_eq!(read("5.000", "satoshi"), Some(5000));
        assert_eq!(read("123456789.012", "satoshi"), Some(123_456_789_012));
        assert_eq!(read("5.00", "USD"), None);
        assert_eq!(offered_msat(&json!({ "description": "open" })), None);
    }

    #[test]
    fn a_channel_counts_once_others_can_use_it() {
        let raw = |kind: &str, state: &str, announced: Value| {
            json!({ "nodeId": "02aa", "channelId": "c1", "state": state, "data": {
                "type": kind, "lastAnnouncement_opt": announced, "commitments": {
                    "channelParams": { "localParams": { "isChannelOpener": true },
                        "channelFlags": { "announceChannel": true } },
                    "active": [{ "fundingInput": "f:0", "fundingAmount": 1_000_000,
                        "localFunding": { "shortChannelId": "1x2x0" },
                        "localCommit": { "spec": { "toLocal": 700, "toRemote": 300 } },
                        "remoteCommit": { "spec": { "toLocal": 400, "toRemote": 600 } } }] } } })
        };
        let state = |kind, state, announced| channel(&raw(kind, state, announced)).unwrap().state;
        let done = json!({});
        assert_eq!(
            state("DATA_NORMAL", "NORMAL", done.clone()),
            ChannelState::Active
        );
        assert_eq!(
            state("DATA_NORMAL", "NORMAL", Value::Null),
            ChannelState::Pending
        );
        assert_eq!(
            state("DATA_NORMAL", "OFFLINE", done),
            ChannelState::Inactive
        );
        let closing = state("DATA_CLOSING", "CLOSING", Value::Null);
        assert_eq!(closing, ChannelState::Closing);
        let open = channel(&raw("DATA_NORMAL", "NORMAL", Value::Null)).unwrap();
        assert_eq!((open.local_msat, open.remote_msat), (600, 300));
        assert!(channel(&json!({ "state": "CLOSED", "data": null })).is_none());
    }

    #[test]
    fn fees_on_the_way_are_worked_out_from_what_nodes_announce() {
        let hop = |from: &str, to: &str, channel: &str| json!({ "nodeId": from, "nextNodeId": to, "shortChannelId": channel });
        let route = [hop("a", "b", "1"), hop("b", "c", "2"), hop("c", "d", "3")];
        let update = |channel: &str, first: bool, base: u64, share: u64| {
            json!({ "shortChannelId": channel, "channelFlags": { "isNode1": first },
                "feeBaseMsat": base, "feeProportionalMillionths": share })
        };
        let updates = [
            update("2", false, 9, 9),
            update("2", true, 1000, 0),
            update("3", true, 0, 10_000),
        ];
        assert_eq!(
            amounts(&route, 100_000, &updates),
            [102_000, 101_000, 100_000]
        );
        assert_eq!(amounts(&[], 5, &updates), [0; 0]);
    }

    #[test]
    fn only_hashes_are_read_from_the_list_of_payments() {
        let (a, b) = ("a1".repeat(32), "0f".repeat(32));
        let file = format!("{a}\nnot-a-hash\n\n{b}\n{}", &a[..20]);
        assert_eq!(hashes(file.as_bytes()), [a, b]);
        assert!(hashes(&[0xff, b'\n']).is_empty());
    }

    #[test]
    fn the_latest_time_is_found_at_any_depth() {
        let entry =
            json!({ "startedAt": { "unix": 5 }, "parts": [{ "settledAt": { "unix": 9 } }] });
        assert_eq!(latest_time(&entry), 9);
        assert_eq!(latest_time(&json!("x")), 0);
    }
}

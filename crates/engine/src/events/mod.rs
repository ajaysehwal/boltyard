//! Keeps a timeline of what happens in networks: payments, channels, blocks, and nodes that start
//! or stop.
//!
//! It is only kept in memory, and holds nothing that could be used to spend or claim money.

mod timeline;

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use boltyard_core::{Error, Micros, NetworkSpec, NodeKind, NodeSpec, Result, now};
use futures_util::{
    StreamExt,
    future::{join, join_all},
    stream::FuturesUnordered,
};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::mpsc,
    time::{Instant, MissedTickBehavior, interval, sleep},
};
use tracing::debug;
use ts_rs::TS;

use crate::{Engine, answer};
use timeline::Timeline;

/// How often to look for nodes that started or stopped, and for new blocks.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);
/// How often to ask nodes for their channels, which is more work for them.
const CHANNEL_INTERVAL: Duration = Duration::from_secs(2);
/// The same while channels are opened or closed.
const MOVING_INTERVAL: Duration = Duration::from_millis(250);

/// Something that happened on one node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct NetworkEvent {
    #[ts(type = "number")]
    pub id: u64,
    /// In UTC, as in "2026-01-31T09:26:53.589793Z".
    pub time: String,
    /// The same in microseconds since 1970.
    #[ts(type = "number")]
    pub at_us: u64,
    /// No node said exactly when it happened, so this is when Boltyard noticed it.
    pub noticed: bool,
    pub kind: EventKind,
    pub topic: EventTopic,
    pub level: EventLevel,
    /// The node it happened on.
    pub node: String,
    pub title: String,
    pub detail: String,
    /// Names of nodes, here and below. A node that is not part of the network, or did not run yet,
    /// is shown by its public key.
    pub from: Option<String>,
    pub to: Option<String>,
    /// For channels, their capacity.
    #[ts(type = "number | null")]
    pub amount_msat: Option<u64>,
    #[ts(type = "number | null")]
    pub fee_msat: Option<u64>,
    /// The same for everything that belongs to one payment, on every node.
    pub payment_hash: Option<String>,
    pub channel: Option<String>,
    pub height: Option<u32>,
    /// How often it happened in a row: blocks, or tries to pass a payment on.
    pub count: u32,
    /// How long it took, from the start of the payment on this node.
    #[ts(type = "number | null")]
    pub took_us: Option<u64>,
    /// Why it failed.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EventKind {
    BlockMined,
    ChannelOpening,
    ChannelOpened,
    ChannelClosing,
    ChannelClosed,
    InvoiceCreated,
    InvoiceCanceled,
    InvoiceExpired,
    PaymentStarted,
    PaymentForwarded,
    /// Not passed on.
    ForwardFailed,
    /// Passed on, but it came back.
    ForwardReturned,
    /// Arrived, but not accepted for good.
    PaymentHeld,
    PaymentReceived,
    PaymentSettled,
    PaymentFailed,
    NodeStarted,
    NodeStopped,
    NodeCrashed,
    NodeRenamed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum EventTopic {
    Payments,
    Invoices,
    Channels,
    Blocks,
    Nodes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum EventLevel {
    Info,
    Success,
    Warning,
    Error,
}

/// What is new in a timeline.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct NetworkEvents {
    /// Which timeline this is. If it is another one than before, `events` has all of it.
    #[ts(type = "number")]
    pub epoch: u64,
    /// What to ask with the next time.
    #[ts(type = "number")]
    pub revision: u64,
    /// When the timeline starts, in microseconds since 1970.
    #[ts(type = "number")]
    pub since_us: u64,
    /// How many of the oldest events were dropped to make room.
    #[ts(type = "number")]
    pub dropped: u64,
    /// Events with smaller IDs are gone.
    #[ts(type = "number")]
    pub first_id: u64,
    /// Events that are new, or are known better than before, in order of time.
    pub events: Vec<NetworkEvent>,
}

/// The content of an exported file.
#[derive(Serialize)]
struct EventFile<'a> {
    boltyard: &'a str,
    network: &'a str,
    exported_at: String,
    events: &'a [NetworkEvent],
}

impl EventKind {
    const fn topic(self) -> EventTopic {
        match self {
            Self::BlockMined => EventTopic::Blocks,
            Self::ChannelOpening
            | Self::ChannelOpened
            | Self::ChannelClosing
            | Self::ChannelClosed => EventTopic::Channels,
            Self::InvoiceCreated | Self::InvoiceCanceled | Self::InvoiceExpired => {
                EventTopic::Invoices
            }
            Self::PaymentStarted
            | Self::PaymentForwarded
            | Self::ForwardFailed
            | Self::ForwardReturned
            | Self::PaymentHeld
            | Self::PaymentReceived
            | Self::PaymentSettled
            | Self::PaymentFailed => EventTopic::Payments,
            Self::NodeStarted | Self::NodeStopped | Self::NodeCrashed | Self::NodeRenamed => {
                EventTopic::Nodes
            }
        }
    }

    const fn level(self) -> EventLevel {
        match self {
            Self::PaymentFailed | Self::NodeCrashed => EventLevel::Error,
            Self::ForwardFailed
            | Self::ForwardReturned
            | Self::PaymentHeld
            | Self::InvoiceCanceled
            | Self::InvoiceExpired => EventLevel::Warning,
            Self::PaymentReceived | Self::PaymentSettled | Self::ChannelOpened => {
                EventLevel::Success
            }
            _ => EventLevel::Info,
        }
    }

    fn title(self, count: u32) -> String {
        let title = match self {
            Self::BlockMined if count > 1 => return format!("{count} blocks mined"),
            Self::BlockMined => "Block mined",
            Self::ChannelOpening => "Channel opening",
            Self::ChannelOpened => "Channel opened",
            Self::ChannelClosing => "Channel closing",
            Self::ChannelClosed => "Channel closed",
            Self::InvoiceCreated => "Invoice created",
            Self::InvoiceCanceled => "Invoice canceled",
            Self::InvoiceExpired => "Invoice expired",
            Self::PaymentStarted => "Payment started",
            Self::PaymentForwarded => "Payment forwarded",
            Self::ForwardFailed => "Forward failed",
            Self::ForwardReturned => "Forward returned",
            Self::PaymentHeld => "Payment held",
            Self::PaymentReceived => "Payment received",
            Self::PaymentSettled => "Payment settled",
            Self::PaymentFailed => "Payment failed",
            Self::NodeStarted => "Node started",
            Self::NodeStopped => "Node stopped",
            Self::NodeCrashed => "Node crashed",
            Self::NodeRenamed => "Node renamed",
        };
        title.into()
    }

    /// Everything the title and the node do not say. Can be empty.
    fn detail(
        self,
        from: Option<&str>,
        to: Option<&str>,
        reason: Option<&str>,
        height: Option<u32>,
        count: u32,
    ) -> String {
        let way = match (from, to) {
            (Some(from), Some(to)) => format!("from {from} to {to}"),
            (Some(from), None) => format!("from {from}"),
            (None, Some(to)) => format!("to {to}"),
            (None, None) => String::new(),
        };
        let tries = match count {
            0 | 1 => String::new(),
            _ => format!(" ({count} tries)"),
        };
        match self {
            Self::BlockMined => height.map_or_else(String::new, |h| format!("height {h}")),
            Self::ChannelOpening
            | Self::ChannelOpened
            | Self::ChannelClosing
            | Self::ChannelClosed => to.map_or_else(String::new, |to| format!("with {to}")),
            Self::NodeRenamed => from.map_or_else(String::new, |from| format!("was {from}")),
            _ => match reason {
                Some(reason) => format!("{reason}{tries}"),
                None => format!("{way}{tries}"),
            },
        }
    }
}

/// A moment in microseconds since 1970 as a date and time.
fn utc(at: Micros) -> String {
    let (seconds, micros) = (at / 1_000_000, at % 1_000_000);
    let (days, second) = (seconds / 86_400, seconds % 86_400);
    // Counts from March, so that the day that only some years have comes last.
    let days = days + 719_468;
    let (era, day_of_era) = (days / 146_097, days % 146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}Z")
}

/// Takes out of a node's own words what should not be shared, in case a new version starts to say
/// more than it did.
fn redact(words: &str) -> String {
    let is_secret = |word: &str| {
        let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let lower = word.to_ascii_lowercase();
        let is_hex = word.len() >= 64 && word.chars().all(|c| c.is_ascii_hexdigit());
        let is_key = word.len() == 66 && (word.starts_with("02") || word.starts_with("03"));
        let is_invoice = word.len() > 40
            && ["lnbc", "lntb", "lno1", "lnr1", "lni1"]
                .iter()
                .any(|p| lower.starts_with(p));
        is_hex && !is_key || is_invoice
    };
    let words = words.split(' ');
    let words: Vec<_> = words
        .map(|w| if is_secret(w) { "[removed]" } else { w })
        .collect();
    words.join(" ")
}

/// The timelines of all networks that are watched.
#[derive(Default)]
pub(crate) struct Timelines {
    /// Whether anybody fills them.
    watching: bool,
    networks: HashMap<String, Timeline>,
    epochs: u64,
}

impl Timelines {
    fn epoch(&mut self) -> u64 {
        self.epochs += 1;
        self.epochs
    }

    fn open(&mut self, network: &str) -> &mut Timeline {
        let epoch = match self.networks.contains_key(network) {
            true => 0,
            false => self.epoch(),
        };
        let timeline = self.networks.entry(network.into());
        timeline.or_insert_with(|| Timeline::new(epoch, now()))
    }

    /// A node is about to start.
    pub fn starting(&mut self, network: &str) {
        if self.watching {
            self.open(network).expect_starts();
        }
    }

    pub fn started(&mut self, network: &str, node: &str) {
        if let Some(timeline) = self.networks.get_mut(network) {
            timeline.started(node);
        }
    }

    /// Boltyard is about to stop a node.
    pub fn halting(&mut self, network: &str, node: &str) {
        if let Some(timeline) = self.networks.get_mut(network) {
            timeline.halting(node);
        }
    }

    pub fn halted(&mut self, network: &str, node: &str) {
        if let Some(timeline) = self.networks.get_mut(network) {
            timeline.halted(node);
        }
    }

    pub fn renamed(&mut self, network: &str, from: &str, to: &str) {
        if let Some(timeline) = self.networks.get_mut(network) {
            timeline.renamed(from, to);
        }
    }

    pub fn restored(&mut self, network: &str) {
        if let Some(timeline) = self.networks.get_mut(network) {
            timeline.restored();
        }
    }

    pub fn forget(&mut self, network: &str) {
        self.networks.remove(network);
    }
}

type NodeKey = (String, String);

impl Engine {
    /// What happened in a network after `seen`, which is the epoch and the revision of the last
    /// answer, or everything. Needs a client that runs [`Engine::watch_events`].
    pub fn network_events(&self, network: &str, seen: Option<(u64, u64)>) -> Result<NetworkEvents> {
        self.store.load(network)?;
        let timelines = self.timelines();
        let Some(timeline) = timelines.networks.get(network) else {
            return Ok(NetworkEvents::default());
        };
        let known = seen.filter(|(epoch, _)| *epoch == timeline.epoch);
        Ok(NetworkEvents {
            epoch: timeline.epoch,
            revision: timeline.revision,
            since_us: timeline.since,
            dropped: timeline.dropped,
            first_id: timeline.first_id(),
            events: timeline.after(known.map_or(0, |(_, revision)| revision)),
        })
    }

    /// Forgets what happened so far.
    pub fn clear_events(&self, network: &str) {
        let mut timelines = self.timelines();
        let epoch = timelines.epoch();
        if let Some(timeline) = timelines.networks.get_mut(network) {
            timeline.clear(epoch, now());
        }
    }

    /// Saves some events, or all of them, as JSON. Returns how many.
    pub fn export_events(&self, network: &str, ids: Option<&[u64]>, path: &Path) -> Result<usize> {
        let mut events = self.network_events(network, None)?.events;
        if let Some(ids) = ids {
            let ids: HashSet<_> = ids.iter().collect();
            events.retain(|e| ids.contains(&e.id));
        }
        let file = event_file(network, &events)?;
        std::fs::write(path, file).map_err(|source| Error::Io {
            context: format!("cannot write {}", path.display()),
            source,
        })?;
        Ok(events.len())
    }

    /// Keeps the timelines of all networks, or of only one, until the engine shuts down.
    pub async fn watch_events(&self, only: Option<&str>) {
        let mut shutting_down = self.shutting_down.subscribe();
        self.timelines().watching = true;
        let following = Mutex::default();
        let (start, starts) = mpsc::unbounded_channel();
        let work = join(
            self.look_for_changes(only, &following, start),
            self.follow_nodes(&following, starts),
        );
        tokio::select! {
            _ = shutting_down.wait_for(|down| *down) => {}
            _ = work => {}
        }
        self.timelines().watching = false;
    }

    /// Notices what starts and stops, whoever does it.
    async fn look_for_changes(
        &self,
        only: Option<&str>,
        following: &Mutex<HashSet<NodeKey>>,
        start: mpsc::UnboundedSender<NodeKey>,
    ) {
        let mut turns = interval(LOOK_INTERVAL);
        turns.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = turns.tick() => {}
                () = self.node_started.notified() => {}
            }
            let asked = now();
            let running = match self.runtime.running().await {
                Ok(running) => running,
                Err(e) => {
                    debug!("cannot see which nodes run: {e}");
                    continue;
                }
            };
            let networks = match only {
                Some(only) => vec![only.to_owned()],
                None => self.store.list().unwrap_or_default(),
            };
            let known = |n: &String| networks.contains(n);
            self.timelines().networks.retain(|n, _| known(n));
            for network in &networks {
                let Ok(spec) = self.store.load(network) else {
                    self.timelines().forget(network);
                    continue;
                };
                let running = running.get(network).map_or(&[][..], Vec::as_slice);
                let running: Vec<_> = running
                    .iter()
                    .filter(|n| spec.node(n).is_ok())
                    .cloned()
                    .collect();
                let gone = self.timelines().open(network).running(&running, asked);
                join_all(gone.iter().map(|n| self.node_ended(network, n))).await;
                for node in running {
                    let key = (network.clone(), node);
                    if lock(following).insert(key.clone()) {
                        // Fails only when this is about to end as well.
                        let _ = start.send(key);
                    }
                }
            }
        }
    }

    async fn node_ended(&self, network: &str, node: &str) {
        let exit_code = self.runtime.exit_code(network, node).await;
        let exit_code = exit_code.unwrap_or_else(|e| {
            debug!("cannot see how `{node}` ended: {e}");
            None
        });
        if let Some(timeline) = self.timelines().networks.get_mut(network) {
            timeline.stopped(node, exit_code);
        }
    }

    async fn follow_nodes(
        &self,
        following: &Mutex<HashSet<NodeKey>>,
        mut starts: mpsc::UnboundedReceiver<NodeKey>,
    ) {
        let mut followers = FuturesUnordered::new();
        loop {
            tokio::select! {
                key = starts.recv() => {
                    let Some(key) = key else { return };
                    followers.push(async move {
                        // Nodes come and go, and are looked for again right after.
                        if let Err(e) = self.follow_node(&key).await {
                            debug!("stopped following `{}` in `{}`: {e}", key.1, key.0);
                        }
                        key
                    });
                }
                Some(key) = followers.next() => {
                    lock(following).remove(&key);
                }
            }
        }
    }

    /// Follows a node until it does not answer any more.
    async fn follow_node(&self, (network, node): &NodeKey) -> Result<()> {
        let spec = self.store.load(network)?;
        let node = spec.node(node)?;
        match node.kind {
            NodeKind::Bitcoind => self.follow_chain(&spec, node).await,
            _ => self.follow_lightning(network, node).await,
        }
    }

    async fn follow_chain(&self, spec: &NetworkSpec, node: &NodeSpec) -> Result<()> {
        let chain = self.chain(spec).await?;
        loop {
            let height = answer(&node.name, chain.height()).await?;
            self.record(&spec.name, |timeline| {
                timeline.connected(&node.name, None);
                timeline.height(&node.name, height);
            });
            sleep(LOOK_INTERVAL).await;
        }
    }

    async fn follow_lightning(&self, network: &str, node: &NodeSpec) -> Result<()> {
        let name = &node.name;
        let connection = answer(name, self.connect(network, node)).await?;
        let key = &answer(name, connection.info()).await?.pubkey;
        let mut since = now();
        self.record(network, |t| since = t.connected(name, Some(key)));
        let report = |activity| self.record(network, |t| t.report(name, key, activity));
        let channels = async {
            loop {
                let channels = answer(name, connection.channels()).await?;
                self.record(network, |t| t.channels(key, &channels));
                let next = Instant::now() + CHANNEL_INTERVAL;
                while Instant::now() < next {
                    sleep(MOVING_INTERVAL).await;
                    let mut is_moving = false;
                    self.record(network, |t| is_moving = t.is_moving());
                    if is_moving {
                        break;
                    }
                }
            }
        };
        let ended = tokio::select! {
            ended = connection.follow(since, &report) => ended,
            ended = channels => ended,
        };
        self.record(network, |t| t.disconnected(name, key));
        ended
    }

    /// Writes to the timeline of a network, unless that is gone.
    fn record(&self, network: &str, write: impl FnOnce(&mut Timeline)) {
        if let Some(timeline) = self.timelines().networks.get_mut(network) {
            write(timeline);
        }
    }

    pub(crate) fn timelines(&self) -> MutexGuard<'_, Timelines> {
        lock(&self.timelines)
    }
}

/// What an exported file holds.
pub fn event_file(network: &str, events: &[NetworkEvent]) -> Result<String> {
    let file = EventFile {
        boltyard: env!("CARGO_PKG_VERSION"),
        network,
        exported_at: utc(now()),
        events,
    };
    let mut text =
        serde_json::to_string_pretty(&file).map_err(|e| Error::invalid(e.to_string()))?;
    text.push('\n');
    Ok(text)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_dates() {
        assert_eq!(utc(0), "1970-01-01T00:00:00.000000Z");
        assert_eq!(utc(951_782_400_000_001), "2000-02-29T00:00:00.000001Z");
        assert_eq!(utc(1_798_301_909_123_456), "2026-12-26T16:18:29.123456Z");
        assert_eq!(utc(4_107_542_399_000_000), "2100-02-28T23:59:59.000000Z");
        assert_eq!(utc(4_107_542_400_000_000), "2100-03-01T00:00:00.000000Z");
    }

    #[test]
    fn removes_secrets_from_what_nodes_say() {
        let secret = "ab".repeat(32);
        let key = format!("02{secret}");
        let invoice = format!("lnbcrt10n1{}", "q".repeat(60));
        let said = format!("alice reported: {secret}, {invoice} from {key} is unknown");
        let expected = format!("alice reported: [removed] [removed] from {key} is unknown");
        assert_eq!(redact(&said), expected);
    }
}

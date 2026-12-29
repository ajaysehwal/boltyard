//! What happened in one network, in order, told from what each of its nodes says.
//!
//! No node knows more than its own part. Nodes in the middle of a payment do not even know which one
//! it is, so this puts the parts together: both ends of a channel use the same number for a payment
//! on it.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use boltyard_core::{
    Activity, Channel, ChannelState, FailedHop, Failure, FailureReason, ForwardStep, Happening,
    Hop, InvoiceStep, Micros, PaymentStep,
};

use super::{EventKind, NetworkEvent, utc};
use crate::routes;

/// Enough for a long session, and small enough to stay fast.
pub(super) const LIMIT: usize = 5_000;
/// How many numbers of payments on channels are remembered.
const MAX_LINKS: usize = 4 * LIMIT;
/// Senders try again right after a failure, with another part or another way. All of that is one
/// entry, or a single payment could push everything else out.
const RETRY_WINDOW: Micros = 500_000;
/// How long channels take to follow a change. Usually less.
const MOVING_TIME: Micros = 5_000_000;

/// A payment on a channel, as the node with this key sees it.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Side {
    node: String,
    outgoing: bool,
}

impl Side {
    /// Whether both nodes mean the same payment, given that the channel and the number are the same.
    fn meets(&self, other: &Self) -> bool {
        (self.node == other.node) == (self.outgoing == other.outgoing)
    }
}

/// A channel and a number on it.
type Slot = (String, u64);

/// Somebody that can get a name later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Who {
    Name(String),
    Key(String),
    /// Whoever is at the other end of a channel.
    Across(String),
    /// Whoever sent the payment of this entry.
    Sender,
}

#[derive(Debug, Clone)]
struct Entry {
    revision: u64,
    at: Micros,
    /// Nobody says when it happened, so this is when it was noticed.
    noticed: bool,
    /// The node only said the second, or less.
    rough: bool,
    kind: EventKind,
    /// The name of the node that it happened on, and its public key, if it has one.
    node: String,
    key: String,
    from: Option<Who>,
    to: Option<Who>,
    amount_msat: Option<u64>,
    fee_msat: Option<u64>,
    payment_hash: Option<String>,
    channel: Option<String>,
    height: Option<u32>,
    count: u32,
    took: Option<Micros>,
    failure: Option<Failure>,
    exit_code: Option<i64>,
    /// What makes it unique, for what nodes can report twice.
    id: Option<String>,
}

impl Entry {
    fn new(at: Micros, kind: EventKind, node: &str) -> Self {
        Self {
            revision: 0,
            at,
            noticed: false,
            rough: false,
            kind,
            node: node.into(),
            key: String::new(),
            from: None,
            to: None,
            amount_msat: None,
            fee_msat: None,
            payment_hash: None,
            channel: None,
            height: None,
            count: 1,
            took: None,
            failure: None,
            exit_code: None,
            id: None,
        }
    }

    fn noticed(kind: EventKind, node: &str) -> Self {
        Self {
            noticed: true,
            ..Self::new(boltyard_core::now(), kind, node)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Opening,
    Open,
    Closing,
}

struct KnownChannel {
    phase: Phase,
    opener: String,
    peer: String,
    capacity_sat: u64,
    short_id: Option<String>,
}

/// The latest of several tries to pass a payment on.
struct Try {
    entry: u64,
    at: Micros,
    over: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    /// Its container runs, but the node has not answered yet.
    Starting,
    Running,
}

pub(super) struct Timeline {
    /// Changes when entries are gone, so that clients start over.
    pub epoch: u64,
    pub since: Micros,
    pub revision: u64,
    /// How many entries were dropped to make room.
    pub dropped: u64,
    entries: BTreeMap<u64, Entry>,
    next: u64,
    /// Entries by what makes them unique.
    ids: HashMap<String, u64>,
    /// Names by public key.
    names: HashMap<String, String>,
    /// Both ends of channels, by short ID.
    ends: HashMap<String, [String; 2]>,
    /// Senders by payment hash.
    senders: HashMap<String, String>,
    /// Those who created an invoice, by its payment hash.
    receivers: HashMap<String, String>,
    links: HashMap<Slot, Vec<(Side, String)>>,
    link_order: VecDeque<Slot>,
    /// Entries of payments that were passed on, by the numbers they had.
    passing: HashMap<Slot, Vec<(Side, u64)>>,
    tries: HashMap<(String, String, String, EventKind), Try>,
    /// Channels by funding output.
    channels: HashMap<String, KnownChannel>,
    /// When a block or a channel changed the last time.
    moved: Micros,
    /// The channels that each connected node has right now, by its public key.
    listed: HashMap<String, HashMap<String, ChannelState>>,
    /// Nodes whose channels were read before.
    read: HashSet<String>,
    height: Option<u32>,
    /// The first height that was seen. Channels from later blocks were opened since then.
    first_height: Option<u32>,
    /// The nodes that run, and when they were first seen.
    nodes: Option<HashMap<String, (Status, Micros)>>,
    /// When Boltyard stopped a node, by name.
    halted: HashMap<String, Micros>,
    /// Nodes that Boltyard is stopping right now, by name.
    halting: HashSet<String>,
    /// Until when each node was followed, by name.
    followed: HashMap<String, Micros>,
}

impl Timeline {
    pub fn new(epoch: u64, now: Micros) -> Self {
        Self {
            epoch,
            since: now,
            revision: 0,
            dropped: 0,
            entries: BTreeMap::new(),
            next: 0,
            ids: HashMap::new(),
            names: HashMap::new(),
            ends: HashMap::new(),
            senders: HashMap::new(),
            receivers: HashMap::new(),
            links: HashMap::new(),
            link_order: VecDeque::new(),
            passing: HashMap::new(),
            tries: HashMap::new(),
            channels: HashMap::new(),
            moved: 0,
            listed: HashMap::new(),
            read: HashSet::new(),
            height: None,
            first_height: None,
            nodes: None,
            halted: HashMap::new(),
            halting: HashSet::new(),
            followed: HashMap::new(),
        }
    }

    /// Forgets everything that happened, but not how the network is.
    pub fn clear(&mut self, epoch: u64, now: Micros) {
        self.epoch = epoch;
        self.since = now;
        self.dropped = 0;
        self.entries.clear();
        self.ids.clear();
        self.senders.clear();
        self.receivers.clear();
        self.passing.clear();
        self.tries.clear();
        // Nothing from before comes back when a node connects again.
        self.followed.values_mut().for_each(|at| *at = now);
    }

    /// For when a network goes back to an earlier state, which is not something its nodes did.
    pub fn restored(&mut self) {
        self.channels.clear();
        self.listed.clear();
        self.read.clear();
        self.height = None;
        self.first_height = None;
        self.links.clear();
        self.link_order.clear();
        self.passing.clear();
    }

    pub fn first_id(&self) -> u64 {
        self.entries
            .first_key_value()
            .map_or(self.next + 1, |(id, _)| *id)
    }

    /// What changed after a revision, in order.
    pub fn after(&self, revision: u64) -> Vec<NetworkEvent> {
        let changed = self.entries.iter().filter(|(_, e)| e.revision > revision);
        let mut events: Vec<_> = changed.map(|(id, e)| self.show(*id, e)).collect();
        events.sort_by_key(|e| (e.at_us, e.id));
        events
    }

    fn touch(&mut self, id: u64, change: impl FnOnce(&mut Entry)) {
        if let Some(entry) = self.entries.get_mut(&id) {
            self.revision += 1;
            entry.revision = self.revision;
            change(entry);
        }
    }

    /// Shows entries again whose words may have changed.
    fn refresh(&mut self, concerned: impl Fn(&Entry) -> bool) {
        let ids: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, e)| concerned(e))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.touch(id, |_| {});
        }
    }

    /// `None` if it is known already.
    fn add(&mut self, mut entry: Entry) -> Option<u64> {
        if entry.at < self.since {
            return None;
        }
        if let Some(id) = &entry.id
            && self.ids.contains_key(id)
        {
            return None;
        }
        self.next += 1;
        self.revision += 1;
        entry.revision = self.revision;
        if let Some(id) = &entry.id {
            self.ids.insert(id.clone(), self.next);
        }
        self.entries.insert(self.next, entry);
        let added = self.next;
        while self.entries.len() > LIMIT {
            // Close enough to the oldest, because nodes report things soon after they happen.
            if let Some((id, entry)) = self.entries.pop_first() {
                self.dropped += 1;
                self.drop_traces(id, &entry);
            }
        }
        Some(added)
    }

    fn drop_traces(&mut self, id: u64, entry: &Entry) {
        if let Some(id) = &entry.id {
            self.ids.remove(id);
        }
        if entry.count > 1 {
            // Every try has one.
            self.ids.retain(|_, entry| *entry != id);
        }
        if entry.kind == EventKind::PaymentStarted
            && let Some(hash) = &entry.payment_hash
        {
            self.senders.remove(hash);
        }
        if entry.kind == EventKind::InvoiceCreated
            && let Some(hash) = &entry.payment_hash
        {
            self.receivers.remove(hash);
        }
        if matches!(
            entry.kind,
            EventKind::PaymentForwarded | EventKind::ForwardFailed | EventKind::ForwardReturned
        ) {
            self.passing.retain(|_, sides| {
                sides.retain(|(_, entry)| *entry != id);
                !sides.is_empty()
            });
            self.tries.retain(|_, t| t.entry != id);
        }
    }

    /// Which nodes run at the moment of `asked`. Returns those that have stopped since the last
    /// time without being told to by Boltyard.
    pub fn running(&mut self, running: &[String], asked: Micros) -> Vec<String> {
        let Some(nodes) = &mut self.nodes else {
            // They were there before, so nothing has happened.
            let nodes = running
                .iter()
                .map(|n| (n.clone(), (Status::Running, asked)));
            self.nodes = Some(nodes.collect());
            return Vec::new();
        };
        for node in running {
            if self.halted.get(node).is_none_or(|at| *at < asked) {
                self.halted.remove(node);
                nodes
                    .entry(node.clone())
                    .or_insert((Status::Starting, asked));
            }
        }
        // An answer from before a node started says nothing about it.
        let gone = nodes
            .iter()
            .filter(|(n, (_, since))| *since <= asked && !running.contains(n));
        gone.map(|(n, _)| n.clone()).collect()
    }

    /// Whatever runs from now on has started just now.
    pub fn expect_starts(&mut self) {
        self.nodes.get_or_insert_default();
    }

    /// Boltyard is about to stop a node, so it does not matter how that ends.
    pub fn halting(&mut self, node: &str) {
        self.halting.insert(node.into());
    }

    /// Boltyard has stopped a node.
    pub fn halted(&mut self, node: &str) {
        self.halting.remove(node);
        self.halted.insert(node.into(), boltyard_core::now());
        self.stopped(node, None);
    }

    /// A node is not running any more. The exit code tells whether it wanted that.
    pub fn stopped(&mut self, node: &str, exit_code: Option<i64>) {
        let Some(nodes) = &mut self.nodes else {
            return;
        };
        if nodes.remove(node).is_none() {
            return;
        }
        // Those above 128 stand for a signal that asked for it: Ctrl+C or a normal stop.
        let wanted = self.halting.contains(node) || matches!(exit_code, None | Some(0 | 130 | 143));
        let kind = match wanted {
            true => EventKind::NodeStopped,
            false => EventKind::NodeCrashed,
        };
        self.add(Entry {
            exit_code: exit_code.filter(|_| !wanted),
            ..Entry::noticed(kind, node)
        });
    }

    pub fn renamed(&mut self, from: &str, to: &str) {
        for name in self.names.values_mut().filter(|n| *n == from) {
            *name = to.into();
        }
        if let Some(at) = self.followed.remove(from) {
            self.followed.insert(to.into(), at);
        }
        // One log about one node, whatever it was called before.
        self.refresh(|_| true);
        for entry in self.entries.values_mut().filter(|e| e.node == from) {
            entry.node = to.into();
        }
        self.add(Entry {
            from: Some(Who::Name(from.into())),
            to: Some(Who::Name(to.into())),
            ..Entry::noticed(EventKind::NodeRenamed, to)
        });
    }

    /// A node has started, unless that is known.
    pub fn started(&mut self, node: &str) {
        let Some(nodes) = &mut self.nodes else {
            return;
        };
        let started = (Status::Running, boltyard_core::now());
        match nodes.get_mut(node) {
            Some((Status::Running, _)) => return,
            Some(starting) => starting.0 = Status::Running,
            None => drop(nodes.insert(node.into(), started)),
        }
        self.add(Entry::noticed(EventKind::NodeStarted, node));
    }

    /// A node answers. Returns from when on it has to tell what happened.
    pub fn connected(&mut self, node: &str, key: Option<&str>) -> Micros {
        if let Some(key) = key
            && self.names.insert(key.into(), node.into()).as_deref() != Some(node)
        {
            self.refresh(|_| true);
        }
        self.started(node);
        self.followed.get(node).copied().unwrap_or(self.since)
    }

    /// A node does not answer any more.
    pub fn disconnected(&mut self, node: &str, key: &str) {
        let node = self.current(node, key);
        self.followed.insert(node, boltyard_core::now());
        self.listed.remove(key);
    }

    /// The name of a node, which can have changed since it was connected.
    fn current(&self, node: &str, key: &str) -> String {
        self.names.get(key).map_or(node, String::as_str).to_owned()
    }

    /// Whether channels are likely to change right now, because one just did, or a block was mined.
    pub fn is_moving(&self) -> bool {
        boltyard_core::now().saturating_sub(self.moved) < MOVING_TIME
    }

    pub fn height(&mut self, node: &str, height: u32) {
        self.first_height.get_or_insert(height);
        let before = self.height.replace(height);
        // A chain can also become shorter, but only by hand.
        if let Some(count) = before
            .and_then(|b| height.checked_sub(b))
            .filter(|c| *c > 0)
        {
            self.moved = boltyard_core::now();
            self.add(Entry {
                height: Some(height),
                count,
                ..Entry::noticed(EventKind::BlockMined, node)
            });
        }
    }

    /// Compares the channels of a node with those from before. Both ends report the same channel.
    pub fn channels(&mut self, key: &str, channels: &[Channel]) {
        let is_first = self.read.insert(key.into());
        let mut listed = HashMap::new();
        for channel in channels {
            let Some(outpoint) = &channel.funding_outpoint else {
                continue;
            };
            listed.insert(outpoint.clone(), channel.state);
            if let Some(id) = &channel.short_id
                && !self.ends.contains_key(id)
            {
                let ends = [key.to_owned(), channel.peer_pubkey.clone()];
                self.ends.insert(id.clone(), ends);
                self.refresh(|e| {
                    let across = Who::Across(id.clone());
                    [&e.from, &e.to].contains(&&Some(across))
                });
            }
            let known = self.channels.get_mut(outpoint);
            if let Some(known) = known {
                known.short_id = channel.short_id.clone().or(known.short_id.take());
                continue;
            }
            let (opener, peer) = match channel.opened_by_us {
                true => (key.to_owned(), channel.peer_pubkey.clone()),
                false => (channel.peer_pubkey.clone(), key.to_owned()),
            };
            // Nodes can open one before they are asked for the first time.
            let is_new = !is_first || self.is_recent(channel);
            let new = KnownChannel {
                phase: match channel.state {
                    // The rest is told below, once every node agrees.
                    _ if is_new => Phase::Opening,
                    ChannelState::Pending => Phase::Opening,
                    ChannelState::Active | ChannelState::Inactive => Phase::Open,
                    ChannelState::Closing => Phase::Closing,
                },
                opener,
                peer,
                capacity_sat: channel.capacity_sat,
                short_id: channel.short_id.clone(),
            };
            self.channels.insert(outpoint.clone(), new);
            if is_new {
                self.channel_event(outpoint, EventKind::ChannelOpening);
            }
        }
        self.listed.insert(key.into(), listed);
        self.compare_channels();
    }

    /// Whether a channel is from a block that was mined since the timeline has started.
    fn is_recent(&self, channel: &Channel) -> bool {
        let block = channel
            .short_id
            .as_ref()
            .and_then(|id| id.split('x').next());
        let block = block.and_then(|b| b.parse::<u32>().ok());
        block
            .zip(self.first_height)
            .is_some_and(|(block, first)| block > first)
    }

    fn compare_channels(&mut self) {
        let mut changes = Vec::new();
        for (outpoint, channel) in &mut self.channels {
            let ends = [&channel.opener, &channel.peer];
            let lists: Vec<_> = ends.iter().filter_map(|e| self.listed.get(*e)).collect();
            if lists.is_empty() {
                continue;
            }
            let states: Vec<_> = lists.iter().filter_map(|l| l.get(outpoint)).collect();
            let gone = states.is_empty();
            let closing = states.contains(&&ChannelState::Closing);
            let works =
                states.len() == lists.len() && states.iter().all(|s| **s == ChannelState::Active);
            if gone {
                changes.push((outpoint.clone(), EventKind::ChannelClosed));
            } else if closing && channel.phase != Phase::Closing {
                channel.phase = Phase::Closing;
                changes.push((outpoint.clone(), EventKind::ChannelClosing));
            } else if works && channel.phase == Phase::Opening {
                channel.phase = Phase::Open;
                changes.push((outpoint.clone(), EventKind::ChannelOpened));
            }
        }
        for (outpoint, kind) in changes {
            self.channel_event(&outpoint, kind);
            if kind == EventKind::ChannelClosed {
                self.channels.remove(&outpoint);
            }
        }
    }

    fn channel_event(&mut self, outpoint: &str, kind: EventKind) {
        let Some(channel) = self.channels.get(outpoint) else {
            return;
        };
        self.moved = boltyard_core::now();
        let name = self.names.get(&channel.opener).unwrap_or(&channel.opener);
        self.add(Entry {
            key: channel.opener.clone(),
            to: Some(Who::Key(channel.peer.clone())),
            amount_msat: Some(channel.capacity_sat * 1000),
            channel: channel.short_id.clone(),
            ..Entry::noticed(kind, name)
        });
    }

    /// Adds what a node reports.
    pub fn report(&mut self, node: &str, key: &str, activity: Activity) {
        let Activity { at, what } = activity;
        let node = &self.current(node, key);
        let entry = |kind| Entry {
            key: key.into(),
            ..Entry::new(at, kind, node)
        };
        match what {
            Happening::Invoice {
                payment_hash,
                amount_msat,
                step,
            } => {
                let kind = match step {
                    InvoiceStep::Created => EventKind::InvoiceCreated,
                    InvoiceStep::Held => EventKind::PaymentHeld,
                    InvoiceStep::Paid => EventKind::PaymentReceived,
                    InvoiceStep::Canceled => EventKind::InvoiceCanceled,
                    InvoiceStep::Expired => EventKind::InvoiceExpired,
                };
                let is_payment = matches!(step, InvoiceStep::Held | InvoiceStep::Paid);
                let added = self.add(Entry {
                    id: Some(format!("{key}/{payment_hash}/{kind:?}")),
                    from: is_payment.then_some(Who::Sender),
                    amount_msat: (amount_msat > 0).then_some(amount_msat),
                    payment_hash: Some(payment_hash.clone()),
                    rough: step != InvoiceStep::Created,
                    ..entry(kind)
                });
                if added.is_some() && step == InvoiceStep::Created {
                    self.receivers.insert(payment_hash.clone(), key.into());
                    self.refresh(|e| {
                        matches!(e.to, Some(Who::Key(_)))
                            && e.payment_hash.as_ref() == Some(&payment_hash)
                    });
                }
                self.put_in_order(&payment_hash);
            }
            Happening::Payment {
                attempt,
                payment_hash,
                destination,
                amount_msat,
                step,
            } => {
                let id = |kind: EventKind| format!("{key}/{attempt}/{kind:?}");
                let start = self.ids.get(&id(EventKind::PaymentStarted));
                let started = start.and_then(|s| Some(self.entries.get(s)?.at));
                let (kind, fee_msat, failure) = match step {
                    PaymentStep::Started => (EventKind::PaymentStarted, None, None),
                    PaymentStep::Settled { fee_msat } => {
                        (EventKind::PaymentSettled, Some(fee_msat), None)
                    }
                    PaymentStep::Failed(failure) => (EventKind::PaymentFailed, None, Some(failure)),
                };
                let is_start = kind == EventKind::PaymentStarted;
                let new = Entry {
                    id: Some(id(kind)),
                    to: (!destination.is_empty()).then_some(Who::Key(destination)),
                    amount_msat: Some(amount_msat),
                    fee_msat,
                    payment_hash: Some(payment_hash.clone()),
                    took: started.filter(|_| !is_start).map(|s| at.saturating_sub(s)),
                    failure,
                    ..entry(kind)
                };
                if self.add(new).is_some() && is_start {
                    self.senders.insert(payment_hash.clone(), key.into());
                    self.refresh(|e| {
                        e.from == Some(Who::Sender)
                            && e.payment_hash.as_ref() == Some(&payment_hash)
                    });
                }
                self.put_in_order(&payment_hash);
            }
            Happening::Forward {
                incoming,
                outgoing,
                payment_hash,
                step,
            } => self.forward(entry, incoming, outgoing, payment_hash, step),
            Happening::Htlc {
                channel,
                htlc,
                outgoing,
                payment_hash,
            } => {
                let node = key.into();
                self.link((channel, htlc), Side { node, outgoing }, payment_hash);
            }
        }
    }

    fn forward(
        &mut self,
        entry: impl Fn(EventKind) -> Entry,
        incoming: Hop,
        outgoing: Option<Hop>,
        payment_hash: Option<String>,
        step: ForwardStep,
    ) {
        let kind = match step {
            ForwardStep::PassedOn => EventKind::PaymentForwarded,
            ForwardStep::Settled => EventKind::PaymentForwarded,
            ForwardStep::Returned => EventKind::ForwardReturned,
            ForwardStep::Failed(_) => EventKind::ForwardFailed,
        };
        let mut new = entry(kind);
        let (at, key) = (new.at, new.key.clone());
        let number = incoming.htlc.unwrap_or_default();
        let id = |kind: EventKind| format!("{key}/{}/{number}/{kind:?}", incoming.channel);
        let passed = self.ids.get(&id(EventKind::PaymentForwarded)).copied();
        if step == ForwardStep::Settled {
            if let Some(passed) = passed {
                self.touch(passed, |e| e.took = Some(at.saturating_sub(e.at)));
            }
        } else if !self.ids.contains_key(&id(kind)) {
            // What came back is described by what was passed on.
            let before = passed.and_then(|id| self.entries.get(&id));
            let out = outgoing.as_ref().map(|o| o.channel.clone());
            let out = out.or_else(|| before?.channel.clone()).unwrap_or_default();
            new.id = Some(id(kind));
            new.from = Some(Who::Across(incoming.channel.clone()));
            new.to = Some(Who::Across(out.clone()));
            new.amount_msat = match &outgoing {
                Some(outgoing) => Some(outgoing.amount_msat).filter(|a| *a > 0),
                None => before.and_then(|e| e.amount_msat),
            };
            if step == ForwardStep::PassedOn {
                let out = outgoing.as_ref().map_or(0, |o| o.amount_msat);
                new.fee_msat = incoming.amount_msat.checked_sub(out);
            }
            new.took = before
                .filter(|_| step == ForwardStep::Returned)
                .map(|e| at.saturating_sub(e.at));
            new.payment_hash = before.and_then(|e| e.payment_hash.clone());
            if let ForwardStep::Failed(reason) = step {
                new.failure = Some(Failure {
                    reason: Some(reason),
                    at: Some(FailedHop {
                        channel: out.clone(),
                        from: Some(key.clone()),
                        to: String::new(),
                    }),
                });
            }
            new.channel = Some(out.clone());
            let route = (key.clone(), incoming.channel.clone(), out);
            self.add_try(new, route);
        }
        let Some(entry) = self.ids.get(&id(kind)).copied() else {
            return;
        };
        let out = outgoing.filter(|o| o.htlc.is_some());
        let sides = [(Some(incoming), false), (out, true)];
        for (hop, outgoing) in sides {
            let Some(slot) = hop.and_then(|h| Some((h.channel, h.htlc?))) else {
                continue;
            };
            let node = key.clone();
            let side = Side { node, outgoing };
            let passing = self.passing.entry(slot.clone()).or_default();
            if !passing.contains(&(side.clone(), entry)) {
                passing.push((side.clone(), entry));
            }
            let links = self.links.get(&slot).into_iter().flatten();
            let known = links.clone().find(|(s, _)| s.meets(&side));
            let hash = known.map(|(_, h)| h.clone()).or(payment_hash.clone());
            if let Some(hash) = hash {
                self.identify(entry, &hash);
                self.link(slot, side, hash);
            }
        }
    }

    /// Adds another try to the entry of the one before, or a new entry.
    fn add_try(&mut self, new: Entry, (key, from, to): (String, String, String)) {
        let (at, kind, id) = (new.at, new.kind, new.id.clone());
        if kind == EventKind::ForwardReturned {
            let passed = (key.clone(), from.clone(), to.clone());
            let passed = (passed.0, passed.1, passed.2, EventKind::PaymentForwarded);
            if let Some(passed) = self.tries.get_mut(&passed) {
                passed.at = at;
                passed.over = true;
            }
        }
        let route = (key, from, to, kind);
        let before = self.tries.get(&route).filter(|t| {
            let same = |a: &Entry| {
                a.failure == new.failure
                    && (a.payment_hash.is_none()
                        || new.payment_hash.is_none()
                        || a.payment_hash == new.payment_hash)
            };
            t.over
                && at.abs_diff(t.at) < RETRY_WINDOW
                && self.entries.get(&t.entry).is_some_and(same)
        });
        let entry = match before.map(|t| t.entry) {
            Some(entry) => {
                self.touch(entry, |e| e.count += 1);
                if let Some(id) = id {
                    self.ids.insert(id, entry);
                }
                Some(entry)
            }
            None => self.add(new),
        };
        if let Some(entry) = entry {
            // Only what has failed can be tried again.
            let over = kind != EventKind::PaymentForwarded;
            self.tries.insert(route, Try { entry, at, over });
        }
    }

    /// Learns which payment has a number on a channel, and with that, what others passed on.
    fn link(&mut self, slot: Slot, side: Side, hash: String) {
        let mut work = vec![(slot, side)];
        while let Some((slot, side)) = work.pop() {
            let links = self.links.entry(slot.clone()).or_default();
            if links.iter().any(|(s, _)| *s == side) {
                continue;
            }
            links.push((side.clone(), hash.clone()));
            self.link_order.push_back(slot.clone());
            let passing = self.passing.get(&slot).into_iter().flatten();
            let entries = passing.filter(|(s, _)| s.meets(&side)).map(|(_, e)| *e);
            for entry in entries.collect::<Vec<_>>() {
                if !self.identify(entry, &hash) {
                    continue;
                }
                // The same payment has another number on its next channel.
                let sides = self.passing.iter().flat_map(|(slot, sides)| {
                    let sides = sides.iter().filter(|(_, e)| *e == entry);
                    sides.map(|(side, _)| (slot.clone(), side.clone()))
                });
                work.extend(sides);
            }
        }
        while self.link_order.len() > MAX_LINKS {
            if let Some(slot) = self.link_order.pop_front() {
                self.links.remove(&slot);
            }
        }
    }

    /// Moves what a receiver told without an exact time to where it has to be between the other steps
    /// of the payment, whose times are known better.
    fn put_in_order(&mut self, hash: &str) {
        self.create_before_paying(hash);
        let of_kind = |kinds: &[EventKind]| {
            let same = self.entries.values().filter(move |e| {
                e.payment_hash.as_deref() == Some(hash) && !e.rough && kinds.contains(&e.kind)
            });
            same.map(|e| e.at).collect::<Vec<_>>()
        };
        let started = of_kind(&[EventKind::PaymentStarted]).into_iter().max();
        let passed_on = of_kind(&[EventKind::PaymentStarted, EventKind::PaymentForwarded]);
        let Some((started, arrived)) = started.zip(passed_on.into_iter().max()) else {
            return;
        };
        let settled = of_kind(&[EventKind::PaymentSettled]).into_iter().min();
        let returned = of_kind(&[EventKind::ForwardReturned, EventKind::PaymentFailed]);
        let returned = returned.into_iter().filter(|at| *at > started).min();
        let rough = self
            .entries
            .iter()
            .filter(|(_, e)| e.rough && e.payment_hash.as_deref() == Some(hash));
        let rough: Vec<_> = rough.map(|(id, e)| (*id, e.kind, e.at)).collect();
        let is_held = rough
            .iter()
            .any(|(_, kind, _)| *kind == EventKind::PaymentHeld);
        for (id, kind, at) in rough {
            // Leaves room for both when a payment that was held is canceled.
            let before = match kind {
                EventKind::PaymentHeld => settled.or(returned).map(|end| end - 2),
                EventKind::PaymentReceived => settled.map(|end| end - 1),
                EventKind::InvoiceCanceled if is_held => returned.map(|end| end - 1),
                _ => continue,
            };
            let better = at.max(arrived + 1).min(before.unwrap_or(Micros::MAX));
            if better != at {
                self.touch(id, |e| e.at = better);
            }
        }
    }

    /// Core Lightning does not say when an invoice was created, so a payment that follows at once can
    /// seem to be earlier.
    fn create_before_paying(&mut self, hash: &str) {
        let about = |kind| {
            let entries = self.entries.iter();
            entries.filter(move |(_, e)| e.kind == kind && e.payment_hash.as_deref() == Some(hash))
        };
        let started = about(EventKind::PaymentStarted).map(|(_, e)| e.at).min();
        let created = about(EventKind::InvoiceCreated).map(|(id, e)| (*id, e.at));
        let created: Vec<_> = created.collect();
        for (id, at) in created {
            if let Some(started) = started.filter(|started| *started <= at) {
                self.touch(id, |e| e.at = started - 1);
            }
        }
    }

    /// Says which payment an entry is about. False if that was known.
    fn identify(&mut self, entry: u64, hash: &str) -> bool {
        if self
            .entries
            .get(&entry)
            .is_none_or(|e| e.payment_hash.is_some())
        {
            return false;
        }
        self.touch(entry, |e| e.payment_hash = Some(hash.into()));
        self.put_in_order(hash);
        // The node that failed a payment can explain it better than its sender.
        self.refresh(|e| {
            e.kind == EventKind::PaymentFailed && e.payment_hash.as_deref() == Some(hash)
        });
        true
    }

    fn name(&self, key: &str) -> String {
        if key.is_empty() {
            return "the receiver".into();
        }
        self.names.get(key).map_or(key, String::as_str).to_owned()
    }

    /// Some receivers of offers hide behind a key that nobody knows. They still know what they got.
    fn unmasked<'a>(&'a self, entry: &Entry, key: &'a str) -> &'a str {
        if self.names.contains_key(key) {
            return key;
        }
        let hash = entry.payment_hash.as_ref();
        let receiver = hash.and_then(|h| self.receivers.get(h));
        receiver.map_or(key, String::as_str)
    }

    /// `None` if nobody has said it yet.
    fn who(&self, entry: &Entry, who: &Who) -> Option<String> {
        match who {
            Who::Name(name) => Some(name.clone()),
            Who::Key(key) => Some(self.name(self.unmasked(entry, key))),
            Who::Across(channel) => self.across(&entry.key, channel).map(|k| self.name(&k)),
            Who::Sender => {
                let sender = self.senders.get(entry.payment_hash.as_ref()?)?;
                Some(self.name(sender))
            }
        }
    }

    /// The key of the node at the other end of a channel.
    fn across(&self, key: &str, channel: &str) -> Option<String> {
        let ends = self.ends.get(channel)?;
        ends.iter().find(|e| *e != key).cloned()
    }

    fn reason(&self, entry: &Entry) -> Option<String> {
        if let Some(code) = entry.exit_code {
            return Some(match code {
                137 => "It was killed, or ran out of memory (exit code 137)".into(),
                code => format!("It ended with exit code {code}"),
            });
        }
        let mut failure = entry.failure.clone()?;
        if failure.reason.is_none() {
            // The sender does not know, but the node that failed it does.
            let failed = self.entries.values().rev().find(|e| {
                e.kind == EventKind::ForwardFailed
                    && e.payment_hash.is_some()
                    && e.payment_hash == entry.payment_hash
            });
            failure = failed.and_then(|e| e.failure.clone()).unwrap_or(failure);
        }
        if let Some(at) = &mut failure.at
            && at.to.is_empty()
        {
            let from = at.from.as_deref().unwrap_or(&entry.key);
            match self.across(from, &at.channel) {
                Some(to) => at.to = to,
                None if failure.reason == Some(FailureReason::Offline) => {
                    return Some("The next node was not connected".into());
                }
                None => {}
            }
        }
        // A node that passes payments on is not the sender, even if that one is unknown.
        let sender = match entry.kind {
            EventKind::PaymentFailed => entry.key.as_str(),
            _ => "",
        };
        let to = match &entry.to {
            Some(Who::Key(key)) => self.unmasked(entry, key),
            _ => "",
        };
        let failure = routes::explain(&|key| self.name(key), sender, to, failure);
        Some(super::redact(&failure.reason))
    }

    fn show(&self, id: u64, entry: &Entry) -> NetworkEvent {
        let who = |who: &Option<Who>| who.as_ref().and_then(|w| self.who(entry, w));
        let (from, to) = (who(&entry.from), who(&entry.to));
        let reason = self.reason(entry);
        NetworkEvent {
            id,
            time: utc(entry.at),
            at_us: entry.at,
            noticed: entry.noticed || entry.rough,
            kind: entry.kind,
            topic: entry.kind.topic(),
            level: entry.kind.level(),
            node: entry.node.clone(),
            title: entry.kind.title(entry.count),
            detail: entry.kind.detail(
                from.as_deref(),
                to.as_deref(),
                reason.as_deref(),
                entry.height,
                entry.count,
            ),
            from,
            to,
            amount_msat: entry.amount_msat,
            fee_msat: entry.fee_msat,
            payment_hash: entry.payment_hash.clone(),
            channel: entry.channel.clone(),
            height: entry.height,
            count: entry.count,
            took_us: entry.took,
            reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Micros = 1_000_000_000;

    fn channel(id: &str, peer: &str, state: ChannelState, opened_by_us: bool) -> Channel {
        Channel {
            id: id.into(),
            funding_outpoint: Some(format!("{id}:0")),
            short_id: (state != ChannelState::Pending).then(|| id.to_owned()),
            peer_pubkey: format!("pk-{peer}"),
            capacity_sat: 1_000,
            local_msat: 0,
            remote_msat: 0,
            state,
            opened_by_us,
        }
    }

    /// alice - bob - carol, all running and connected.
    fn network() -> Timeline {
        use ChannelState::Active;
        let mut timeline = Timeline::new(1, START);
        let names = ["alice", "bob", "carol"].map(str::to_owned);
        timeline.running(&names, START);
        for name in &names {
            timeline.connected(name, Some(&format!("pk-{name}")));
        }
        timeline.channels("pk-alice", &[channel("ab", "bob", Active, true)]);
        let bobs = [
            channel("ab", "alice", Active, false),
            channel("bc", "carol", Active, true),
        ];
        timeline.channels("pk-bob", &bobs);
        timeline.channels("pk-carol", &[channel("bc", "bob", Active, false)]);
        assert!(timeline.after(0).is_empty(), "nothing has happened yet");
        timeline
    }

    fn tell(timeline: &mut Timeline, node: &str, after: Micros, what: Happening) {
        let at = START + after;
        timeline.report(node, &format!("pk-{node}"), Activity { at, what });
    }

    fn hop(channel: &str, htlc: u64, amount_msat: u64) -> Hop {
        Hop {
            channel: channel.into(),
            htlc: Some(htlc),
            amount_msat,
            to: None,
        }
    }

    fn payment(step: PaymentStep) -> Happening {
        Happening::Payment {
            attempt: "1".into(),
            payment_hash: "hash".into(),
            destination: "pk-carol".into(),
            amount_msat: 1_000,
            step,
        }
    }

    fn forward(htlc: u64, step: ForwardStep) -> Happening {
        Happening::Forward {
            incoming: hop("ab", htlc, 1_010),
            outgoing: Some(hop("bc", htlc + 10, 1_000)),
            payment_hash: None,
            step,
        }
    }

    fn htlc(channel: &str, htlc: u64, outgoing: bool) -> Happening {
        Happening::Htlc {
            channel: channel.into(),
            htlc,
            outgoing,
            payment_hash: "hash".into(),
        }
    }

    fn invoice(step: InvoiceStep) -> Happening {
        Happening::Invoice {
            payment_hash: "hash".into(),
            amount_msat: 1_000,
            step,
        }
    }

    /// Node, title and detail of everything that happened.
    fn lines(timeline: &Timeline) -> Vec<String> {
        let events = timeline.after(0).into_iter();
        let line = |e: NetworkEvent| format!("{}: {}, {}", e.node, e.title, e.detail);
        events.map(line).collect()
    }

    #[test]
    fn an_invoice_is_never_created_after_its_payment_started() {
        let mut timeline = network();
        let invoice = |hash: &str| Happening::Invoice {
            payment_hash: hash.into(),
            amount_msat: 100,
            step: InvoiceStep::Created,
        };
        let payment = |hash: &str| Happening::Payment {
            attempt: hash.into(),
            payment_hash: hash.into(),
            destination: "pk-carol".into(),
            amount_msat: 100,
            step: PaymentStep::Started,
        };
        // Whichever of the two is heard of first.
        tell(&mut timeline, "alice", 10, payment("one"));
        tell(&mut timeline, "carol", 15, invoice("one"));
        tell(&mut timeline, "carol", 25, invoice("two"));
        tell(&mut timeline, "alice", 20, payment("two"));
        let kinds: Vec<_> = timeline.after(0).iter().map(|e| e.kind).collect();
        let pair = [EventKind::InvoiceCreated, EventKind::PaymentStarted];
        assert_eq!(kinds, [pair, pair].concat());
    }

    #[test]
    fn a_receiver_that_hides_behind_an_offer_is_named() {
        let mut timeline = network();
        let payment = Happening::Payment {
            attempt: "1".into(),
            payment_hash: "hash".into(),
            destination: "a key that nobody knows".into(),
            amount_msat: 100,
            step: PaymentStep::Started,
        };
        tell(&mut timeline, "alice", 2, payment);
        let to = |timeline: &Timeline, after| {
            let events = timeline.after(after);
            let started = events.into_iter().find(|e| e.node == "alice");
            started.and_then(|e| e.to)
        };
        assert_eq!(to(&timeline, 0).as_deref(), Some("a key that nobody knows"));
        let seen = timeline.revision;
        let invoice = Happening::Invoice {
            payment_hash: "hash".into(),
            amount_msat: 100,
            step: InvoiceStep::Created,
        };
        tell(&mut timeline, "carol", 1, invoice);
        // Shown again, because it was read before.
        assert_eq!(to(&timeline, seen).as_deref(), Some("carol"));
    }

    #[test]
    fn tells_a_payment_across_nodes_in_order() {
        let mut t = network();
        tell(&mut t, "carol", 1, invoice(InvoiceStep::Created));
        // Nodes report late, and in any order.
        tell(&mut t, "carol", 400, invoice(InvoiceStep::Paid));
        tell(&mut t, "bob", 300, forward(1, ForwardStep::PassedOn));
        tell(&mut t, "bob", 450, forward(1, ForwardStep::Settled));
        tell(&mut t, "alice", 200, payment(PaymentStep::Started));
        tell(&mut t, "alice", 250, htlc("ab", 1, true));
        let settled = PaymentStep::Settled { fee_msat: 10 };
        tell(&mut t, "alice", 500, payment(settled));
        assert_eq!(
            lines(&t),
            [
                "carol: Invoice created, ",
                "alice: Payment started, to carol",
                "bob: Payment forwarded, from alice to carol",
                "carol: Payment received, from alice",
                "alice: Payment settled, to carol",
            ]
        );
        let events = t.after(0);
        assert!(
            events
                .iter()
                .all(|e| e.payment_hash.as_deref() == Some("hash"))
        );
        assert_eq!(
            (events[2].fee_msat, events[2].took_us),
            (Some(10), Some(150))
        );
        assert_eq!(
            (events[4].fee_msat, events[4].took_us),
            (Some(10), Some(300))
        );
    }

    #[test]
    fn puts_rough_times_in_order() {
        let mut t = network();
        tell(&mut t, "alice", 100, payment(PaymentStep::Started));
        tell(&mut t, "bob", 200, forward(1, ForwardStep::PassedOn));
        tell(&mut t, "alice", 210, htlc("ab", 1, true));
        // Receivers only know the second, which can be too early or too late.
        tell(&mut t, "carol", 0, invoice(InvoiceStep::Held));
        tell(&mut t, "carol", 900, invoice(InvoiceStep::Canceled));
        tell(&mut t, "bob", 400, forward(1, ForwardStep::Returned));
        tell(
            &mut t,
            "alice",
            500,
            payment(PaymentStep::Failed(Failure::default())),
        );
        let titles: Vec<_> = t
            .after(0)
            .into_iter()
            .map(|e| (e.title, e.noticed))
            .collect();
        let expected = [
            ("Payment started", false),
            ("Payment forwarded", false),
            ("Payment held", true),
            ("Invoice canceled", true),
            ("Forward returned", false),
            ("Payment failed", false),
        ];
        assert_eq!(
            titles,
            expected.map(|(title, noticed)| (title.to_owned(), noticed))
        );
    }

    #[test]
    fn an_old_answer_does_not_stop_a_new_node() {
        let mut t = network();
        let asked = boltyard_core::now();
        t.started("dave");
        let old = ["alice", "bob", "carol"].map(str::to_owned);
        assert_eq!(t.running(&old, asked - 1), [""; 0]);
        // Its start is told once, however often it is noticed.
        t.connected("dave", Some("pk-dave"));
        assert_eq!(lines(&t), ["dave: Node started, "]);
    }

    #[test]
    fn learns_a_payment_from_the_receiver_too() {
        let mut t = network();
        tell(&mut t, "bob", 1, forward(1, ForwardStep::PassedOn));
        let before = t.revision;
        // The same number in the other direction is another payment.
        tell(&mut t, "carol", 2, htlc("bc", 11, true));
        assert_eq!(t.after(before), []);
        tell(&mut t, "carol", 3, htlc("bc", 11, false));
        let changed = t.after(before);
        assert_eq!(changed[0].payment_hash.as_deref(), Some("hash"));
    }

    #[test]
    fn what_is_reported_twice_happened_once() {
        let mut t = network();
        for _ in 0..2 {
            tell(&mut t, "alice", 1, payment(PaymentStep::Started));
            tell(&mut t, "bob", 2, forward(1, ForwardStep::PassedOn));
            tell(&mut t, "carol", 3, invoice(InvoiceStep::Paid));
        }
        assert_eq!(t.after(0).len(), 3);
    }

    #[test]
    fn joins_tries_and_explains_a_failure() {
        let mut t = network();
        tell(&mut t, "alice", 1, payment(PaymentStep::Started));
        for i in 1..=3 {
            tell(&mut t, "alice", i * 10, htlc("ab", i, true));
            let failed = ForwardStep::Failed(FailureReason::Balance);
            tell(&mut t, "bob", i * 10 + 1, forward(i, failed));
        }
        let failed = PaymentStep::Failed(Failure::default());
        tell(&mut t, "alice", 100, payment(failed));
        assert_eq!(
            lines(&t),
            [
                "alice: Payment started, to carol",
                "bob: Forward failed, bob did not have enough balance to pass this on (3 tries)",
                "alice: Payment failed, bob did not have enough balance to pass this on",
            ]
        );
    }

    #[test]
    fn follows_a_channel_once_for_both_ends() {
        use ChannelState::{Active, Closing, Pending};
        let mut t = network();
        let both = |t: &mut Timeline, state| {
            t.channels(
                "pk-alice",
                &[
                    channel("ab", "bob", Active, true),
                    channel("ac", "carol", state, true),
                ],
            );
            t.channels(
                "pk-carol",
                &[
                    channel("bc", "bob", Active, false),
                    channel("ac", "alice", state, false),
                ],
            );
        };
        both(&mut t, Pending);
        both(&mut t, Active);
        both(&mut t, Active);
        both(&mut t, Closing);
        t.channels("pk-alice", &[channel("ab", "bob", Active, true)]);
        t.channels("pk-carol", &[channel("bc", "bob", Active, false)]);
        assert_eq!(
            lines(&t),
            [
                "alice: Channel opening, with carol",
                "alice: Channel opened, with carol",
                "alice: Channel closing, with carol",
                "alice: Channel closed, with carol",
            ]
        );
    }

    #[test]
    fn tells_channels_from_before_the_first_look_apart() {
        let mut t = Timeline::new(1, START);
        t.height("bitcoind", 100);
        t.connected("alice", Some("pk-alice"));
        let old = channel("99x1x0", "bob", ChannelState::Active, true);
        let new = channel("101x1x0", "bob", ChannelState::Active, true);
        t.channels("pk-alice", &[old, new]);
        let told: Vec<_> = t
            .after(0)
            .into_iter()
            .map(|e| (e.kind, e.channel))
            .collect();
        let id = Some("101x1x0".to_owned());
        let expected = [EventKind::ChannelOpening, EventKind::ChannelOpened];
        assert_eq!(told, expected.map(|kind| (kind, id.clone())));
    }

    #[test]
    fn a_stopped_node_does_not_close_its_channels() {
        let mut t = network();
        t.disconnected("alice", "pk-alice");
        t.disconnected("bob", "pk-bob");
        t.channels(
            "pk-carol",
            &[channel("bc", "bob", ChannelState::Inactive, false)],
        );
        assert_eq!(lines(&t), [""; 0]);
    }

    #[test]
    fn tells_a_stop_from_a_crash() {
        let mut t = network();
        let both = ["alice", "bob"].map(str::to_owned);
        let asked = boltyard_core::now();
        assert_eq!(t.running(&both, asked), ["carol"]);
        t.stopped("carol", Some(139));
        // Killed because it took too long, but Boltyard wanted it to end.
        t.halting("bob");
        t.stopped("bob", Some(137));
        t.halted("bob");
        // An answer from before the stop does not bring it back.
        t.running(&both, asked);
        assert_eq!(
            lines(&t),
            [
                "carol: Node crashed, It ended with exit code 139",
                "bob: Node stopped, ",
            ]
        );
        t.running(&both, boltyard_core::now() + 1);
        t.connected("bob", Some("pk-bob"));
        assert_eq!(lines(&t)[2], "bob: Node started, ");
    }

    #[test]
    fn a_renamed_node_keeps_its_events() {
        let mut t = network();
        tell(&mut t, "alice", 1, payment(PaymentStep::Started));
        t.renamed("alice", "anna");
        t.renamed("carol", "clara");
        assert_eq!(
            lines(&t),
            [
                "anna: Payment started, to clara",
                "anna: Node renamed, was alice",
                "clara: Node renamed, was carol",
            ]
        );
    }

    #[test]
    fn counts_blocks_that_came_together() {
        let mut t = network();
        for height in [101, 102, 108, 108] {
            t.height("bitcoind", height);
        }
        assert_eq!(
            lines(&t),
            [
                "bitcoind: Block mined, height 102",
                "bitcoind: 6 blocks mined, height 108",
            ]
        );
    }

    #[test]
    fn drops_the_oldest_and_leaves_nothing_behind() {
        let mut t = network();
        let extra = 50;
        for i in 0..(LIMIT + extra) as u64 {
            // Too far apart to be tries of one payment.
            let at = i * 2 * RETRY_WINDOW;
            tell(&mut t, "bob", at, forward(i, ForwardStep::PassedOn));
        }
        assert_eq!((t.entries.len(), t.dropped), (LIMIT, extra as u64));
        assert_eq!((t.ids.len(), t.passing.len()), (LIMIT, 2 * LIMIT));
        assert_eq!(t.first_id(), extra as u64 + 1);
    }

    #[test]
    fn starts_over_after_a_clear() {
        let mut t = network();
        tell(&mut t, "alice", 1, payment(PaymentStep::Started));
        t.clear(2, START + 10);
        assert!(t.after(0).is_empty());
        // Told again when the node connects the next time.
        tell(&mut t, "alice", 1, payment(PaymentStep::Started));
        assert!(t.after(0).is_empty());
    }
}

//! Counts what happens in networks while somebody watches: payments, and what nodes cost.
//!
//! Nodes are asked again and again, and what they remember is compared with the time before. So
//! this sees every payment between them, whoever made it, and nothing is saved anywhere.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{MutexGuard, PoisonError},
    time::Duration,
};

use boltyard_core::{Forward, NetworkSpec, NodeKind, NodeSpec, Outcome, Result, SentPayment};
use boltyard_runtime::Usage;
use futures_util::future::{join, join_all};
use serde::Serialize;
use tokio::time::{Instant, sleep_until};
use tracing::debug;
use ts_rs::TS;

use crate::{
    Engine,
    routes::{self, History},
};

const READ_INTERVAL: Duration = Duration::from_secs(2);
/// The time that one entry of [`Statistics::history`] stands for.
const STEP: Duration = Duration::from_secs(5);
/// An hour.
const STEPS: u64 = 720;
/// How many payments to ask for if there were more than usual since the last reading.
const MANY: usize = 2_000;

/// What happened in a network since somebody started to watch.
#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct Statistics {
    /// How long that has been.
    #[ts(type = "number")]
    pub seconds: u64,
    pub paid: u32,
    pub failed: u32,
    /// What receivers got.
    #[ts(type = "number")]
    pub amount_msat: u64,
    /// What senders paid on top.
    #[ts(type = "number")]
    pub fee_msat: u64,
    /// There were more payments at once than a node reports, so the numbers are too low.
    pub missed: bool,
    pub nodes: Vec<NodeStatistics>,
    /// One entry for every 5 seconds of the last hour. The last one is not over yet.
    pub history: Vec<PaymentCount>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct PaymentCount {
    pub paid: u32,
    pub failed: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct NodeStatistics {
    pub name: String,
    pub kind: NodeKind,
    pub sent: u32,
    pub failed: u32,
    pub received: u32,
    /// Payments it passed on. Nodes can take some seconds to report them.
    pub routed: u32,
    /// The fees for that.
    #[ts(type = "number")]
    pub earned_msat: u64,
    /// 100 is one processor core. `None` if it is not running, and until the second reading.
    pub cpu_percent: Option<f64>,
    #[ts(type = "number | null")]
    pub memory_bytes: Option<u64>,
}

/// What nodes report right now. Those that do not run, or do not answer, are left out.
#[derive(Default)]
struct Reading {
    /// With the number of payments that each was asked for.
    histories: Vec<(History, usize)>,
    usage: HashMap<String, Usage>,
}

/// The networks that are watched. Those that were not read yet have no numbers.
#[derive(Default)]
pub(crate) struct Watched(HashMap<String, Option<Watch>>);

impl Watched {
    /// Starts over, if somebody watches. For when a network is not what it was before.
    pub fn reset(&mut self, network: &str) {
        if let Some(watch) = self.0.get_mut(network) {
            *watch = None;
        }
    }

    pub fn forget(&mut self, network: &str) {
        self.0.remove(network);
    }

    pub fn rename(&mut self, network: &str, from: &str, to: &str) {
        if let Some(Some(watch)) = self.0.get_mut(network)
            && let Some(node) = watch.nodes.remove(from)
        {
            watch.nodes.insert(to.into(), node);
        }
    }
}

struct Watch {
    since: Instant,
    paid: u32,
    failed: u32,
    amount_msat: u64,
    fee_msat: u64,
    missed: bool,
    nodes: HashMap<String, Node>,
    history: VecDeque<PaymentCount>,
    /// How many entries were dropped from the front of the history.
    dropped: u64,
}

#[derive(Default)]
struct Node {
    sent: u32,
    failed: u32,
    received: u32,
    routed: u32,
    earned_msat: u64,
    /// The payments it reported lately. `None` until it answers for the first time, because
    /// everything from before that does not count.
    known: Option<BTreeMap<Id, Known>>,
    /// Payments up to this time that are not among those were dealt with before.
    forgotten: Option<u64>,
    /// Number and fees of all payments it ever passed on.
    forwarded: Option<(u32, u64)>,
    usage: Option<Usage>,
    cpu_percent: Option<f64>,
}

/// The hash alone is not enough, because an invoice can be tried again.
/// The time comes first, so that they are in order.
type Id = (u64, String);

fn id(payment: &SentPayment) -> Id {
    (payment.created_at, payment.payment_hash.clone())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Known {
    /// Counted, or from before.
    Done,
    /// Some nodes report a failure between two attempts, so it has to be there twice.
    Failing,
}

impl Watch {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            paid: 0,
            failed: 0,
            amount_msat: 0,
            fee_msat: 0,
            missed: false,
            nodes: HashMap::new(),
            history: VecDeque::from([PaymentCount::default()]),
            dropped: 0,
        }
    }

    /// The entry of the history for this moment.
    fn current(&mut self, now: Instant) -> &mut PaymentCount {
        let step = (now - self.since).as_secs() / STEP.as_secs();
        while self.dropped + (self.history.len() as u64) <= step {
            if self.history.len() as u64 == STEPS {
                self.history.pop_front();
                self.dropped += 1;
            }
            self.history.push_back(PaymentCount::default());
        }
        let last = self.history.len() - 1;
        &mut self.history[last]
    }

    /// The history with the time since the last reading, so that it always ends now.
    fn history_until(&self, now: Instant) -> Vec<PaymentCount> {
        let steps = (now - self.since).as_secs() / STEP.as_secs() + 1;
        let known = self.dropped + self.history.len() as u64;
        let quiet = steps.saturating_sub(known).min(STEPS);
        let quiet = (0..quiet).map(|_| PaymentCount::default());
        let all: Vec<_> = self.history.iter().copied().chain(quiet).collect();
        let surplus = all
            .len()
            .saturating_sub(usize::try_from(STEPS).unwrap_or(usize::MAX));
        all[surplus..].to_vec()
    }

    fn update(&mut self, spec: &NetworkSpec, reading: Reading, now: Instant) {
        self.nodes.retain(|name, _| spec.node(name).is_ok());
        let mut count = PaymentCount::default();
        for (history, latest) in &reading.histories {
            let node = self.nodes.entry(history.name.clone()).or_default();
            let (new, missed) = node.new_payments(&history.sent, *latest);
            self.missed |= missed;
            node.forwarded(&history.forwards);
            for payment in new {
                if payment.failure.is_some() {
                    count.failed += 1;
                    self.nodes.entry(history.name.clone()).or_default().failed += 1;
                    continue;
                }
                count.paid += 1;
                self.amount_msat += payment.amount_msat;
                self.fee_msat += payment.fee_msat;
                self.nodes.entry(history.name.clone()).or_default().sent += 1;
                let others = || reading.histories.iter().map(|(history, _)| history);
                let to = routes::paid_through_offer(others(), payment)
                    .or_else(|| others().find(|h| h.pubkey == payment.destination));
                if let Some(to) = to {
                    self.nodes.entry(to.name.clone()).or_default().received += 1;
                }
            }
        }
        for node in &spec.nodes {
            let usage = reading.usage.get(&node.name).copied();
            let node = self.nodes.entry(node.name.clone()).or_default();
            node.cpu_percent = usage.and_then(|now| now.cpu_percent_since(node.usage.as_ref()?));
            node.usage = usage;
        }
        self.paid += count.paid;
        self.failed += count.failed;
        let current = self.current(now);
        current.paid += count.paid;
        current.failed += count.failed;
    }

    fn statistics(&self, spec: &NetworkSpec, now: Instant) -> Statistics {
        let node = |spec: &NodeSpec| {
            let node = self.nodes.get(&spec.name);
            let number = |of: fn(&Node) -> u32| node.map_or(0, of);
            NodeStatistics {
                name: spec.name.clone(),
                kind: spec.kind,
                sent: number(|n| n.sent),
                failed: number(|n| n.failed),
                received: number(|n| n.received),
                routed: number(|n| n.routed),
                earned_msat: node.map_or(0, |n| n.earned_msat),
                cpu_percent: node.and_then(|n| n.cpu_percent),
                memory_bytes: node.and_then(|n| Some(n.usage?.memory_bytes)),
            }
        };
        Statistics {
            seconds: (now - self.since).as_secs(),
            paid: self.paid,
            failed: self.failed,
            amount_msat: self.amount_msat,
            fee_msat: self.fee_msat,
            missed: self.missed,
            nodes: spec.nodes.iter().map(node).collect(),
            history: self.history_until(now),
        }
    }
}

impl Node {
    /// Whether there may be payments between the last reading and the latest ones.
    fn has_gap(&self, sent: &[SentPayment], latest: usize) -> bool {
        match &self.known {
            None => false,
            Some(known) if known.is_empty() => sent.len() >= latest,
            // Without a gap, some from before are still there.
            Some(known) => !sent.iter().any(|p| known.contains_key(&id(p))),
        }
    }

    /// Whether the latest payments are not enough to go on from the last reading.
    fn needs_more(&self, sent: &[SentPayment], latest: usize) -> bool {
        let gone = |id: &Id| !sent.iter().any(|p| self::id(p) == *id);
        let mut known = self.known.iter().flatten();
        self.has_gap(sent, latest) || known.any(|(id, s)| *s == Known::Failing && gone(id))
    }

    /// The payments to count now, and whether there may have been more.
    fn new_payments<'a>(
        &mut self,
        sent: &'a [SentPayment],
        latest: usize,
    ) -> (Vec<&'a SentPayment>, bool) {
        let missed = self.has_gap(sent, latest);
        let Some(known) = &mut self.known else {
            let known: BTreeMap<_, _> = sent.iter().map(|p| (id(p), Known::Done)).collect();
            // It may have older ones that it did not report.
            self.forgotten = known.keys().next().map(|(at, _)| *at);
            self.known = Some(known);
            return (Vec::new(), false);
        };
        let mut new = Vec::new();
        for payment in sent {
            let id = id(payment);
            let state = match (known.get(&id), &payment.failure) {
                (Some(Known::Done), _) => continue,
                (None, _) if Some(id.0) <= self.forgotten => continue,
                (None, Some(_)) => Known::Failing,
                (Some(Known::Failing), _) | (None, None) => {
                    new.push(payment);
                    Known::Done
                }
            };
            known.insert(id, state);
        }
        while known.len() > 2 * MANY {
            self.forgotten = known.pop_first().map(|((at, _), _)| at);
        }
        (new, missed)
    }

    /// Payments passed on have no time, but nodes remember all of them.
    fn forwarded(&mut self, forwards: &[Forward]) {
        let settled = forwards.iter().filter(|f| f.outcome == Outcome::Settled);
        let now = settled.fold((0, 0), |(count, fees), f| {
            let fee = f
                .incoming
                .amount_msat
                .saturating_sub(f.outgoing.amount_msat);
            (count + 1, fees + fee)
        });
        if let Some(before) = self.forwarded.replace(now) {
            self.routed += now.0.saturating_sub(before.0);
            self.earned_msat += now.1.saturating_sub(before.1);
        }
    }
}

impl Engine {
    /// What happened in a network since this was first asked for, or since
    /// [`Engine::reset_statistics`]. `None` until the first reading, which needs a client that runs
    /// [`Engine::watch_statistics`].
    pub fn statistics(&self, network: &str) -> Result<Option<Statistics>> {
        let spec = self.store.load(network)?;
        let mut watched = self.watched();
        let Some(watch) = watched.0.get(network) else {
            watched.0.insert(network.into(), None);
            self.watched_changed.notify_one();
            return Ok(None);
        };
        let now = Instant::now();
        Ok(watch.as_ref().map(|w| w.statistics(&spec, now)))
    }

    /// Starts to count from zero.
    pub fn reset_statistics(&self, network: &str) {
        self.watched().reset(network);
        self.watched_changed.notify_one();
    }

    /// Reads the numbers of all watched networks until the engine shuts down.
    pub async fn watch_statistics(&self) {
        let mut shutting_down = self.shutting_down.subscribe();
        let work = async {
            loop {
                let next = Instant::now() + READ_INTERVAL;
                let networks: Vec<_> = self.watched().0.keys().cloned().collect();
                join_all(networks.iter().map(|n| self.read_statistics(n))).await;
                tokio::select! {
                    () = sleep_until(next) => {}
                    () = self.watched_changed.notified() => {}
                }
            }
        };
        tokio::select! {
            _ = shutting_down.wait_for(|down| *down) => {}
            () = work => {}
        }
    }

    async fn read_statistics(&self, network: &str) {
        let Ok(spec) = self.store.load(network) else {
            self.watched().forget(network);
            return;
        };
        let histories = join_all(spec.lightning_nodes().map(|n| self.recent(network, n)));
        let usage = join_all(spec.nodes.iter().map(async |n| {
            let usage = self.runtime.usage(network, &n.name).await;
            (&n.name, usage)
        }));
        let (histories, usage) = join(histories, usage).await;
        let problem = |e| debug!("no statistics from `{network}`: {e}");
        let reading = Reading {
            histories: histories
                .into_iter()
                .filter_map(|h| h.map_err(problem).ok()?)
                .collect(),
            usage: usage
                .into_iter()
                .filter_map(|(name, u)| Some((name.clone(), u.map_err(problem).ok()??)))
                .collect(),
        };
        // Nodes can be renamed or removed while they are asked, but not while this is locked.
        let mut watched = self.watched();
        let Ok(spec) = self.store.load(network) else {
            return;
        };
        let now = Instant::now();
        if let Some(watch) = watched.0.get_mut(network) {
            let watch = watch.get_or_insert_with(|| Watch::new(now));
            watch.update(&spec, reading, now);
        }
    }

    /// Everything a node did since the last reading, and how many payments it was asked for.
    async fn recent(&self, network: &str, node: &NodeSpec) -> Result<Option<(History, usize)>> {
        let usual = routes::LIMIT;
        let Some(history) = self.history(network, node, usual).await? else {
            return Ok(None);
        };
        let needs_more = match self.watched().0.get(network) {
            Some(Some(watch)) => {
                let known = watch.nodes.get(&node.name);
                known.is_some_and(|n| n.needs_more(&history.sent, usual))
            }
            _ => false,
        };
        if !needs_more {
            return Ok(Some((history, usual)));
        }
        let more = self.history(network, node, MANY).await?;
        Ok(more.map(|h| (h, MANY)))
    }

    pub(crate) fn watched(&self) -> MutexGuard<'_, Watched> {
        self.watched.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use boltyard_core::{Failure, Hop};

    use super::*;

    fn spec() -> NetworkSpec {
        NetworkSpec {
            name: "demo".into(),
            mine_every: None,
            payments: None,
            nodes: ["alice", "bob"]
                .map(|n| NodeSpec::new(n, NodeKind::Lnd))
                .into(),
        }
    }

    fn payment(id: u64, failed: bool) -> SentPayment {
        SentPayment {
            payment_hash: id.to_string(),
            destination: "pk-bob".into(),
            created_at: id,
            amount_msat: 1_000,
            fee_msat: 10,
            paths: Vec::new(),
            failure: failed.then(Failure::default),
        }
    }

    fn forward(outcome: Outcome) -> Forward {
        let hop = |amount_msat| Hop {
            channel: "1x1x1".into(),
            htlc: None,
            amount_msat,
            to: None,
        };
        Forward {
            incoming: hop(1_007),
            outgoing: hop(1_000),
            outcome,
        }
    }

    fn reading(sent: Vec<SentPayment>, forwards: Vec<Forward>) -> Reading {
        let history = |name: &str, sent, forwards| {
            let history = History {
                name: name.into(),
                pubkey: format!("pk-{name}"),
                channels: Vec::new(),
                sent,
                forwards,
                paid_offers: Vec::new(),
            };
            (history, 100)
        };
        Reading {
            histories: vec![
                history("alice", sent, Vec::new()),
                history("bob", Vec::new(), forwards),
            ],
            usage: HashMap::new(),
        }
    }

    #[test]
    fn a_receiver_that_hides_behind_an_offer_is_counted() {
        let start = Instant::now();
        let mut watch = Watch::new(start);
        watch.update(&spec(), reading(vec![], vec![]), start);
        let mut hidden = payment(1, false);
        hidden.destination = "a key that nobody knows".into();
        let mut reading = reading(vec![hidden], vec![]);
        reading.histories[1].0.paid_offers = vec!["1".into()];
        watch.update(&spec(), reading, start);
        let numbers = watch.statistics(&spec(), start);
        let received: Vec<_> = numbers.nodes.iter().map(|n| n.received).collect();
        assert_eq!((numbers.paid, received), (1, vec![0, 1]));
    }

    #[test]
    fn counts_only_what_is_new() {
        let start = Instant::now();
        let mut watch = Watch::new(start);
        let old = || vec![payment(1, false), payment(2, true)];
        watch.update(
            &spec(),
            reading(old(), vec![forward(Outcome::Settled)]),
            start,
        );
        let numbers = watch.statistics(&spec(), start);
        assert_eq!((numbers.paid, numbers.failed), (0, 0));

        let sent = || [old(), vec![payment(3, false)]].concat();
        let forwards = || {
            let failed = Outcome::Returned;
            vec![
                forward(Outcome::Settled),
                forward(Outcome::Settled),
                forward(failed),
            ]
        };
        for _ in 0..3 {
            watch.update(&spec(), reading(sent(), forwards()), start);
        }
        let numbers = watch.statistics(&spec(), start);
        assert_eq!((numbers.paid, numbers.failed), (1, 0));
        assert_eq!((numbers.amount_msat, numbers.fee_msat), (1_000, 10));
        let [alice, bob] = &numbers.nodes[..] else {
            panic!("{numbers:?}")
        };
        assert_eq!((alice.sent, alice.received), (1, 0));
        assert_eq!((bob.sent, bob.received), (0, 1));
        assert_eq!((bob.routed, bob.earned_msat), (1, 7));
        assert!(!numbers.missed);
    }

    #[test]
    fn a_failure_between_attempts_does_not_count() {
        let now = Instant::now();
        let mut watch = Watch::new(now);
        for sent in [
            vec![],
            vec![payment(1, true), payment(2, true)],
            vec![payment(1, false), payment(2, true)],
            vec![payment(1, false), payment(2, true)],
        ] {
            watch.update(&spec(), reading(sent, Vec::new()), now);
        }
        assert_eq!((watch.paid, watch.failed), (1, 1));
    }

    #[test]
    fn nodes_that_were_away_go_on_where_they_were() {
        let now = Instant::now();
        let mut watch = Watch::new(now);
        watch.update(&spec(), reading(vec![payment(1, false)], Vec::new()), now);
        watch.update(&spec(), Reading::default(), now);
        let sent = vec![payment(1, false), payment(2, false)];
        watch.update(&spec(), reading(sent, Vec::new()), now);
        assert_eq!((watch.paid, watch.missed), (1, false));
    }

    #[test]
    fn says_when_payments_may_be_missing() {
        let now = Instant::now();
        let mut watch = Watch::new(now);
        let some = |ids: std::ops::Range<u64>| {
            reading(ids.map(|id| payment(id, false)).collect(), Vec::new())
        };
        watch.update(&spec(), some(0..100), now);
        watch.update(&spec(), some(99..199), now);
        assert_eq!((watch.paid, watch.missed), (99, false));
        watch.update(&spec(), some(300..400), now);
        assert_eq!((watch.paid, watch.missed), (199, true));
    }

    #[test]
    fn never_counts_payments_twice() {
        let now = Instant::now();
        let mut watch = Watch::new(now);
        let some = |ids: std::ops::Range<u64>| {
            reading(ids.map(|id| payment(id, false)).collect(), Vec::new())
        };
        // Always the latest ones, sometimes more of them, as when a node was busy.
        watch.update(&spec(), some(4_900..5_000), now);
        watch.update(&spec(), some(4_000..6_000), now);
        assert_eq!(watch.paid, 1_000);
        watch.update(&spec(), some(5_900..6_000), now);
        watch.update(&spec(), some(4_500..6_500), now);
        assert_eq!(watch.paid, 1_500);
        for end in (7_000..=20_000).step_by(500) {
            watch.update(&spec(), some(end - 2_000..end), now);
        }
        assert_eq!((watch.paid, watch.missed), (15_000, false));
        let known = watch.nodes["alice"].known.as_ref().unwrap();
        assert_eq!(known.len(), 2 * MANY);
    }

    #[test]
    fn asks_for_more_when_the_latest_are_not_enough() {
        let sent =
            |ids: std::ops::Range<u64>| ids.map(|id| payment(id, id == 150)).collect::<Vec<_>>();
        let mut node = Node::default();
        node.new_payments(&sent(0..100), 100);
        assert!(!node.needs_more(&sent(51..151), 100));
        assert!(node.needs_more(&sent(100..200), 100));
        node.new_payments(&sent(51..151), 100);
        // The failure was only seen once.
        assert!(!node.needs_more(&sent(100..200), 100));
        assert!(node.needs_more(&sent(151..251), 100));
        node.new_payments(&sent(0..251), 2_000);
        assert!(!node.needs_more(&sent(151..251), 100));
    }

    #[test]
    fn keeps_an_hour_in_steps() {
        let start = Instant::now();
        let mut watch = Watch::new(start);
        let count = |watch: &mut Watch, id, seconds| {
            let sent = (0..=id).map(|id| payment(id, false)).collect();
            let at = start + Duration::from_secs(seconds);
            watch.update(&spec(), reading(sent, Vec::new()), at);
        };
        count(&mut watch, 0, 0);
        count(&mut watch, 1, 4);
        count(&mut watch, 2, 5);
        count(&mut watch, 3, 19);
        let paid: Vec<_> = watch.history.iter().map(|c| c.paid).collect();
        assert_eq!(paid, [1, 1, 0, 1]);
        let numbers = watch.statistics(&spec(), start + Duration::from_secs(31));
        let paid: Vec<_> = numbers.history.iter().map(|c| c.paid).collect();
        assert_eq!(paid, [1, 1, 0, 1, 0, 0, 0]);

        // Also after a long time without readings, as when the computer sleeps.
        count(&mut watch, 4, 100_000);
        assert_eq!(watch.history.len() as u64, STEPS);
        assert_eq!(watch.history.iter().map(|c| c.paid).sum::<u32>(), 1);
        assert_eq!(watch.paid, 4);
        let later = start + Duration::from_secs(100_010);
        let numbers = watch.statistics(&spec(), later);
        assert_eq!(numbers.history.len() as u64, STEPS);
        assert_eq!(numbers.history[717].paid, 1);
    }
}

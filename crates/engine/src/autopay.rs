//! Sends payments between random nodes at an interval, for every running network that asks for it
//! in its file.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{BuildHasher, RandomState},
    sync::{MutexGuard, PoisonError},
    time::Duration,
};

use boltyard_core::{
    AutoPay, Channel, ChannelState, Error, FailureReason, Invoice, LightningNode, NetworkSpec,
    NodeKind, Payment, Result, SentPayment,
};
use futures_util::{
    StreamExt,
    future::{join_all, try_join_all},
    stream::FuturesUnordered,
};
use serde::Serialize;
use tokio::time::{Instant, sleep, sleep_until, timeout};
use tracing::warn;
use ts_rs::TS;

use crate::{Engine, NodeStatus, answer};

/// How long until network files are read again, because other clients can change them too.
const LOOK_INTERVAL: Duration = Duration::from_secs(5);
/// How soon to try again when a network is just being started, stopped or saved.
const BUSY_INTERVAL: Duration = Duration::from_secs(1);
/// How often to look whether the nodes on the way of a payment still run.
const WATCH_INTERVAL: Duration = Duration::from_secs(1);
/// Longer than nodes take to say how a payment ended. Only one that hangs takes this long.
const PAYMENT_TIMEOUT: Duration = Duration::from_secs(230);
/// Where to look for a payment that just failed. Other software can have made some since.
const LATEST: usize = 20;
/// What a channel keeps back for its commitment transaction, next to its reserve.
const COMMITMENT_MSAT: u64 = 10_000_000;

/// What LND answers to an invoice whose signed bytes can also be read as another one.
const AMBIGUOUS_INVOICE: &str = "ambiguous invoice signature boundary";
/// How many invoices to create for one payment. About one in a thousand is ambiguous.
const INVOICE_TRIES: usize = 3;

/// How one automatic payment went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct AutoPayment {
    pub from: String,
    pub to: String,
    #[ts(type = "number")]
    pub amount_sat: u64,
    pub outcome: AutoPayOutcome,
    /// Why it was skipped or failed.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum AutoPayOutcome {
    Paid,
    /// It could not work right now, so it was not tried.
    Skipped,
    Failed,
}

/// The automatic payments of a network since they were turned on, or since the app was opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct AutoPayTally {
    pub paid: u32,
    pub skipped: u32,
    pub failed: u32,
    pub last: Option<AutoPayment>,
}

impl AutoPayTally {
    pub fn add(&mut self, payment: AutoPayment) {
        match payment.outcome {
            AutoPayOutcome::Paid => self.paid += 1,
            AutoPayOutcome::Skipped => self.skipped += 1,
            AutoPayOutcome::Failed => self.failed += 1,
        }
        self.last = Some(payment);
    }
}

/// When each network makes its next payment, and how the previous ones went.
#[derive(Default)]
pub(crate) struct Payments {
    next: HashMap<String, (Duration, Instant)>,
    /// Networks with a payment on its way. There is never a second one.
    busy: HashSet<String>,
    tallies: HashMap<String, AutoPayTally>,
}

impl Payments {
    /// A network that is new here, or has another interval now, pays at once.
    fn update(&mut self, wanted: &HashMap<String, Duration>, now: Instant) {
        self.next.retain(|network, _| wanted.contains_key(network));
        for (network, every) in wanted {
            match self.next.get_mut(network) {
                Some(known) if known.0 == *every => {}
                Some(known) => *known = (*every, now),
                None => {
                    self.next.insert(network.clone(), (*every, now));
                    self.tallies.remove(network);
                }
            }
        }
    }

    /// The networks that should pay now. Each is busy until [`Payments::done`].
    fn start(&mut self, now: Instant) -> Vec<String> {
        let due: Vec<_> = self
            .next
            .iter()
            .filter(|(network, (_, at))| *at <= now && !self.busy.contains(*network))
            .map(|(network, _)| network.clone())
            .collect();
        for network in &due {
            self.busy.insert(network.clone());
            if let Some((every, at)) = self.next.get_mut(network) {
                // From its start, so that slow payments do not stretch the interval. Those that
                // were missed are not made up for.
                *at = now + *every;
            }
        }
        due
    }

    fn done(&mut self, network: &str, turn: Turn, now: Instant) {
        self.busy.remove(network);
        match turn {
            Turn::Tried(payment) => {
                let tally = self.tallies.entry(network.into()).or_default();
                tally.add(payment);
            }
            Turn::Idle => {}
            Turn::Busy => {
                if let Some((_, at)) = self.next.get_mut(network) {
                    *at = now + BUSY_INTERVAL;
                }
            }
        }
    }

    /// When there is something to do again, apart from payments that end.
    fn wake(&self) -> Option<Instant> {
        let waiting = self.next.iter().filter(|(n, _)| !self.busy.contains(*n));
        waiting.map(|(_, (_, at))| *at).min()
    }
}

/// What happened when a network was due for a payment.
enum Turn {
    Tried(AutoPayment),
    /// It is stopped.
    Idle,
    /// It is in the middle of something and should be tried again soon.
    Busy,
}

/// A node as it is right before a payment.
struct Party {
    name: String,
    kind: NodeKind,
    pubkey: String,
    channels: Vec<Channel>,
}

/// A channel on the way of a payment, by its short ID, and the node it leads to.
type Step = (String, String);

/// The shortest way that can carry an amount in one piece.
fn way(parties: &[Party], from: &str, to: &str, amount_msat: u64) -> Option<Vec<Step>> {
    let find = |name: &str| parties.iter().position(|p| p.name == name);
    let (from, to) = (find(from)?, find(to)?);
    let mut before: HashMap<usize, (usize, &str)> = HashMap::new();
    let mut queue = VecDeque::from([from]);
    while let Some(at) = queue.pop_front() {
        if at == to {
            let mut steps = Vec::new();
            let mut at = to;
            while let Some((previous, id)) = before.get(&at) {
                steps.push(((*id).to_owned(), parties[at].name.clone()));
                at = *previous;
            }
            steps.reverse();
            return Some(steps);
        }
        for channel in &parties[at].channels {
            let peer = parties
                .iter()
                .position(|p| p.pubkey == channel.peer_pubkey)
                .filter(|peer| *peer != from && !before.contains_key(peer));
            if let (Some(peer), Some(id)) = (peer, &channel.short_id)
                && carries(channel, amount_msat, [parties[at].kind, parties[peer].kind])
            {
                before.insert(peer, (at, id));
                queue.push_back(peer);
            }
        }
    }
    None
}

/// Whether the owner of this side of a channel can send an amount through it, with some room for
/// the fees of the nodes after it.
fn carries(channel: &Channel, amount_msat: u64, ends: [NodeKind; 2]) -> bool {
    let capacity = channel.capacity_sat * 1000;
    // Both sides have to keep 1%.
    let kept = capacity / 100 + COMMITMENT_MSAT;
    // LDK Server lets about a quarter of a channel be on its way. More would hang for a minute.
    let limit = match ends.contains(&NodeKind::LdkServer) {
        true => capacity / 5,
        false => capacity,
    };
    channel.state == ChannelState::Active
        && amount_msat <= limit
        && channel.local_msat >= amount_msat + amount_msat / 100 + kept
}

/// A random number below `end`. Good enough for picking nodes and amounts.
fn random(end: u64) -> u64 {
    // The standard library seeds every one of these differently.
    RandomState::new().hash_one(()) % end.max(1)
}

/// Whether a node gave up on a payment before anything left it.
///
/// Nodes remember where payments failed, also because a node on the way was stopped, and then find
/// no route there for a while, although everything runs again.
async fn never_sent(payer: &dyn LightningNode, payment_hash: &str) -> bool {
    let Ok(sent) = payer.sent_payments(LATEST).await else {
        return false;
    };
    let payment = sent.iter().find(|p| p.payment_hash == payment_hash);
    payment.is_some_and(is_unsent)
}

fn is_unsent(payment: &SentPayment) -> bool {
    let failure = payment.failure.as_ref();
    payment.paths.is_empty() && failure.is_some_and(|f| f.reason == Some(FailureReason::NoRoute))
}

fn is_ambiguous(error: &Error) -> bool {
    matches!(error, Error::Node { message, .. } if message == AMBIGUOUS_INVOICE)
}

/// Creates an invoice and pays it, and returns it with how that went.
///
/// LND refuses a few valid invoices of Core Lightning before it sends anything. Which ones is up to
/// chance, so another invoice is likely to work.
async fn pay_new_invoice<C, P>(
    create: impl Fn() -> C,
    pay: impl Fn(String) -> P,
) -> Result<(Invoice, Result<Payment>)>
where
    C: Future<Output = Result<Invoice>>,
    P: Future<Output = Result<Payment>>,
{
    let mut tries = 1;
    loop {
        let invoice = create().await?;
        match pay(invoice.bolt11.clone()).await {
            Err(e) if is_ambiguous(&e) && tries < INVOICE_TRIES => tries += 1,
            paid => return Ok((invoice, paid)),
        }
    }
}

impl Engine {
    /// Starts automatic payments, changes them, or stops them. They are saved with the network and
    /// only made while a client runs [`Engine::auto_pay`].
    pub fn set_auto_pay(&self, network: &str, payments: Option<AutoPay>) -> Result<()> {
        self.store.update(network, |spec| {
            spec.payments = payments;
            Ok(())
        })?;
        // Right away, so that a client that asks next does not see the previous numbers.
        let wanted = self.auto_paid();
        self.auto_payments().update(&wanted, Instant::now());
        self.auto_pay_changed.notify_one();
        Ok(())
    }

    /// Makes the payments of all networks until the engine shuts down.
    pub async fn auto_pay(&self) {
        let mut shutting_down = self.shutting_down.subscribe();
        let work = async {
            let mut running = FuturesUnordered::new();
            loop {
                let wanted = self.auto_paid();
                let due = {
                    let mut payments = self.auto_payments();
                    payments.update(&wanted, Instant::now());
                    payments.start(Instant::now())
                };
                for network in due {
                    running.push(async move {
                        let turn = self.pay_due(&network).await;
                        (network, turn)
                    });
                }
                let look = Instant::now() + LOOK_INTERVAL;
                let wake = self.auto_payments().wake().map_or(look, |at| at.min(look));
                tokio::select! {
                    Some((network, turn)) = running.next() => {
                        let payer = match &turn {
                            Turn::Tried(payment) => Some(payment.from.clone()),
                            Turn::Idle | Turn::Busy => None,
                        };
                        self.auto_payments().done(&network, turn, Instant::now());
                        if let Some(payer) = payer {
                            // Afterwards, because clients then ask how it went.
                            self.emit(&network, &payer, NodeStatus::Running);
                        }
                    }
                    () = sleep_until(wake) => {}
                    () = self.auto_pay_changed.notified() => {}
                }
            }
        };
        tokio::select! {
            _ = shutting_down.wait_for(|down| *down) => {}
            () = work => {}
        }
    }

    /// Tries one payment between two of the chosen nodes, now and without saving anything.
    ///
    /// Fails only if there is nothing to try, such as while the network is stopped. How the payment
    /// went is part of the result.
    pub async fn simulate_payment(&self, network: &str, payments: &AutoPay) -> Result<AutoPayment> {
        let changes = self.changes(network).await;
        let spec = self.store.load(network)?;
        spec.validate_payments(payments)?;
        let parties = self.parties(&spec).await?;
        if parties.is_empty() {
            return Err(Error::invalid(format!("`{network}` is not running")));
        }
        let pairs = spec.pairs(payments);
        let picked = random(pairs.len() as u64);
        let (from, to) = pairs[usize::try_from(picked).unwrap_or_default()];
        let amount_sat = payments.min_sat + random(payments.max_sat - payments.min_sat + 1);
        let result = |outcome, reason| AutoPayment {
            from: from.into(),
            to: to.into(),
            amount_sat,
            outcome,
            reason,
        };
        let skipped = |reason: String| Ok(result(AutoPayOutcome::Skipped, Some(reason)));

        for name in [from, to] {
            if !parties.iter().any(|p| p.name == name) {
                return skipped(format!("{name} is not running"));
            }
        }
        let Some(steps) = way(&parties, from, to, amount_sat * 1000) else {
            return skipped("no channels with enough balance on the way".into());
        };
        let pay = async {
            // The first channel is its own.
            let payer = self.node(&spec, from).await?;
            let known = steps.iter().skip(1).map(|(id, _)| payer.knows_channel(id));
            let known = try_join_all(known).await?;
            if known.contains(&false) {
                return Ok(Some(format!("{from} has not heard of every channel yet")));
            }
            let (invoice, paid) = pay_new_invoice(
                || self.create_invoice(network, to, amount_sat * 1000, "Automatic payment"),
                |bolt11| async move { self.pay_invoice(network, from, &bolt11).await },
            )
            .await?;
            match paid {
                Err(Error::Node { .. }) if never_sent(&*payer, &invoice.payment_hash).await => {
                    Ok(Some(format!(
                        "{from} did not send it, which happens for a while after a payment failed \
                         on the same way"
                    )))
                }
                result => result.map(|_| None),
            }
        };
        let nodes: Vec<_> = [from]
            .into_iter()
            .chain(steps.iter().map(|(_, node)| node.as_str()))
            .collect();
        let error = tokio::select! {
            paid = timeout(PAYMENT_TIMEOUT, pay) => match paid {
                Ok(Ok(None)) => return Ok(result(AutoPayOutcome::Paid, None)),
                Ok(Ok(Some(reason))) => return skipped(reason),
                Ok(Err(e)) => e.to_string(),
                Err(_) => "it took too long".into(),
            },
            // The payment then waits for that node, which can take forever.
            name = self.until_stopped(network, &nodes) => {
                return skipped(format!("{name} was stopped meanwhile"));
            }
        };
        // The same, but noticed by the payment first.
        if let Some(name) = self.stopped(network, &nodes).await {
            return skipped(format!("{name} was stopped meanwhile"));
        }
        // Also if it runs again by now, because a restart can be over before the payment fails.
        if changes.is_none() || self.changes(network).await != changes {
            return skipped("the network was changed meanwhile".into());
        }
        Ok(result(AutoPayOutcome::Failed, Some(error)))
    }

    /// The automatic payments since they were turned on. `None` if there were none.
    pub(crate) fn auto_pay_tally(&self, network: &str) -> Option<AutoPayTally> {
        self.auto_payments().tallies.get(network).cloned()
    }

    fn auto_payments(&self) -> MutexGuard<'_, Payments> {
        let payments = self.auto_payments.lock();
        payments.unwrap_or_else(PoisonError::into_inner)
    }

    /// Networks whose files cannot be read are reported elsewhere.
    fn auto_paid(&self) -> HashMap<String, Duration> {
        let networks = self.store.list().unwrap_or_default().into_iter();
        networks
            .filter_map(|network| {
                let every = self.store.load(&network).ok()?.payments?.every;
                Some((network, Duration::from_secs(every.into())))
            })
            .collect()
    }

    async fn pay_due(&self, network: &str) -> Turn {
        // Only looked at and not kept, because a payment must never hold up stopping a network.
        if self.try_change(network).await.is_none() {
            return Turn::Busy;
        }
        let pay = async {
            let spec = self.store.load(network)?;
            let Some(payments) = &spec.payments else {
                return Ok(Turn::Idle);
            };
            let nodes = spec.lightning_nodes();
            let ports = nodes.map(|n| self.runtime.running_ports(network, &n.name));
            if try_join_all(ports).await?.iter().all(Option::is_none) {
                return Ok(Turn::Idle);
            }
            self.simulate_payment(network, payments)
                .await
                .map(Turn::Tried)
        };
        pay.await.unwrap_or_else(|e: Error| {
            warn!("cannot make a payment in {network}: {e}");
            Turn::Idle
        })
    }

    /// The Lightning nodes that run and answer.
    async fn parties(&self, spec: &NetworkSpec) -> Result<Vec<Party>> {
        let nodes = spec.lightning_nodes().map(|node| async move {
            let ports = self.runtime.running_ports(&spec.name, &node.name).await?;
            if ports.is_none() {
                return Ok(None);
            }
            let read = answer(&node.name, async {
                let connection = self.connect(&spec.name, node).await?;
                tokio::try_join!(connection.info(), connection.channels())
            });
            Ok(read.await.ok().map(|(info, channels)| Party {
                name: node.name.clone(),
                kind: node.kind,
                pubkey: info.pubkey,
                channels,
            }))
        });
        Ok(try_join_all(nodes).await?.into_iter().flatten().collect())
    }

    /// The first of these nodes that does not run.
    async fn stopped<'a>(&self, network: &str, nodes: &[&'a str]) -> Option<&'a str> {
        let ports = nodes.iter().map(|n| self.runtime.running_ports(network, n));
        let ports = join_all(ports).await;
        let mut nodes = nodes.iter().zip(ports);
        nodes.find_map(|(node, ports)| matches!(ports, Ok(None)).then_some(*node))
    }

    async fn until_stopped<'a>(&self, network: &str, nodes: &[&'a str]) -> &'a str {
        loop {
            sleep(WATCH_INTERVAL).await;
            if let Some(node) = self.stopped(network, nodes).await {
                return node;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        future::ready,
    };

    use boltyard_core::Failure;

    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn wanted(networks: &[(&str, u32)]) -> HashMap<String, Duration> {
        let networks = networks.iter();
        networks
            .map(|(name, every)| ((*name).into(), SECOND * *every))
            .collect()
    }

    fn paid() -> Turn {
        Turn::Tried(AutoPayment {
            from: "alice".into(),
            to: "bob".into(),
            amount_sat: 1,
            outcome: AutoPayOutcome::Paid,
            reason: None,
        })
    }

    #[test]
    fn there_is_one_payment_at_a_time() {
        let start = Instant::now();
        let mut payments = Payments::default();
        payments.update(&wanted(&[("a", 5)]), start);
        assert_eq!(payments.start(start), ["a"]);
        // A slow one makes others wait, and none are made up for.
        assert!(payments.start(start + SECOND * 12).is_empty());
        assert_eq!(payments.wake(), None);
        payments.done("a", paid(), start + SECOND * 12);
        assert_eq!(payments.start(start + SECOND * 12), ["a"]);
        payments.done("a", Turn::Busy, start + SECOND * 13);
        assert_eq!(payments.wake(), Some(start + SECOND * 14));
        assert_eq!(payments.tallies["a"].paid, 1);
    }

    #[test]
    fn numbers_start_over_with_the_payments() {
        let start = Instant::now();
        let mut payments = Payments::default();
        payments.update(&wanted(&[("a", 5)]), start);
        payments.start(start);
        // Turned off and on again during a payment, which still never leads to two.
        payments.update(&wanted(&[]), start);
        payments.update(&wanted(&[("a", 5)]), start);
        assert!(payments.start(start).is_empty());
        payments.done("a", paid(), start);
        // Another interval keeps them, and so does turning the payments off.
        payments.update(&wanted(&[("a", 9)]), start);
        payments.update(&wanted(&[]), start);
        assert_eq!(payments.tallies["a"].paid, 1);
        payments.update(&wanted(&[("a", 5)]), start);
        assert!(!payments.tallies.contains_key("a"));
    }

    fn channel(id: &str, peer: &str, local_sat: u64) -> Channel {
        Channel {
            id: id.into(),
            funding_outpoint: None,
            short_id: Some(id.into()),
            peer_pubkey: peer.into(),
            capacity_sat: 1_000_000,
            local_msat: local_sat * 1000,
            remote_msat: (1_000_000 - local_sat) * 1000,
            state: ChannelState::Active,
            opened_by_us: true,
        }
    }

    fn party(name: &str, kind: NodeKind, channels: Vec<Channel>) -> Party {
        Party {
            name: name.into(),
            kind,
            pubkey: name.into(),
            channels,
        }
    }

    #[test]
    fn a_way_needs_balance_in_the_right_direction() {
        let mut parties = [
            party("a", NodeKind::Lnd, vec![channel("1", "b", 500_000)]),
            party(
                "b",
                NodeKind::Cln,
                vec![channel("1", "a", 500_000), channel("2", "c", 100_000)],
            ),
            party("c", NodeKind::Lnd, vec![channel("2", "b", 900_000)]),
            party("d", NodeKind::Lnd, vec![]),
        ];
        let find = |parties: &[Party], from, to, sat: u64| {
            let steps = way(parties, from, to, sat * 1000)?;
            Some(
                steps
                    .iter()
                    .map(|(id, to)| format!("{id} to {to}"))
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            find(&parties, "a", "c", 50_000).unwrap(),
            ["1 to b", "2 to c"]
        );
        // The channel of b runs dry first, also because it has to keep a part.
        assert_eq!(find(&parties, "a", "c", 95_000), None);
        assert_eq!(
            find(&parties, "c", "a", 400_000).unwrap(),
            ["2 to b", "1 to a"]
        );
        assert_eq!(find(&parties, "a", "d", 1), None);

        parties[1].kind = NodeKind::LdkServer;
        assert_eq!(find(&parties, "c", "a", 400_000), None);
        parties[1].channels[1].state = ChannelState::Inactive;
        assert_eq!(find(&parties, "a", "c", 50_000), None);
    }

    #[test]
    fn only_payments_that_never_left_are_unsent() {
        let payment = |reason, paths| SentPayment {
            payment_hash: "hash".into(),
            destination: "bob".into(),
            created_at: 0,
            amount_msat: 1,
            fee_msat: 0,
            paths,
            failure: Some(Failure { reason, at: None }),
        };
        assert!(is_unsent(&payment(Some(FailureReason::NoRoute), vec![])));
        // It was on its way, even if it did not get through its first channel.
        assert!(!is_unsent(&payment(
            Some(FailureReason::NoRoute),
            vec![vec![]]
        )));
        assert!(!is_unsent(&payment(Some(FailureReason::Refused), vec![])));
        assert!(!is_unsent(&payment(None, vec![])));
    }

    /// Pays with these answers in turn. Returns the last invoice, how it went, and how many invoices
    /// there were.
    async fn pay_with(answers: Vec<Result<Payment>>) -> (String, Result<Payment>, usize) {
        let created = Cell::new(0);
        let answers = RefCell::new(VecDeque::from(answers));
        let create = || async {
            created.set(created.get() + 1);
            Ok(Invoice {
                bolt11: format!("invoice {}", created.get()),
                payment_hash: format!("hash {}", created.get()),
            })
        };
        let pay = |bolt11| {
            // Never the same one again.
            assert_eq!(bolt11, format!("invoice {}", created.get()));
            ready(answers.borrow_mut().pop_front().unwrap())
        };
        let (invoice, paid) = pay_new_invoice(create, pay).await.unwrap();
        (invoice.payment_hash, paid, created.get())
    }

    #[tokio::test]
    async fn only_ambiguous_invoices_are_replaced() {
        let paid = || {
            Ok(Payment {
                payment_hash: "hash".into(),
                amount_msat: 1,
                fee_msat: 0,
                held: false,
            })
        };
        let ambiguous = || Err(Error::node("alice", "ambiguous invoice signature boundary"));

        let (hash, result, created) = pay_with(vec![paid()]).await;
        assert_eq!(
            (hash.as_str(), result.is_ok(), created),
            ("hash 1", true, 1)
        );
        let (hash, result, created) = pay_with(vec![ambiguous(), ambiguous(), paid()]).await;
        assert_eq!(
            (hash.as_str(), result.is_ok(), created),
            ("hash 3", true, 3)
        );

        // Not forever.
        let always = (0..9).map(|_| ambiguous()).collect();
        let (hash, result, created) = pay_with(always).await;
        assert!(is_ambiguous(&result.unwrap_err()));
        assert_eq!((hash.as_str(), created), ("hash 3", 3));

        for other in [
            Error::node("alice", "payment failed: no route could carry it"),
            Error::node("alice", "invoice expired"),
            Error::unreachable("alice", "ambiguous invoice signature boundary"),
        ] {
            let message = other.to_string();
            let (_, result, created) = pay_with(vec![Err(other), paid()]).await;
            assert_eq!(result.unwrap_err().to_string(), message);
            assert_eq!(created, 1);
        }
    }

    #[test]
    fn random_numbers_stay_in_range() {
        let numbers: HashSet<_> = (0..200).map(|_| random(4)).collect();
        assert_eq!(numbers, HashSet::from([0, 1, 2, 3]));
        assert_eq!(random(0), 0);
    }
}

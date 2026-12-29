//! Follows what happens on an LND node.
//!
//! LND pushes most of it. Only invoices that are held, canceled or expired have to be asked for.

use std::{
    collections::{BTreeMap, HashMap},
    convert::Infallible,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use boltyard_core::{
    Activity, Error, FailureReason, ForwardStep, Happening, Hop, InvoiceStep, Micros, PaymentStep,
    Report, Result, now, within_second,
};
use reqwest::Method;
use serde_json::Value;
use tokio::{sync::Notify, time::sleep};

use crate::{
    http, lnd,
    lnd::{LndNode, array, short_id, text, uint},
    preimage,
};

/// How many of the latest payments and invoices to look at after connecting.
const RECENT: usize = 100;
/// Payments usually come in groups, which one question can cover.
const GATHER: Duration = Duration::from_millis(50);
const INVOICE_INTERVAL: Duration = Duration::from_secs(1);
/// How many open invoices are watched.
const MAX_OPEN: usize = 200;
/// Number of payments on their way that are remembered.
const MAX_SENDS: usize = 2_000;
/// The longest time between LND's decision to use a channel and the use of it, in microseconds.
const SEND_DELAY: Micros = 1_000_000;

/// Reports what happens until the node stops answering.
pub async fn follow(node: &LndNode, since: Micros, report: &Report<'_>) -> Result<()> {
    let follower = Follower {
        node,
        since,
        report,
        open: Mutex::default(),
        opened: Notify::new(),
        sends: Mutex::default(),
        sending: Notify::new(),
    };
    let ended = tokio::try_join!(
        follower.feed(Feed::Invoices),
        follower.feed(Feed::Payments),
        follower.feed(Feed::Htlcs),
        follower.open_invoices(),
        follower.recent(),
    );
    ended.map(|_: (Infallible, _, _, _, _)| ())
}

/// What LND reports by itself.
#[derive(Clone, Copy)]
enum Feed {
    Invoices,
    Payments,
    Htlcs,
}

impl Feed {
    const fn path(self) -> &'static str {
        match self {
            Self::Invoices => "/v1/invoices/subscribe",
            // Without this option, LND repeats every attempt so far whenever one changes, which can
            // be hundreds.
            Self::Payments => "/v2/router/payments?no_inflight_updates=true",
            Self::Htlcs => "/v2/router/htlcevents",
        }
    }
}

struct Follower<'a> {
    node: &'a LndNode,
    since: Micros,
    report: &'a Report<'a>,
    /// Invoices that can still be paid, by payment hash.
    open: Mutex<HashMap<String, Open>>,
    opened: Notify,
    sends: Mutex<BTreeMap<Micros, Send>>,
    /// Wakes [`Follower::recent`] up when a payment leaves this node.
    sending: Notify,
}

struct Open {
    amount_msat: u64,
    held: bool,
}

/// A payment that left through a channel.
struct Send {
    channel: String,
    htlc: u64,
    amount_msat: u64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn hash_of(raw: &Value) -> Option<String> {
    let hash = BASE64.decode(raw["r_hash"].as_str()?).ok()?;
    Some(hex::encode(hash))
}

/// LND counts in nanoseconds.
fn micros(value: &Value) -> Micros {
    uint(value) / 1000
}

/// When a payment ended. One that never left the node has no time of its own, but did not take any.
fn ended_at(payment: &Value) -> Micros {
    let htlcs = array(&payment["htlcs"]).iter();
    let last = htlcs.map(|h| micros(&h["resolve_time_ns"])).max();
    last.unwrap_or_default()
        .max(micros(&payment["creation_time_ns"]) + 1)
}

/// Why this node did not pass a payment on.
fn forward_failure(event: &Value) -> FailureReason {
    match event["failure_detail"].as_str().unwrap_or_default() {
        "INSUFFICIENT_BALANCE" => FailureReason::Balance,
        _ => lnd::reason(event["wire_failure"].as_str().unwrap_or_default()),
    }
}

impl Follower<'_> {
    fn tell(&self, at: Micros, what: Happening) {
        if at >= self.since {
            (self.report)(Activity { at, what });
        }
    }

    /// Reports what a feed says, which never ends by itself. Fails when the node stops.
    async fn feed(&self, feed: Feed) -> Result<Infallible> {
        let node = self.node;
        let unreachable = |e| Error::unreachable(&node.name, e);
        let request = node
            .request(Method::GET, feed.path())
            .timeout(http::ENDLESS);
        let mut response = request.send().await.map_err(unreachable)?;
        let mut buffer = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
            // Only the new part can hold the end of a line, and some lines are long.
            let mut from = buffer.len();
            buffer.extend_from_slice(&chunk);
            while let Some(end) = buffer[from..].iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buffer.drain(..=from + end).collect();
                from = 0;
                let body = serde_json::from_slice(&line).map_err(|e| Error::node(&node.name, e))?;
                let raw = &node.check(body, false)?["result"];
                match feed {
                    Feed::Invoices => self.invoice(raw),
                    Feed::Payments => self.payment(raw).await,
                    Feed::Htlcs => self.htlc(raw),
                }
            }
        }
        Err(Error::unreachable(&node.name, "it stopped reporting"))
    }

    fn invoice(&self, raw: &Value) {
        let Some(payment_hash) = hash_of(raw) else {
            return;
        };
        let amount_msat = uint(&raw["value_msat"]);
        let tell = |at, amount_msat, step| {
            let payment_hash = payment_hash.clone();
            let what = Happening::Invoice {
                payment_hash,
                amount_msat,
                step,
            };
            self.tell(at, what);
        };
        // Payments without an invoice get one when they arrive, which nobody created.
        if raw["is_keysend"] != true && raw["is_amp"] != true {
            let created = within_second(uint(&raw["creation_date"]));
            tell(created, amount_msat, InvoiceStep::Created);
        }
        match raw["state"].as_str().unwrap_or_default() {
            "SETTLED" => {
                lock(&self.open).remove(&payment_hash);
                let at = within_second(uint(&raw["settle_date"]));
                tell(at, uint(&raw["amt_paid_msat"]), InvoiceStep::Paid);
            }
            "OPEN" | "ACCEPTED" => {
                let held = false;
                let open = Open { amount_msat, held };
                lock(&self.open).entry(payment_hash).or_insert(open);
                self.opened.notify_one();
            }
            _ => {}
        }
    }

    /// Asks for what happens to open invoices, because LND only reports those that are paid.
    async fn open_invoices(&self) -> Result<Infallible> {
        let path =
            format!("/v1/invoices?pending_only=true&reversed=true&num_max_invoices={MAX_OPEN}");
        loop {
            if lock(&self.open).is_empty() {
                self.opened.notified().await;
            }
            sleep(INVOICE_INTERVAL).await;
            let reply = self.node.get(&path).await?;
            let pending = array(&reply["invoices"]);
            for raw in pending.iter().filter(|i| i["state"] == "ACCEPTED") {
                self.held(raw);
            }
            if pending.len() == MAX_OPEN {
                // Those that are missing may just not be among the latest.
                continue;
            }
            let hashes: Vec<_> = pending.iter().filter_map(hash_of).collect();
            let gone: Vec<_> = lock(&self.open)
                .keys()
                .filter(|h| !hashes.contains(h))
                .cloned()
                .collect();
            for payment_hash in gone {
                self.closed(payment_hash).await?;
            }
        }
    }

    fn held(&self, raw: &Value) {
        let Some(payment_hash) = hash_of(raw) else {
            return;
        };
        if let Some(open) = lock(&self.open).get_mut(&payment_hash) {
            if open.held {
                return;
            }
            open.held = true;
        }
        let htlcs = array(&raw["htlcs"]).iter();
        let arrived = htlcs.map(|h| uint(&h["accept_time"])).max();
        let what = Happening::Invoice {
            payment_hash,
            amount_msat: uint(&raw["amt_paid_msat"]).max(uint(&raw["value_msat"])),
            step: InvoiceStep::Held,
        };
        self.tell(arrived.map_or_else(now, within_second), what);
    }

    async fn closed(&self, payment_hash: String) -> Result<()> {
        let raw = match self.node.get(&format!("/v1/invoice/{payment_hash}")).await {
            Ok(raw) => raw,
            // Deleted.
            Err(Error::Node { .. }) => Value::Null,
            Err(e) => return Err(e),
        };
        if raw["state"] == "OPEN" || raw["state"] == "ACCEPTED" {
            // Created after the question.
            return Ok(());
        }
        let Some(open) = lock(&self.open).remove(&payment_hash) else {
            return Ok(());
        };
        if raw["state"] == "SETTLED" {
            return Ok(());
        }
        let expired = uint(&raw["creation_date"]) + uint(&raw["expiry"]) <= now() / 1_000_000;
        let what = Happening::Invoice {
            payment_hash,
            amount_msat: open.amount_msat,
            step: match expired && !open.held {
                true => InvoiceStep::Expired,
                false => InvoiceStep::Canceled,
            },
        };
        self.tell(now(), what);
        Ok(())
    }

    /// Reports the latest payments, now and whenever one leaves, because LND only pushes how they
    /// end. The same goes for everything from before this node was followed.
    async fn recent(&self) -> Result<Infallible> {
        let invoices = format!("/v1/invoices?reversed=true&num_max_invoices={RECENT}");
        for raw in array(&self.node.get(&invoices).await?["invoices"]) {
            self.invoice(raw);
        }
        let payments =
            format!("/v1/payments?include_incomplete=true&reversed=true&max_payments={RECENT}");
        loop {
            for raw in array(&self.node.get(&payments).await?["payments"]) {
                self.payment(raw).await;
            }
            self.sending.notified().await;
            sleep(GATHER).await;
        }
    }

    async fn payment(&self, raw: &Value) {
        let (created, ended) = (micros(&raw["creation_time_ns"]), ended_at(raw));
        let payment_hash = text(&raw["payment_hash"]);
        self.links(raw, &payment_hash);
        let end = lnd::sent(raw);
        if created < self.since && (end.is_none() || ended < self.since) {
            return;
        }
        let known = end.as_ref().map(|p| p.destination.clone());
        let on_its_way = || {
            let first = array(&raw["htlcs"]).first()?;
            Some(text(&array(&first["route"]["hops"]).last()?["pub_key"]))
        };
        let destination = known.filter(|d| !d.is_empty()).or_else(on_its_way);
        let destination = match destination {
            Some(destination) => destination,
            None => {
                let invoice = text(&raw["payment_request"]);
                // Not worth losing the payment for.
                self.node.receiver(&invoice).await.unwrap_or_default()
            }
        };
        let step = |step| Happening::Payment {
            attempt: text(&raw["creation_time_ns"]),
            payment_hash: payment_hash.clone(),
            destination: destination.clone(),
            amount_msat: uint(&raw["value_msat"]),
            step,
        };
        self.tell(created, step(PaymentStep::Started));
        if let Some(end) = end {
            let fee_msat = end.fee_msat;
            let settled = PaymentStep::Settled { fee_msat };
            self.tell(
                ended,
                step(end.failure.map_or(settled, PaymentStep::Failed)),
            );
        }
    }

    /// Finds out under which number the parts of a payment left. LND reports the number without the
    /// payment, and the payment without the number.
    fn links(&self, payment: &Value, payment_hash: &str) {
        for htlc in array(&payment["htlcs"]) {
            let Some(hop) = array(&htlc["route"]["hops"]).first() else {
                continue;
            };
            let channel = short_id(hop["chan_id"].as_str().unwrap_or_default());
            let amount_msat = uint(&htlc["route"]["total_amt_msat"]);
            let from = micros(&htlc["attempt_time_ns"]);
            let mut sends = lock(&self.sends);
            let left = sends
                .range(from..=from + SEND_DELAY)
                .find(|(_, s)| s.channel == channel && s.amount_msat == amount_msat);
            let Some(at) = left.map(|(at, _)| *at) else {
                continue;
            };
            let htlc = sends.remove(&at).map_or(0, |s| s.htlc);
            let payment_hash = payment_hash.to_owned();
            let what = Happening::Htlc {
                channel,
                htlc,
                outgoing: true,
                payment_hash,
            };
            self.tell(at, what);
        }
    }

    fn htlc(&self, raw: &Value) {
        let at = micros(&raw["timestamp_ns"]);
        let hop = |channel: &str, htlc: &str, amount_msat: &Value| Hop {
            channel: short_id(raw[channel].as_str().unwrap_or_default()),
            htlc: Some(uint(&raw[htlc])),
            amount_msat: uint(amount_msat),
            to: None,
        };
        let info = |event: &str| &raw[event]["info"];
        let outgoing = |event: &str| {
            hop(
                "outgoing_channel_id",
                "outgoing_htlc_id",
                &info(event)["outgoing_amt_msat"],
            )
        };
        if raw["event_type"] == "SEND" {
            if raw["forward_event"].is_object() {
                let hop = outgoing("forward_event");
                let mut sends = lock(&self.sends);
                // Two can leave in the same microsecond.
                let free = (at..).find(|at| !sends.contains_key(at)).unwrap_or(at);
                let send = Send {
                    channel: hop.channel,
                    htlc: hop.htlc.unwrap_or_default(),
                    amount_msat: hop.amount_msat,
                };
                sends.insert(free, send);
                if sends.len() > MAX_SENDS {
                    sends.pop_first();
                }
                self.sending.notify_one();
            }
            return;
        }
        if raw["event_type"] != "FORWARD" {
            return;
        }
        let (event, step, payment_hash) = if raw["forward_event"].is_object() {
            ("forward_event", ForwardStep::PassedOn, None)
        } else if raw["settle_event"].is_object() {
            // Only its hash leaves this function.
            let preimage = BASE64.decode(text(&raw["settle_event"]["preimage"])).ok();
            let hash = preimage.map(|p| hex::encode(preimage::hash(&p)));
            ("settle_event", ForwardStep::Settled, hash)
        } else if raw["forward_fail_event"].is_object() {
            ("forward_fail_event", ForwardStep::Returned, None)
        } else if raw["link_fail_event"].is_object() {
            let failed = ForwardStep::Failed(forward_failure(&raw["link_fail_event"]));
            ("link_fail_event", failed, None)
        } else {
            return;
        };
        let what = Happening::Forward {
            incoming: hop(
                "incoming_channel_id",
                "incoming_htlc_id",
                &info(event)["incoming_amt_msat"],
            ),
            outgoing: info(event).is_object().then(|| outgoing(event)),
            payment_hash,
            step,
        };
        self.tell(at, what);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_preimage_only_leaves_as_its_hash() {
        let node = LndNode::for_test();
        let told = Mutex::new(Vec::new());
        let report = |activity| lock(&told).push(activity);
        let follower = Follower {
            node: &node,
            since: 0,
            report: &report,
            open: Mutex::default(),
            opened: Notify::new(),
            sends: Mutex::default(),
            sending: Notify::new(),
        };
        let secret = [7; 32];
        follower.htlc(&json!({
            "incoming_channel_id": "125344325763072",
            "outgoing_channel_id": "131941395529728",
            "incoming_htlc_id": "3",
            "outgoing_htlc_id": "5",
            "timestamp_ns": "1798301909123456789",
            "event_type": "FORWARD",
            "settle_event": { "preimage": BASE64.encode(secret) },
        }));
        let told = told.into_inner().unwrap();
        let [Activity { at, what }] = &*told else {
            panic!("{told:?}");
        };
        assert_eq!(*at, 1_798_301_909_123_456);
        let Happening::Forward {
            incoming,
            payment_hash,
            step,
            ..
        } = what
        else {
            panic!("{what:?}");
        };
        assert_eq!((&*incoming.channel, incoming.htlc), ("114x3x0", Some(3)));
        assert_eq!(*step, ForwardStep::Settled);
        let hash = hex::encode(preimage::hash(&secret));
        assert_eq!(payment_hash.as_ref(), Some(&hash));
        assert!(!format!("{told:?}").contains(&hex::encode(secret)));
    }
}

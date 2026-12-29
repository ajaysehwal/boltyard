//! Follows what happens on a Core Lightning node.
//!
//! CLN numbers everything it creates or changes, and answers once there is something newer than a
//! given number. So nothing is missed, however much happens at once.

use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use boltyard_core::{
    Activity, Failure, ForwardStep, Happening, InvoiceStep, Micros, Outcome, PaymentStep, Report,
    Result, now, within_second,
};
use serde_json::{Value, json};
use tokio::time::sleep;

use crate::{
    cln,
    cln::{ClnNode, FAILED, Note, array, msat, text},
};

const NOTE_INTERVAL: Duration = Duration::from_secs(1);
/// How long a payment without any part on its way is given to try again, before it counts as failed.
const RETRY_TIME: Duration = Duration::from_secs(3);

/// Reports what happens until the node stops answering.
pub async fn follow(node: &ClnNode, since: Micros, report: &Report<'_>) -> Result<()> {
    let follower = Follower {
        node,
        since,
        report,
        payments: Mutex::default(),
    };
    let f = &follower;
    let ended = tokio::try_join!(
        f.changes(Table::Invoices, "created"),
        f.changes(Table::Invoices, "updated"),
        f.changes(Table::Htlcs, "created"),
        f.changes(Table::Forwards, "created"),
        f.changes(Table::Forwards, "updated"),
        f.changes(Table::Parts, "created"),
        f.changes(Table::Parts, "updated"),
        f.failures(),
    );
    ended.map(|_: (Infallible, _, _, _, _, _, _, _)| ())
}

/// What CLN numbers.
#[derive(Clone, Copy)]
enum Table {
    Invoices,
    Htlcs,
    Forwards,
    /// The parts of payments that this node sends.
    Parts,
}

impl Table {
    /// Its name, the command that lists it, and where the answer has the list.
    const fn names(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Invoices => ("invoices", "listinvoices", "invoices"),
            Self::Htlcs => ("htlcs", "listhtlcs", "htlcs"),
            Self::Forwards => ("forwards", "listforwards", "forwards"),
            Self::Parts => ("sendpays", "listsendpays", "payments"),
        }
    }
}

struct Follower<'a> {
    node: &'a ClnNode,
    since: Micros,
    report: &'a Report<'a>,
    /// Payments on their way, by attempt.
    payments: Mutex<HashMap<String, Underway>>,
}

struct Underway {
    payment_hash: String,
    destination: String,
    amount_msat: u64,
    /// Since when none of its parts was on its way.
    failed_since: Option<Micros>,
}

/// The parts of one payment share a group. Another try gets a new one.
fn attempt(part: &Value) -> String {
    format!("{}/{}", text(&part["payment_hash"]), part["groupid"])
}

/// CLN gives some times in seconds, with a fraction.
fn micros(value: &Value) -> Option<Micros> {
    // Exact for longer than this program will be used.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    value.as_f64().map(|seconds| (seconds * 1e6) as Micros)
}

fn seconds(value: &Value) -> Micros {
    value.as_u64().map_or_else(now, within_second)
}

impl Follower<'_> {
    fn tell(&self, at: Micros, what: Happening) {
        if at >= self.since {
            (self.report)(Activity { at, what });
        }
    }

    fn payments(&self) -> MutexGuard<'_, HashMap<String, Underway>> {
        self.payments.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reports everything that is created, or updated, from now on.
    async fn changes(&self, table: Table, index: &'static str) -> Result<Infallible> {
        let (subsystem, list, items) = table.names();
        let is_new = index == "created";
        let number = format!("{index}_index");
        // The number zero always exists, so this only says what the last one is.
        let mut last = self.reached(subsystem, index, 0).await?;
        loop {
            let reached = self.reached(subsystem, index, last + 1).await?;
            let params = json!({ "index": index, "start": last + 1 });
            let reply = self.node.call(list, params).await?;
            // What was deleted in the meantime is not listed any more.
            last = last.max(reached);
            for raw in array(&reply[items]) {
                match table {
                    Table::Invoices => self.invoice(raw, is_new),
                    Table::Htlcs => self.htlc(raw),
                    Table::Forwards => self.forward(raw),
                    Table::Parts if is_new => self.started(raw).await,
                    Table::Parts => self.ended(raw).await,
                }
                last = last.max(raw[&number].as_u64().unwrap_or(0));
            }
        }
    }

    /// Waits until something has this number, and says which one is the last.
    async fn reached(&self, subsystem: &str, index: &str, number: u64) -> Result<u64> {
        let params = json!({ "subsystem": subsystem, "indexname": index, "nextvalue": number });
        Ok(self.node.wait(params).await?[index].as_u64().unwrap_or(0))
    }

    fn invoice(&self, raw: &Value, is_new: bool) {
        let tell = |at, amount: &Value, step| {
            let what = Happening::Invoice {
                payment_hash: text(&raw["payment_hash"]),
                amount_msat: msat(amount),
                step,
            };
            self.tell(at, what);
        };
        if is_new {
            tell(now(), &raw["amount_msat"], InvoiceStep::Created);
        }
        let (at, step) = match raw["status"].as_str() {
            Some("paid") => (seconds(&raw["paid_at"]), InvoiceStep::Paid),
            Some("expired") => (seconds(&raw["expires_at"]), InvoiceStep::Expired),
            _ => return,
        };
        let received = &raw["amount_received_msat"];
        let amount = match received.is_null() {
            true => &raw["amount_msat"],
            false => received,
        };
        tell(at, amount, step);
    }

    fn htlc(&self, raw: &Value) {
        let what = Happening::Htlc {
            channel: text(&raw["short_channel_id"]),
            htlc: raw["id"].as_u64().unwrap_or(0),
            outgoing: raw["direction"] == "out",
            payment_hash: text(&raw["payment_hash"]),
        };
        self.tell(now(), what);
    }

    fn forward(&self, raw: &Value) {
        let (incoming, outgoing) = cln::hops(raw);
        let end = cln::forwarded(raw).map(|f| match f.outcome {
            Outcome::Settled => ForwardStep::Settled,
            Outcome::Returned => ForwardStep::Returned,
            Outcome::Failed(reason) => ForwardStep::Failed(reason),
        });
        let received = micros(&raw["received_time"]).unwrap_or_else(now);
        let step = |step| Happening::Forward {
            incoming: incoming.clone(),
            outgoing: Some(outgoing.clone()),
            payment_hash: None,
            step,
        };
        if !matches!(end, Some(ForwardStep::Failed(_))) {
            self.tell(received, step(ForwardStep::PassedOn));
        }
        if let Some(end) = end {
            let at = micros(&raw["resolved_time"]).unwrap_or(received);
            self.tell(at, step(end));
        }
    }

    async fn started(&self, part: &Value) {
        let at = seconds(&part["created_at"]);
        let attempt = attempt(part);
        let payment_hash = text(&part["payment_hash"]);
        let underway = Underway {
            payment_hash: payment_hash.clone(),
            destination: text(&part["destination"]),
            amount_msat: msat(&part["amount_msat"]),
            failed_since: None,
        };
        if self.payments().insert(attempt.clone(), underway).is_some() {
            return;
        }
        // The first part does not say how much there is in total.
        // A payment to an offer has an invoice too, of the other kind.
        let invoice = part["bolt11"].as_str().or(part["bolt12"].as_str());
        let invoice = match invoice {
            Some(invoice) => self.node.call("decode", json!({ "string": invoice })).await,
            None => Ok(Value::Null),
        };
        let total = invoice.map_or(0, |i| {
            msat(&i["amount_msat"]).max(msat(&i["invoice_amount_msat"]))
        });
        let what = Happening::Payment {
            attempt,
            payment_hash,
            destination: text(&part["destination"]),
            amount_msat: total.max(msat(&part["amount_msat"])),
            step: PaymentStep::Started,
        };
        self.tell(at, what);
    }

    /// A payment has succeeded once all of its parts have, but one that failed can try again.
    async fn ended(&self, part: &Value) {
        let params = json!({ "payment_hash": part["payment_hash"] });
        let Ok(reply) = self.node.call("listsendpays", params).await else {
            return;
        };
        let parts = array(&reply["payments"]).iter();
        let parts: Vec<_> = parts.filter(|p| p["groupid"] == part["groupid"]).collect();
        if parts.iter().any(|p| p["status"] == "pending") {
            return;
        }
        let attempt = attempt(part);
        let complete = || parts.iter().filter(|p| p["status"] == "complete");
        if complete().next().is_none() {
            if let Some(payment) = self.payments().get_mut(&attempt) {
                payment.failed_since.get_or_insert_with(now);
            }
            return;
        }
        self.payments().remove(&attempt);
        let sum = |key: &str| complete().map(|p| msat(&p[key])).sum::<u64>();
        let amount_msat = sum("amount_msat");
        let what = Happening::Payment {
            attempt,
            payment_hash: text(&part["payment_hash"]),
            destination: text(&part["destination"]),
            amount_msat,
            step: PaymentStep::Settled {
                fee_msat: sum("amount_sent_msat").saturating_sub(amount_msat),
            },
        };
        self.tell(seconds(&part["completed_at"]), what);
    }

    /// CLN never says that a payment has failed for good, only the software that made it knows. So
    /// this looks for what Boltyard noted, and otherwise for payments that do not go on.
    async fn failures(&self) -> Result<Infallible> {
        let mut known = HashSet::new();
        loop {
            sleep(NOTE_INTERVAL).await;
            let params = json!({ "key": FAILED });
            let notes = self.node.call("listdatastore", params).await?;
            for entry in array(&notes["datastore"]) {
                let note = entry["string"].as_str();
                let Some(note) = note.and_then(|n| serde_json::from_str::<Note>(n).ok()) else {
                    continue;
                };
                if known.insert((note.payment_hash.clone(), note.failed_at)) {
                    self.noted(&note);
                }
            }
            let given_up = now().saturating_sub(RETRY_TIME.as_micros() as Micros);
            let over = |p: &Underway| p.failed_since.filter(|since| *since <= given_up);
            let payments = self.payments();
            let ended = payments
                .iter()
                .filter_map(|(a, p)| Some((a.clone(), over(p)?)));
            let ended: Vec<_> = ended.collect();
            drop(payments);
            for (attempt, at) in ended {
                let Some(payment) = self.payments().remove(&attempt) else {
                    continue;
                };
                let what = Happening::Payment {
                    attempt,
                    payment_hash: payment.payment_hash,
                    destination: payment.destination,
                    amount_msat: payment.amount_msat,
                    step: PaymentStep::Failed(Failure::default()),
                };
                self.tell(at, what);
            }
        }
    }

    fn noted(&self, note: &Note) {
        let at = within_second(note.failed_at);
        let step = |attempt: &str, step| Happening::Payment {
            attempt: attempt.into(),
            payment_hash: note.payment_hash.clone(),
            destination: note.destination.clone(),
            amount_msat: note.amount_msat,
            step,
        };
        let failed = PaymentStep::Failed(note.failure());
        let mut payments = self.payments();
        let mut tries = payments.iter().filter(|(_, p)| p.failed_since.is_some());
        let tried = tries.find(|(_, p)| p.payment_hash == note.payment_hash);
        if let Some(attempt) = tried.map(|(attempt, _)| attempt.clone()) {
            payments.remove(&attempt);
            self.tell(at, step(&attempt, failed));
            return;
        }
        // It never left the node, which takes no time.
        let attempt = format!("{}/{}", note.payment_hash, note.failed_at);
        self.tell(at, step(&attempt, PaymentStep::Started));
        self.tell(at + 1, step(&attempt, failed));
    }
}

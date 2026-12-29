//! What Lightning nodes report while it happens.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::{Failure, FailureReason, Hop};

/// Microseconds since 1970. Payments between local nodes take milliseconds, and their steps have to
/// stay in order.
pub type Micros = u64;

pub fn now() -> Micros {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(Micros::MAX))
}

/// The most likely time of something that was reported just now, but only with the second in which it
/// happened.
pub fn within_second(seconds: u64) -> Micros {
    let start = seconds.saturating_mul(1_000_000);
    now().clamp(start, start.saturating_add(999_999))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    pub at: Micros,
    pub what: Happening,
}

/// Never holds a preimage, an invoice or a description, because timelines are made to be shared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Happening {
    Invoice {
        payment_hash: String,
        /// Zero if the payer chooses it.
        amount_msat: u64,
        step: InvoiceStep,
    },
    Payment {
        /// Tells tries to pay the same invoice apart.
        attempt: String,
        payment_hash: String,
        /// Empty if the node does not say it.
        destination: String,
        amount_msat: u64,
        step: PaymentStep,
    },
    /// A payment on its way through this node.
    Forward {
        incoming: Hop,
        /// Unknown when it was reported before.
        outgoing: Option<Hop>,
        payment_hash: Option<String>,
        step: ForwardStep,
    },
    /// Which payment has this number on a channel, so that the nodes on its way can be told what
    /// they passed on. Each direction of a channel has its own numbers.
    Htlc {
        channel: String,
        htlc: u64,
        outgoing: bool,
        payment_hash: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvoiceStep {
    Created,
    /// The payment has arrived, but the node has not accepted it for good.
    Held,
    Paid,
    Canceled,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaymentStep {
    Started,
    Settled { fee_msat: u64 },
    Failed(Failure),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForwardStep {
    PassedOn,
    Settled,
    /// Passed on, but it came back.
    Returned,
    /// Never passed on.
    Failed(FailureReason),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_in_seconds_is_completed_but_never_changed() {
        let second = now() / 1_000_000;
        for at in [second, second - 5, second + 5] {
            assert_eq!(within_second(at) / 1_000_000, at);
        }
        // Reported later than it happened, so the end of the second is closest.
        assert_eq!(within_second(5), 5_999_999);
    }
}

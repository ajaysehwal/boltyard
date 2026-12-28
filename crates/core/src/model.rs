use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// What a node implementation supports. Clients branch on these, never on the node kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Capabilities {
    /// Whether it can receive payments through BOLT 12 offers. Some nodes need an option for that.
    pub create_offers: bool,
    pub pay_offers: bool,
    pub splicing: bool,
    /// Whether it can keep a payment waiting until someone decides about it.
    pub hold_invoices: bool,
    /// Its HTTPS API, for nodes that can be used through a tunnel or Tor.
    pub remote_port: Option<u16>,
    /// Whether apps can use it through Lightning Node Connect.
    pub lnc: bool,
    /// Whether that is always on, because the implementation brings it.
    pub lnc_built_in: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeInfo {
    pub pubkey: String,
    pub alias: String,
    pub version: String,
    /// Where peers reach it over Tor, as `host:port`.
    pub onion: Option<String>,
    pub block_height: u32,
    /// Whether the node's wallet has processed `block_height` too, so it accepts operations.
    pub synced: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Balance {
    #[ts(type = "number")]
    pub onchain_sat: u64,
    #[ts(type = "number")]
    pub onchain_spendable_sat: u64,
    #[ts(type = "number")]
    pub lightning_sat: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ChannelState {
    /// Being opened, or not usable everywhere yet.
    Pending,
    /// Ready to route payments.
    Active,
    /// Open, but the peer is offline.
    Inactive,
    /// Being closed. After a force close this lasts until the locked money is free.
    Closing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Channel {
    /// Implementation-specific handle, valid only on the node that reported it.
    pub id: String,
    /// `txid:vout`. The same on both ends, so it identifies a channel across nodes.
    pub funding_outpoint: Option<String>,
    /// `block x transaction x output`, which is how nodes refer to it in routes. `None` until the
    /// channel is confirmed.
    pub short_id: Option<String>,
    pub peer_pubkey: String,
    #[ts(type = "number")]
    pub capacity_sat: u64,
    #[ts(type = "number")]
    pub local_msat: u64,
    #[ts(type = "number")]
    pub remote_msat: u64,
    pub state: ChannelState,
    pub opened_by_us: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Invoice {
    pub bolt11: String,
    pub payment_hash: String,
}

/// A BOLT 12 offer. Unlike an invoice, it can be paid many times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Offer {
    pub bolt12: String,
    /// `None` if whoever pays decides.
    #[ts(type = "number | null")]
    pub amount_msat: Option<u64>,
    pub description: String,
}

impl Offer {
    /// Whether a text is an offer, rather than an invoice.
    pub fn is(text: &str) -> bool {
        let start = text.trim_start().get(..4);
        start.is_some_and(|start| start.eq_ignore_ascii_case("lno1"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum HoldStatus {
    /// Nobody has paid it yet.
    Waiting,
    /// The payment has arrived, but the node has not accepted it for good.
    Held,
    Settled,
    /// Cancelled or expired. A payment that was held is back with its sender.
    Canceled,
}

/// An invoice whose payment stays on hold until it is settled or cancelled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HoldInvoice {
    pub bolt11: String,
    pub payment_hash: String,
    #[ts(type = "number")]
    pub amount_msat: u64,
    pub memo: String,
    pub status: HoldStatus,
    /// Whether Boltyard knows its secret. Other software keeps the ones of its own invoices.
    pub can_settle: bool,
}

/// A payment that succeeded, or that the receiver holds. Failures are reported as errors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Payment {
    pub payment_hash: String,
    #[ts(type = "number")]
    pub amount_msat: u64,
    #[ts(type = "number")]
    pub fee_msat: u64,
    /// It has arrived, but the receiver can still send it back. The fee is not known yet.
    pub held: bool,
}

/// A payment on its way through one channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    /// The short ID of the channel.
    pub channel: String,
    /// Numbers the payments of one direction of the channel. Both ends use the same number.
    pub htlc: Option<u64>,
    pub amount_msat: u64,
    /// The node at the other end, if the reporting node knows it.
    pub to: Option<String>,
}

/// A payment that succeeded or failed, as its sender remembers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentPayment {
    pub payment_hash: String,
    pub destination: String,
    /// In seconds since 1970.
    pub created_at: u64,
    pub amount_msat: u64,
    pub fee_msat: u64,
    /// One path per part. Some implementations only remember the first hop of each. For a payment
    /// that failed, the way it got in its most telling attempt.
    pub paths: Vec<Vec<Hop>>,
    pub failure: Option<Failure>,
}

/// What a sender knows about a payment that failed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Failure {
    pub reason: Option<FailureReason>,
    /// The channel that did not carry the payment.
    pub at: Option<FailedHop>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureReason {
    /// Too little balance on the near side of the channel, or of all channels of the sender.
    Balance,
    /// The node at the other end was not connected.
    Offline,
    /// It arrived, and the receiver sent it back.
    Refused,
    NoRoute,
    Timeout,
    /// In the words of the node.
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedHop {
    /// The short ID of the channel.
    pub channel: String,
    /// Public keys, here and below. `None` for the sender of the payment.
    pub from: Option<String>,
    pub to: String,
}

/// A payment that a node passed on, or tried to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    pub incoming: Hop,
    pub outgoing: Hop,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Settled,
    /// Passed on, but it came back.
    Returned,
    /// Never passed on.
    Failed(FailureReason),
}

/// Pages that a node serves for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WebInterface {
    pub url: String,
    pub password: String,
}

/// Something a developer needs to connect their own software to a node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Credential {
    pub label: String,
    pub value: String,
}

impl Credential {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
        }
    }
}

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// What a node implementation supports. Clients branch on these, never on the node kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Capabilities {
    pub bolt12: bool,
    pub splicing: bool,
    pub hold_invoices: bool,
    /// Its HTTPS API, for nodes that can be used through a tunnel or Tor.
    pub remote_port: Option<u16>,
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
    /// Opening or closing.
    Pending,
    /// Ready to route payments.
    Active,
    /// Open, but the peer is offline.
    Inactive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Channel {
    /// Implementation-specific handle, valid only on the node that reported it.
    pub id: String,
    /// `txid:vout`. The same on both ends, so it identifies a channel across nodes.
    pub funding_outpoint: Option<String>,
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

/// A payment that succeeded. Failures are reported as errors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Payment {
    #[ts(type = "number")]
    pub amount_msat: u64,
    #[ts(type = "number")]
    pub fee_msat: u64,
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

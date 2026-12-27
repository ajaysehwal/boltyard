//! Shared vocabulary for Boltyard: what a network is, what a node can do, and how things fail.
//!
//! This crate knows nothing about Docker, HTTP or any UI, so everything else can depend on it.

mod activity;
mod command;
mod connect;
mod driver;
mod error;
mod model;
mod network;

pub use activity::{
    Activity, ForwardStep, Happening, InvoiceStep, Micros, PaymentStep, now, within_second,
};
pub use command::Startup;
pub use connect::{ConnectInfo, Login, Secret};
pub use driver::{
    ContainerSpec, Driver, LightningNode, NodeAccess, NodeContext, Report, TorAccess,
};
pub use error::{Error, Result};
pub use model::{
    Balance, Capabilities, Channel, ChannelState, Credential, FailedHop, Failure, FailureReason,
    Forward, HoldInvoice, HoldStatus, Hop, Invoice, NodeInfo, Offer, Outcome, Payment, SentPayment,
    WebInterface,
};
pub use network::{
    AutoPay, NetworkSpec, NodeKind, NodeSpec, next_name, validate_name, validate_tag,
};

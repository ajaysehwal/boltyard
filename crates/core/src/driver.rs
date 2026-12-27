use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;

use crate::{
    Activity, Balance, Capabilities, Channel, ConnectInfo, Credential, Error, Forward, HoldInvoice,
    Invoice, Micros, NodeInfo, NodeSpec, Offer, Payment, Result, SentPayment, Startup,
    WebInterface,
};

/// A container to run, described without reference to any container engine.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContainerSpec {
    pub image: String,
    pub cmd: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Container ports to publish on the host's loopback interface.
    pub ports: Vec<u16>,
    /// Where the node keeps its state. Backed by a volume, so it survives recreation.
    pub data_dir: String,
}

/// What a driver may know about its surroundings when describing a container.
pub struct NodeContext<'a> {
    pub spec: &'a NodeSpec,
    /// Hostname of the network's bitcoind, resolvable from inside the network.
    pub bitcoind_host: &'a str,
    /// The Tor process that belongs to this node, if it uses Tor.
    pub tor: Option<TorAccess<'a>>,
}

/// How a node reaches its own Tor process.
#[derive(Debug, Clone, Copy)]
pub struct TorAccess<'a> {
    pub host: &'a str,
    pub socks_port: u16,
    pub control_port: u16,
    pub password: &'a str,
}

/// How a driver reaches a running container.
#[async_trait]
pub trait NodeAccess: Send + Sync {
    /// Reads a file from the container, such as a certificate or macaroon.
    async fn read_file(&self, path: &str) -> Result<Vec<u8>>;
    /// The loopback port on the host that `container_port` is published on.
    fn host_port(&self, container_port: u16) -> Result<u16>;
    /// Runs a command in the container and returns what it printed. Fails if the command does.
    async fn exec(&self, command: &[&str]) -> Result<String>;
}

/// Knows how to run one Lightning implementation and how to talk to it.
#[async_trait]
pub trait Driver: Send + Sync {
    /// What a node with these settings can do. Some of it depends on its startup command.
    fn capabilities(&self, spec: &NodeSpec) -> Capabilities;
    fn startup(&self) -> Startup;
    /// Fails if the node has a startup command that cannot work.
    fn container(&self, ctx: &NodeContext<'_>) -> Result<ContainerSpec>;
    /// Fails with [`crate::Error::Unreachable`] while the node is still starting.
    async fn connect(&self, name: &str, access: &dyn NodeAccess) -> Result<Arc<dyn LightningNode>>;
    /// What a developer needs to use this node from their own code, without what is the same for
    /// every implementation.
    async fn connect_info(&self, access: &dyn NodeAccess) -> Result<ConnectInfo>;
    /// The link that mobile wallets scan to use this node at `address`, a `host:port` that can be
    /// reached from outside, and the secret in it.
    async fn wallet_link(
        &self,
        _access: &dyn NodeAccess,
        _address: &str,
    ) -> Result<(String, Credential)> {
        Err(Error::invalid("this implementation has no wallet link"))
    }
    /// Where a browser can use this node, if it has pages for that.
    fn web(&self, _access: &dyn NodeAccess) -> Option<WebInterface> {
        None
    }
}

fn no_hold_invoices() -> Error {
    Error::invalid("only LND and Lightning Terminal nodes can create hold invoices")
}

fn cannot_pay_offers() -> Error {
    Error::invalid("this node cannot pay BOLT 12 offers. Core Lightning nodes can")
}

/// Takes what a node reports.
pub type Report<'a> = dyn Fn(Activity) + Send + Sync + 'a;

/// The operations every Lightning node supports, whatever its implementation.
#[async_trait]
pub trait LightningNode: Send + Sync {
    async fn info(&self) -> Result<NodeInfo>;
    async fn balance(&self) -> Result<Balance>;
    async fn new_address(&self) -> Result<String>;
    async fn connect_peer(&self, pubkey: &str, address: &str) -> Result<()>;
    /// Starts opening a channel, of which `push_sat` belong to the other node from the start. It
    /// becomes usable only after confirmations.
    async fn open_channel(
        &self,
        pubkey: &str,
        address: &str,
        capacity_sat: u64,
        push_sat: u64,
    ) -> Result<()>;
    async fn channels(&self) -> Result<Vec<Channel>>;
    /// Whether payments can be sent through a channel anywhere in the network, because this node
    /// has heard of it and of the fees on both sides. True if the implementation cannot tell.
    async fn knows_channel(&self, _short_id: &str) -> Result<bool> {
        Ok(true)
    }
    async fn close_channel(&self, channel: &Channel, force: bool) -> Result<()>;
    async fn create_invoice(&self, amount_msat: u64, memo: &str) -> Result<Invoice>;
    /// Creates an invoice whose payment waits for [`LightningNode::settle_invoice`] or
    /// [`LightningNode::cancel_invoice`].
    async fn create_hold_invoice(&self, _amount_msat: u64, _memo: &str) -> Result<Invoice> {
        Err(no_hold_invoices())
    }
    /// The latest hold invoices, the newest first.
    async fn hold_invoices(&self) -> Result<Vec<HoldInvoice>> {
        Ok(Vec::new())
    }
    /// Accepts a payment that is on hold.
    async fn settle_invoice(&self, _payment_hash: &str) -> Result<()> {
        Err(no_hold_invoices())
    }
    /// Sends a payment that is on hold back, or closes an invoice that nobody has paid.
    async fn cancel_invoice(&self, _payment_hash: &str) -> Result<()> {
        Err(no_hold_invoices())
    }
    /// Pays an invoice and waits for the final outcome.
    async fn pay_invoice(&self, bolt11: &str) -> Result<Payment>;
    /// Creates a BOLT 12 offer. Without an amount, whoever pays it decides.
    async fn create_offer(&self, _amount_msat: Option<u64>, _description: &str) -> Result<Offer> {
        Err(Error::invalid("this node cannot create BOLT 12 offers"))
    }
    /// Reads an offer that this node is about to pay.
    async fn decode_offer(&self, _bolt12: &str) -> Result<Offer> {
        Err(cannot_pay_offers())
    }
    /// Pays an offer and waits for the final outcome. `amount_msat` is for offers without one.
    async fn pay_offer(&self, _bolt12: &str, _amount_msat: Option<u64>) -> Result<Payment> {
        Err(cannot_pay_offers())
    }
    /// The payment hashes of the latest payments to offers of this node. Only for nodes that hide
    /// from the sender who they are. Without this, nobody could tell who was paid.
    async fn paid_offers(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    /// Payments this node sent, without those still on their way. At least the `latest` ones, if there
    /// are that many. Empty if the implementation does not say how they went.
    async fn sent_payments(&self, _latest: usize) -> Result<Vec<SentPayment>> {
        Ok(Vec::new())
    }
    /// Payments this node passed on. A recent one can be missing for some seconds, and some
    /// implementations leave out those that failed.
    async fn forwards(&self) -> Result<Vec<Forward>> {
        Ok(Vec::new())
    }
    /// Tells `report` what happens on this node, and first what happened `since`, until the node
    /// stops answering. Can report the same thing again. Waits forever if the implementation has no
    /// way to say it.
    async fn follow(&self, _since: Micros, _report: &Report<'_>) -> Result<()> {
        std::future::pending().await
    }
}

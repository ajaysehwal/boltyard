use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;

use crate::{
    Balance, Capabilities, Chain, Channel, Credential, Error, Forward, HoldInvoice, Invoice,
    NodeInfo, NodeSpec, Payment, Result, SentPayment, Startup, WebInterface,
};

/// A container to run, described without reference to any container engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerSpec {
    pub image: String,
    pub cmd: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Container ports to publish on the host's loopback interface.
    pub ports: Vec<u16>,
    /// Where the node keeps its state. Backed by a volume, so it survives recreation.
    pub data_dir: String,
    /// Paths and contents of files to add before it starts, for what no option can set.
    pub files: Vec<(String, String)>,
}

/// What a driver may know about its surroundings when describing a container.
pub struct NodeContext<'a> {
    pub spec: &'a NodeSpec,
    pub chain: Chain,
    /// Hostname of the network's bitcoind, resolvable from inside the network. Means nothing on a
    /// public chain, which has none.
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
    fn chain(&self) -> Chain;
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
    fn capabilities(&self) -> Capabilities;
    /// The command its nodes start with on `chain`.
    fn startup(&self, chain: Chain) -> Startup;
    /// Fails if the node has a startup command that cannot work.
    fn container(&self, ctx: &NodeContext<'_>) -> Result<ContainerSpec>;
    /// Fails with [`crate::Error::Unreachable`] while the node is still starting.
    async fn connect(&self, name: &str, access: &dyn NodeAccess) -> Result<Arc<dyn LightningNode>>;
    /// What a developer needs to use this node from their own code.
    async fn credentials(&self, access: &dyn NodeAccess) -> Result<Vec<Credential>>;
    /// The link that mobile wallets scan to use this node at `address`, a `host:port` that can be
    /// reached from outside, and the secret in it.
    async fn wallet_link(
        &self,
        _access: &dyn NodeAccess,
        _address: &str,
    ) -> Result<(String, Credential)> {
        Err(Error::invalid("this implementation has no wallet link"))
    }
    /// The words that restore the node's on-chain wallet, if it has any.
    async fn seed_phrase(&self, _access: &dyn NodeAccess) -> Result<Option<String>> {
        Ok(None)
    }
    /// Where a browser can use this node, if it has pages for that.
    fn web(&self, _access: &dyn NodeAccess) -> Option<WebInterface> {
        None
    }
}

fn no_hold_invoices() -> Error {
    Error::invalid("only LND and Lightning Terminal nodes can create hold invoices")
}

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
    /// Payments this node sent, without those still on their way. At least the `latest` ones, if there
    /// are that many. Empty if the implementation does not say how they went.
    async fn sent_payments(&self, _latest: usize) -> Result<Vec<SentPayment>> {
        Ok(Vec::new())
    }
    /// Hashes of the latest payments this node received. Only needed from implementations that do not
    /// say who they paid, to find the receiver among the other nodes.
    async fn received_payments(&self, _latest: usize) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    /// Payments this node passed on. A recent one can be missing for some seconds, and some
    /// implementations leave out those that failed.
    async fn forwards(&self) -> Result<Vec<Forward>> {
        Ok(Vec::new())
    }
}

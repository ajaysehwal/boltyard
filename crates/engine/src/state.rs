use std::collections::BTreeMap;

use boltyard_adapters::default_version;
use boltyard_core::{
    AutoPay, Balance, Capabilities, Channel, NodeInfo, NodeKind, NodeSpec, WebInterface,
};
use serde::Serialize;
use ts_rs::TS;

use crate::AutoPayTally;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum NodeStatus {
    Stopped,
    /// The container runs, but the node does not answer yet.
    Starting,
    Running,
}

/// Something changed. Clients refetch what they show, so events stay small.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct Event {
    pub network: String,
    pub node: String,
    pub status: NodeStatus,
    /// Host ports the node had to give up, because something else uses them now.
    pub moved_ports: Vec<MovedPort>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct MovedPort {
    /// The port inside the container, which tells what it is for.
    pub container: u16,
    pub from: u16,
    pub to: u16,
}

impl From<&boltyard_runtime::MovedPort> for MovedPort {
    fn from(port: &boltyard_runtime::MovedPort) -> Self {
        Self {
            container: port.container,
            from: port.from,
            to: port.to,
        }
    }
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct NetworkSummary {
    pub name: String,
    pub nodes: usize,
    pub running: usize,
    /// Why its file cannot be used. The network can do nothing until that is fixed.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct NetworkState {
    pub name: String,
    /// Seconds between blocks that are mined automatically, if they are.
    pub mine_every: Option<u32>,
    /// When the next one comes, in milliseconds since 1970. Only known to the client that mines them.
    #[ts(type = "number | null")]
    pub next_block_at: Option<u64>,
    /// Payments that are made automatically, if there are any.
    pub payments: Option<AutoPay>,
    /// How they went so far. Only known to the client that makes them.
    pub payment_tally: Option<AutoPayTally>,
    pub nodes: Vec<NodeState>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct NodeState {
    pub name: String,
    pub kind: NodeKind,
    /// The image tag it runs, or the whole image when the network file overrides it.
    pub version: String,
    pub status: NodeStatus,
    /// Why a running container is not answering.
    pub error: Option<String>,
    /// Loopback ports on the host, keyed by container port.
    pub ports: BTreeMap<u16, u16>,
    /// Whether the node can be reached from outside this computer.
    pub tunnel: bool,
    /// Whether the node uses Tor right now.
    pub tor: bool,
    /// Whether apps can use the node through Lightning Node Connect right now.
    pub lnc: bool,
    /// A Cashu mint belongs to this node.
    pub cashu: bool,
    /// Whether that mint is running right now.
    pub cashu_running: bool,
    /// An LNDhub belongs to this node.
    pub lndhub: bool,
    /// Whether that LNDhub is running right now.
    pub lndhub_running: bool,
    /// Its web interface, while it is running.
    pub web: Option<WebInterface>,
    pub capabilities: Option<Capabilities>,
    /// While the node is not running, this, the balance and the channels are the last known ones.
    pub info: Option<NodeInfo>,
    pub block_height: Option<u32>,
    pub balance: Balance,
    pub channels: Vec<Channel>,
}

impl NodeState {
    pub(crate) fn stopped(spec: &NodeSpec, capabilities: Option<Capabilities>) -> Self {
        Self {
            name: spec.name.clone(),
            kind: spec.kind,
            version: spec
                .image
                .clone()
                .or_else(|| spec.version.clone())
                .unwrap_or_else(|| default_version(spec.kind).into()),
            status: NodeStatus::Stopped,
            error: None,
            ports: BTreeMap::new(),
            tunnel: false,
            tor: false,
            lnc: false,
            cashu: spec.cashu,
            cashu_running: false,
            lndhub: spec.lndhub,
            lndhub_running: false,
            web: None,
            capabilities,
            info: None,
            block_height: None,
            balance: Balance::default(),
            channels: Vec::new(),
        }
    }
}

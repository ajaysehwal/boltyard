//! Remembers what nodes last said about themselves, so that a network looks the same while some of
//! it is stopped, restarting or being renamed.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use boltyard_core::{Balance, Channel, ChannelState, NodeInfo};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::state::{NodeState, NodeStatus};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Seen {
    info: NodeInfo,
    balance: Balance,
    #[serde(default)]
    channels: Vec<Channel>,
}

/// By node name.
pub(crate) type Nodes = BTreeMap<String, Seen>;

/// One file per network. It only holds copies, so problems with it are logged and never stop
/// anything from working.
pub(crate) struct Memory {
    dir: PathBuf,
    /// Held while a file is read and replaced.
    lock: Mutex<()>,
}

impl Memory {
    pub fn new(home: &Path) -> Self {
        Self {
            dir: home.join("seen"),
            lock: Mutex::default(),
        }
    }

    /// Learns from the nodes that are running, and completes the others with what is known.
    pub fn complete(&self, network: &str, nodes: &mut [NodeState]) {
        self.update(network, |seen| complete(seen, nodes));
    }

    /// Lets a node keep its memories under a new name.
    ///
    /// They also stay under the old one, for a view of the network that is being read right now.
    /// [`Memory::forget`] removes them once another node takes the name.
    pub fn rename(&self, network: &str, from: &str, to: &str) {
        self.update(network, |seen| {
            if let Some(node) = seen.get(from).cloned() {
                seen.insert(to.into(), node);
            }
        });
    }

    pub fn forget(&self, network: &str, node: &str) {
        self.update(network, |seen| {
            seen.remove(node);
        });
    }

    pub fn forget_network(&self, network: &str) {
        self.update(network, Nodes::clear);
    }

    /// Everything known about a network, to be put back with [`Memory::replace`].
    pub fn recall(&self, network: &str) -> Nodes {
        let mut known = Nodes::new();
        self.update(network, |seen| known.clone_from(seen));
        known
    }

    /// The public keys of a network's nodes, as far as they have ever been seen.
    pub fn pubkeys(&self, network: &str) -> HashSet<String> {
        let nodes = self.recall(network).into_values();
        nodes.map(|seen| seen.info.pubkey).collect()
    }

    pub fn replace(&self, network: &str, nodes: Nodes) {
        self.update(network, |seen| *seen = nodes);
    }

    fn update(&self, network: &str, change: impl FnOnce(&mut Nodes)) {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let path = self.dir.join(format!("{network}.toml"));
        let text = fs::read_to_string(&path).unwrap_or_default();
        let before: Nodes = toml::from_str(&text).unwrap_or_else(|e| {
            warn!("ignoring {}: {e}", path.display());
            Nodes::new()
        });
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return;
        }
        if let Err(e) = self.save(&path, &after) {
            warn!("cannot save {}: {e}", path.display());
        }
    }

    fn save(&self, path: &Path, nodes: &Nodes) -> Result<(), Box<dyn std::error::Error>> {
        if nodes.is_empty() {
            return Ok(fs::remove_file(path)?);
        }
        fs::create_dir_all(&self.dir)?;
        // Replaced in one step, so that nobody reads half a file.
        let temp = path.with_extension("tmp");
        fs::write(&temp, toml::to_string(nodes)?)?;
        Ok(fs::rename(&temp, path)?)
    }
}

fn complete(seen: &mut Nodes, nodes: &mut [NodeState]) {
    let mut live = BTreeMap::new();
    for node in nodes.iter() {
        if let (NodeStatus::Running, Some(info)) = (node.status, &node.info) {
            live.insert(info.pubkey.clone(), node.channels.clone());
            let now = Seen {
                info: info.clone(),
                balance: node.balance,
                channels: node.channels.clone(),
            };
            seen.insert(node.name.clone(), now);
        }
    }
    for node in nodes.iter_mut().filter(|n| n.status != NodeStatus::Running) {
        let Some(known) = seen.get_mut(&node.name) else {
            continue;
        };
        // The other side can close a channel while this node is away.
        known.channels.retain(|c| {
            live.get(&c.peer_pubkey).is_none_or(|theirs| {
                let same = |t: &Channel| t.funding_outpoint == c.funding_outpoint;
                theirs.iter().any(same)
            })
        });
        node.info = Some(known.info.clone());
        node.balance = known.balance;
        node.channels.clone_from(&known.channels);
        for channel in &mut node.channels {
            if channel.state == ChannelState::Active {
                channel.state = ChannelState::Inactive;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use boltyard_core::{NodeKind, NodeSpec};

    use super::*;

    fn stopped(name: &str) -> NodeState {
        NodeState::stopped(&NodeSpec::new(name, NodeKind::Lnd), None)
    }

    fn running(name: &str, peers: &[&str]) -> NodeState {
        let channel = |peer: &&str| Channel {
            id: "1".into(),
            funding_outpoint: Some("tx:0".into()),
            short_id: None,
            peer_pubkey: format!("pk-{peer}"),
            capacity_sat: 1000,
            local_msat: 1000,
            remote_msat: 0,
            state: ChannelState::Active,
            opened_by_us: true,
        };
        NodeState {
            status: NodeStatus::Running,
            info: Some(NodeInfo {
                pubkey: format!("pk-{name}"),
                alias: name.into(),
                version: String::new(),
                onion: None,
                block_height: 1,
                synced: true,
            }),
            channels: peers.iter().map(channel).collect(),
            ..stopped(name)
        }
    }

    #[test]
    fn a_stopped_node_keeps_its_channels() {
        let mut seen = Nodes::new();
        complete(&mut seen, &mut [running("a", &["b"]), running("b", &["a"])]);
        for other in [stopped("b"), running("b", &["a"])] {
            let mut nodes = [stopped("a"), other];
            complete(&mut seen, &mut nodes);
            assert_eq!(nodes[0].info.as_ref().unwrap().pubkey, "pk-a");
            assert_eq!(nodes[0].channels[0].state, ChannelState::Inactive);
            assert_eq!(nodes[0].status, NodeStatus::Stopped);
        }
    }

    #[test]
    fn a_channel_closed_by_the_other_side_does_not_come_back() {
        let mut seen = Nodes::new();
        complete(&mut seen, &mut [running("a", &["b"]), running("b", &["a"])]);
        for other in [running("b", &[]), stopped("b")] {
            let mut nodes = [stopped("a"), other];
            complete(&mut seen, &mut nodes);
            assert_eq!(nodes[0].channels, []);
        }
    }

    #[test]
    fn memories_follow_a_rename_and_end_with_the_node() {
        let home = std::env::temp_dir().join(format!("boltyard-memory-{}", std::process::id()));
        let memory = Memory::new(&home);
        let channels = |name: &str| {
            let mut nodes = [stopped(name)];
            memory.complete("demo", &mut nodes);
            nodes[0].channels.len()
        };
        memory.complete("demo", &mut [running("a", &["b"])]);
        memory.rename("demo", "a", "c");
        assert_eq!((channels("a"), channels("c")), (1, 1));
        memory.forget("demo", "a");
        assert_eq!((channels("a"), channels("c")), (0, 1));
        memory.forget_network("demo");
        assert_eq!(channels("c"), 0);
        assert_eq!(fs::read_dir(home.join("seen")).unwrap().count(), 0);
        fs::remove_dir_all(home).unwrap();
    }
}

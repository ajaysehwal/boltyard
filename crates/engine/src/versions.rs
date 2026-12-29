use boltyard_adapters::{
    ECLAIR_BITCOIND, default_version, is_older, is_too_old_for, known_version,
};
use boltyard_core::{NodeKind, NodeSpec};
use serde::Serialize;
use ts_rs::TS;

/// A node that has to move to another version before the nodes of its network work together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct VersionChange {
    pub name: String,
    pub kind: NodeKind,
    pub from: String,
    pub to: String,
}

/// What has to change so that these nodes work in one network. Empty if they do already.
pub fn version_changes(nodes: &[NodeSpec]) -> Vec<VersionChange> {
    let Some(chain) = nodes.iter().find(|n| n.kind == NodeKind::Bitcoind) else {
        return Vec::new();
    };
    let change = |node: &NodeSpec, to: &str| VersionChange {
        name: node.name.clone(),
        kind: node.kind,
        from: known_version(node).unwrap_or_default().into(),
        to: to.into(),
    };
    let mut chain = chain.clone();
    let mut changes = Vec::new();
    let has_eclair = nodes.iter().any(|n| n.kind == NodeKind::Eclair);
    if has_eclair && known_version(&chain).is_some_and(|v| is_older(v, ECLAIR_BITCOIND)) {
        changes.push(change(&chain, ECLAIR_BITCOIND));
        chain.version = Some(ECLAIR_BITCOIND.into());
    }
    let old = nodes.iter().filter(|n| is_too_old_for(n, &chain));
    changes.extend(old.map(|n| change(n, default_version(n.kind))));
    changes
}

pub(crate) fn apply(changes: &[VersionChange], nodes: &mut [NodeSpec]) {
    for change in changes {
        for node in nodes.iter_mut().filter(|n| n.name == change.name) {
            node.version = Some(change.to.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, kind: NodeKind, version: &str) -> NodeSpec {
        let mut node = NodeSpec::new(name, kind);
        node.version = Some(version.into());
        node
    }

    #[test]
    fn eclair_moves_bitcoin_core_and_the_nodes_that_would_stop_with_it() {
        let names = |nodes: &[NodeSpec]| {
            let changes = version_changes(nodes).into_iter();
            changes.map(|c| (c.name, c.to)).collect::<Vec<_>>()
        };
        let mut nodes = vec![
            node("bitcoind", NodeKind::Bitcoind, "31.3"),
            node("alice", NodeKind::Lnd, "v0.20.0-beta"),
            node("bob", NodeKind::Lnd, "v0.21.8-beta"),
            node("carol", NodeKind::Cln, "v25.12.1"),
        ];
        assert_eq!(names(&nodes), []);
        nodes.push(NodeSpec::new("dave", NodeKind::Eclair));
        let expected = [
            ("bitcoind".into(), ECLAIR_BITCOIND.into()),
            ("alice".into(), default_version(NodeKind::Lnd).into()),
        ];
        assert_eq!(names(&nodes), expected);
        apply(&version_changes(&nodes), &mut nodes);
        assert_eq!(names(&nodes), []);

        // Nobody knows what is in other images, or in tags without a number.
        nodes[0].version = Some("latest".into());
        assert_eq!(names(&nodes), []);
        nodes[0].version = Some("30.0".into());
        nodes[0].image = Some("mine/bitcoin".into());
        assert_eq!(names(&nodes), []);
    }
}

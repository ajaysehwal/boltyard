use boltyard_core::{Error, NodeKind, NodeSpec, Result};

use crate::{default_version, eclair::is_older};

/// From here on, Bitcoin Core no longer lists taproot as an upgrade of the network. Older versions of
/// LND look for it there, and stop when it is missing.
const WITHOUT_TAPROOT: &str = "32";

/// The version that a node runs, or `None` if it has an image of its own, whose content nobody knows.
pub fn known_version(node: &NodeSpec) -> Option<&str> {
    let version = node.version.as_deref();
    match node.image {
        Some(_) => None,
        None => Some(version.unwrap_or_else(|| default_version(node.kind))),
    }
}

/// Whether a node stops at once with this Bitcoin Core node, because its LND is too old for it.
pub fn is_too_old_for(node: &NodeSpec, bitcoind: &NodeSpec) -> bool {
    let oldest = match node.kind {
        NodeKind::Lnd => (0, 21),
        // The first with LND 0.21.
        NodeKind::Litd => (0, 17),
        _ => return false,
    };
    known_version(bitcoind).is_some_and(|version| !is_older(version, WITHOUT_TAPROOT))
        && known_version(node)
            .and_then(numbers)
            .is_some_and(|version| version < oldest)
}

/// Fails if a node could not start with this Bitcoin Core node, and says what to do about it.
pub fn check_lnd(node: &NodeSpec, bitcoind: &NodeSpec) -> Result<()> {
    if !is_too_old_for(node, bitcoind) {
        return Ok(());
    }
    Err(Error::invalid(format!(
        "`{}` runs {}, which does not start with Bitcoin Core {WITHOUT_TAPROOT} or newer. Change its \
         version to {} first. Its wallet and channels are kept",
        node.name,
        known_version(node).unwrap_or_default(),
        default_version(node.kind),
    )))
}

/// The first two numbers of a version. `None` for tags such as `latest`.
fn numbers(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.trim_start_matches('v').split(['.', '-']);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(kind: NodeKind, version: &str) -> NodeSpec {
        let mut node = NodeSpec::new("node", kind);
        node.version = Some(version.into());
        node
    }

    #[test]
    fn older_lnd_does_not_go_with_bitcoin_core_32() {
        let fails = |kind, version: &str, core: &str| {
            check_lnd(&node(kind, version), &node(NodeKind::Bitcoind, core)).is_err()
        };
        for version in ["v0.18.0-beta", "v0.20.8-beta"] {
            assert!(fails(NodeKind::Lnd, version, "32.1"), "{version}");
            assert!(!fails(NodeKind::Lnd, version, "31.3"), "{version}");
        }
        for version in ["v0.21.0-beta", "v0.22.0-beta", "v1.0.0", "latest"] {
            assert!(!fails(NodeKind::Lnd, version, "33.0"), "{version}");
        }
        assert!(fails(NodeKind::Litd, "v0.16.1-alpha", "32.1"));
        assert!(!fails(NodeKind::Litd, "v0.17.0-alpha", "32.1"));
        assert!(!fails(NodeKind::Cln, "v25.12.1", "32.1"));

        let mut own = node(NodeKind::Lnd, "v0.20.0-beta");
        own.image = Some("mine/lnd".into());
        check_lnd(&own, &node(NodeKind::Bitcoind, "32.1")).unwrap();
        // Those that Boltyard uses by itself have to work.
        for kind in [NodeKind::Lnd, NodeKind::Litd] {
            assert!(!fails(kind, default_version(kind), "32.1"));
        }
    }
}

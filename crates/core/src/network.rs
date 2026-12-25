use std::{
    collections::{BTreeMap, HashSet},
    ops::RangeInclusive,
};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum NodeKind {
    Bitcoind,
    Lnd,
    Cln,
    LdkServer,
    /// Lightning Terminal, which runs an LND node of its own.
    Litd,
}

impl NodeKind {
    pub fn is_lightning(self) -> bool {
        self != Self::Bitcoind
    }
}

/// How many seconds can pass between blocks that are mined automatically.
const MINE_EVERY: RangeInclusive<u32> = 1..=24 * 60 * 60;

/// The desired state of a network. Its TOML form is meant to be committed and shared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct NetworkSpec {
    pub name: String,
    /// Seconds between blocks that are mined automatically while the app is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mine_every: Option<u32>,
    #[serde(rename = "node")]
    pub nodes: Vec<NodeSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct NodeSpec {
    pub name: String,
    pub kind: NodeKind,
    /// Tag of the implementation's official image, such as `v0.22.0-beta`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    /// Replaces the whole image, for testing a local build. Takes precedence over `version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image: Option<String>,
    /// Where the data is kept, when that is not under the node's own name. Set by renaming.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub volume: Option<String>,
    /// Gives the node an onion address, and lets it reach others.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tor: bool,
    /// Lets apps connect with a pairing phrase, through Lightning Node Connect.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lnc: bool,
    /// Extra command-line arguments, appended after the generated ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

impl NodeSpec {
    pub fn new(name: impl Into<String>, kind: NodeKind) -> Self {
        Self {
            name: name.into(),
            kind,
            version: None,
            image: None,
            volume: None,
            tor: false,
            lnc: false,
            args: Vec::new(),
            env: BTreeMap::new(),
        }
    }

    /// Whether apps can connect with a pairing phrase, because of its settings or its kind.
    pub fn has_lnc(&self) -> bool {
        self.lnc || self.kind == NodeKind::Litd
    }

    pub fn volume(&self) -> &str {
        self.volume.as_deref().unwrap_or(&self.name)
    }
}

impl NetworkSpec {
    /// A network with one bitcoind and the given number of nodes of each kind.
    pub fn generate(name: impl Into<String>, counts: &[(NodeKind, usize)]) -> Self {
        let kinds = counts
            .iter()
            .flat_map(|(kind, count)| std::iter::repeat_n(*kind, *count));
        let mut nodes = vec![NodeSpec::new("bitcoind", NodeKind::Bitcoind)];
        let mut taken = vec!["bitcoind".to_owned()];
        for kind in kinds {
            let name = next_name(&taken);
            taken.push(name.clone());
            nodes.push(NodeSpec::new(name, kind));
        }
        Self {
            name: name.into(),
            mine_every: None,
            nodes,
        }
    }

    pub fn from_toml(text: &str) -> Result<Self> {
        let spec: Self = toml::from_str(text)
            .map_err(|e| Error::invalid(format!("invalid network file: {e}")))?;
        spec.validate()?;
        Ok(spec)
    }

    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).map_err(|e| Error::invalid(e.to_string()))
    }

    pub fn validate(&self) -> Result<()> {
        validate_name(&self.name)?;
        if self.mine_every.is_some_and(|s| !MINE_EVERY.contains(&s)) {
            return Err(Error::invalid(
                "the time between blocks must be between 1 second and 24 hours",
            ));
        }
        let mut seen = HashSet::new();
        let mut volumes = HashSet::new();
        for node in &self.nodes {
            validate_name(&node.name)?;
            if let Some(version) = &node.version {
                validate_tag(version)?;
            }
            if !seen.insert(&node.name) {
                return Err(Error::invalid(format!(
                    "node name `{}` is used twice",
                    node.name
                )));
            }
            if node.tor && !matches!(node.kind, NodeKind::Lnd | NodeKind::Cln | NodeKind::Litd) {
                return Err(Error::invalid(format!(
                    "`{}` cannot use Tor, only LND, Core Lightning and Lightning Terminal can",
                    node.name
                )));
            }
            if node.lnc && node.kind == NodeKind::Litd {
                return Err(Error::invalid(format!(
                    "Lightning Node Connect is always on in `{}`, so remove `lnc`",
                    node.name
                )));
            }
            if node.lnc && node.kind != NodeKind::Lnd {
                return Err(Error::invalid(format!(
                    "`{}` cannot use Lightning Node Connect, only LND can",
                    node.name
                )));
            }
            validate_name(node.volume())?;
            if !volumes.insert(node.volume()) {
                return Err(Error::invalid(format!(
                    "`{}` would share its data with another node",
                    node.name
                )));
            }
        }
        match self
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Bitcoind)
            .count()
        {
            1 => Ok(()),
            n => Err(Error::invalid(format!(
                "a network needs exactly one bitcoind node, found {n}"
            ))),
        }
    }

    /// Adds a node. It gets a volume of its own even if a renamed node still uses this name's.
    pub fn add(&mut self, mut node: NodeSpec) -> Result<()> {
        let used = |volume: &str| self.nodes.iter().any(|n| n.volume() == volume);
        if used(node.volume()) {
            node.volume = (1..).map(|n| format!("data-{n}")).find(|v| !used(v));
        }
        self.nodes.push(node);
        self.validate()
    }

    /// Renames a node, which keeps its data. On error nothing changes.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        if !self.node(from)?.kind.is_lightning() {
            return Err(Error::invalid(format!(
                "`{from}` cannot be renamed, because every other node connects to it by name"
            )));
        }
        let mut renamed = self.clone();
        for node in renamed.nodes.iter_mut().filter(|n| n.name == from) {
            let volume = node.volume().to_owned();
            node.name = to.into();
            node.volume = (volume != to).then_some(volume);
        }
        renamed.validate()?;
        *self = renamed;
        Ok(())
    }

    pub fn node(&self, name: &str) -> Result<&NodeSpec> {
        self.nodes
            .iter()
            .find(|n| n.name == name)
            .ok_or_else(|| Error::NotFound {
                what: "node",
                name: name.into(),
            })
    }

    pub fn bitcoind(&self) -> Result<&NodeSpec> {
        self.nodes
            .iter()
            .find(|n| n.kind == NodeKind::Bitcoind)
            .ok_or_else(|| Error::NotFound {
                what: "node",
                name: "bitcoind".into(),
            })
    }

    pub fn lightning_nodes(&self) -> impl Iterator<Item = &NodeSpec> {
        self.nodes.iter().filter(|n| n.kind.is_lightning())
    }
}

/// One per letter, so names stay in alphabetical order and can be told apart by their initial.
const PEOPLE: [&str; 26] = [
    "alice", "bob", "carol", "dave", "erin", "frank", "grace", "heidi", "ivan", "judy", "kevin",
    "laura", "mike", "nina", "oscar", "peggy", "quinn", "rosa", "sybil", "trent", "ursula",
    "victor", "wendy", "xavier", "yara", "zoe",
];

/// The first name in order that is not taken: alice, bob, carol, ... then alice-2.
pub fn next_name(taken: &[String]) -> String {
    (1..)
        .flat_map(|n: usize| {
            PEOPLE.into_iter().map(move |name| match n {
                1 => name.to_owned(),
                _ => format!("{name}-{n}"),
            })
        })
        .find(|name| !taken.contains(name))
        .expect("there are more numbers than nodes")
}

/// Checks a Docker image tag, so a version can never smuggle in a different image.
pub fn validate_tag(tag: &str) -> Result<()> {
    let ok = (1..=128).contains(&tag.len())
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        && !tag.starts_with(['.', '-']);
    if ok {
        Ok(())
    } else {
        Err(Error::invalid(format!("`{tag}` is not a valid image tag")))
    }
}

/// Names become DNS labels, container names and file names, so the allowed set is strict.
pub fn validate_name(name: &str) -> Result<()> {
    let ok = (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--");
    if ok {
        return Ok(());
    }
    Err(Error::invalid(format!(
        "`{name}` is not a valid name: use 1-32 lowercase letters, digits or single inner hyphens"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(nodes: Vec<NodeSpec>) -> NetworkSpec {
        NetworkSpec {
            name: "demo".into(),
            mine_every: None,
            nodes,
        }
    }

    #[test]
    fn toml_round_trips() {
        let mut lnd = NodeSpec::new("alice", NodeKind::Lnd);
        lnd.tor = true;
        lnd.lnc = true;
        lnd.args.push("--debuglevel=debug".into());
        lnd.env.insert("A".into(), "b".into());
        let mut spec = spec(vec![NodeSpec::new("bitcoind", NodeKind::Bitcoind), lnd]);
        spec.mine_every = Some(30);
        assert_eq!(
            NetworkSpec::from_toml(&spec.to_toml().unwrap()).unwrap(),
            spec
        );
    }

    #[test]
    fn blocks_need_a_sensible_interval() {
        let mut spec = spec(vec![NodeSpec::new("bitcoind", NodeKind::Bitcoind)]);
        for (every, valid) in [(0, false), (1, true), (86_400, true), (86_401, false)] {
            spec.mine_every = Some(every);
            assert_eq!(spec.validate().is_ok(), valid, "{every}");
        }
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let text = "name = \"demo\"\n[[node]]\nname = \"b\"\nkind = \"bitcoind\"\nimagee = \"x\"\n";
        assert!(NetworkSpec::from_toml(text).is_err());
    }

    #[test]
    fn names_that_escape_paths_or_dns_are_rejected() {
        for bad in [
            "",
            "-a",
            "a-",
            "A",
            "a/b",
            "../x",
            "a.b",
            "a_b",
            "a--b",
            &"a".repeat(33),
        ] {
            assert!(validate_name(bad).is_err(), "{bad:?} should be rejected");
        }
        assert!(validate_name("node-1").is_ok());
    }

    #[test]
    fn generated_networks_are_valid_at_any_size() {
        let spec = NetworkSpec::generate("demo", &[(NodeKind::Lnd, 60), (NodeKind::Cln, 3)]);
        spec.validate().unwrap();
        assert_eq!(spec.nodes.len(), 64);
        assert_eq!(
            spec.nodes
                .iter()
                .filter(|n| n.kind == NodeKind::Cln)
                .count(),
            3
        );
    }

    #[test]
    fn names_follow_a_fixed_order_and_fill_gaps() {
        let next =
            |taken: &[&str]| next_name(&taken.iter().map(|n| n.to_string()).collect::<Vec<_>>());
        assert_eq!(next(&[]), "alice");
        assert_eq!(next(&["alice", "carol"]), "bob");
        assert_eq!(next(&PEOPLE), "alice-2");
    }

    #[test]
    fn renaming_keeps_the_data_and_never_shares_it() {
        let mut spec = spec(vec![
            NodeSpec::new("bitcoind", NodeKind::Bitcoind),
            NodeSpec::new("alice", NodeKind::Lnd),
        ]);
        spec.rename("alice", "shop").unwrap();
        assert_eq!(spec.node("shop").unwrap().volume(), "alice");

        // The name is free again, but the data behind it is not.
        spec.add(NodeSpec::new("alice", NodeKind::Lnd)).unwrap();
        assert_eq!(spec.node("alice").unwrap().volume(), "data-1");

        assert!(spec.rename("shop", "alice").is_err(), "the name is taken");
        assert!(spec.rename("shop", "Not valid").is_err());
        assert!(spec.rename("bitcoind", "chain").is_err());
        assert_eq!(spec.node("shop").unwrap().volume(), "alice");

        spec.nodes[2].volume = None;
        assert!(spec.validate().is_err(), "two nodes would share one volume");
    }

    #[test]
    fn tags_cannot_change_the_image() {
        for bad in ["", "a:b", "a/b", "a@sha256", ".a", "-a", "a b"] {
            assert!(validate_tag(bad).is_err(), "{bad:?} should be rejected");
        }
        assert!(validate_tag("v0.22.0-beta.rc1").is_ok());
    }

    #[test]
    fn needs_exactly_one_bitcoind_and_unique_names() {
        let b = |n: &str| NodeSpec::new(n, NodeKind::Bitcoind);
        assert!(spec(vec![]).validate().is_err());
        assert!(spec(vec![b("a"), b("c")]).validate().is_err());
        assert!(
            spec(vec![b("a"), NodeSpec::new("a", NodeKind::Lnd)])
                .validate()
                .is_err()
        );
        assert!(spec(vec![b("a")]).validate().is_ok());
    }

    #[test]
    fn extras_need_a_node_that_supports_them() {
        let valid = |kind, turn_on: fn(&mut NodeSpec)| {
            let mut node = NodeSpec::new("a", kind);
            turn_on(&mut node);
            let bitcoind = NodeSpec::new("b", NodeKind::Bitcoind);
            spec(vec![bitcoind, node]).validate().is_ok()
        };
        let tor = |kind| valid(kind, |n| n.tor = true);
        assert!(tor(NodeKind::Lnd) && tor(NodeKind::Cln) && tor(NodeKind::Litd));
        assert!(!tor(NodeKind::LdkServer));
        let lnc = |kind| valid(kind, |n| n.lnc = true);
        assert!(lnc(NodeKind::Lnd));
        assert!(!lnc(NodeKind::Cln) && !lnc(NodeKind::LdkServer) && !lnc(NodeKind::Litd));
    }
}

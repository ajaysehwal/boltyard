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

/// How many seconds can pass between blocks, or payments, that are made automatically.
const EVERY: RangeInclusive<u32> = 1..=24 * 60 * 60;

/// 21 million bitcoin.
const ALL_SATS: u64 = 2_100_000_000_000_000;

/// The chain that a network's nodes use. Fixed when the network is created.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum Chain {
    /// A private chain of its own, whose blocks are mined on demand.
    #[default]
    Regtest,
    /// The public test network at mutinynet.com, with a block every 30 seconds.
    Mutinynet,
}

impl Chain {
    pub fn is_public(self) -> bool {
        self == Self::Mutinynet
    }

    /// Whether Boltyard can run this kind of node on it.
    pub fn supports(self, kind: NodeKind) -> bool {
        match self {
            Self::Regtest => true,
            Self::Mutinynet => kind == NodeKind::LdkServer,
        }
    }
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// The desired state of a network. Its TOML form is meant to be committed and shared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct NetworkSpec {
    pub name: String,
    /// Left out of the file for regtest.
    #[serde(default, skip_serializing_if = "is_default")]
    #[ts(optional, as = "Option<Chain>")]
    pub chain: Chain,
    /// Seconds between blocks that are mined automatically while the app is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mine_every: Option<u32>,
    /// Payments that are made automatically while the app is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub payments: Option<AutoPay>,
    #[serde(rename = "node")]
    pub nodes: Vec<NodeSpec>,
}

/// Payments between random nodes, with a random amount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AutoPay {
    /// Seconds between payments.
    pub every: u32,
    #[ts(type = "number")]
    pub min_sat: u64,
    #[ts(type = "number")]
    pub max_sat: u64,
    /// Names of the nodes that pay. Every Lightning node if empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
    /// Names of the nodes that are paid. Every Lightning node if empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<String>,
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
    /// The node's whole startup command, if it is not Boltyard's own. See [`crate::Startup`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub command: Option<String>,
    /// Extra command-line arguments, appended after those of the command.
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
            command: None,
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
    /// A regtest network with one bitcoind and the given number of nodes of each kind.
    pub fn generate(name: impl Into<String>, counts: &[(NodeKind, usize)]) -> Self {
        Self::generate_on(Chain::Regtest, name, counts)
    }

    /// A network with the given number of nodes of each kind, and a bitcoind if the chain needs one.
    pub fn generate_on(
        chain: Chain,
        name: impl Into<String>,
        counts: &[(NodeKind, usize)],
    ) -> Self {
        let kinds = counts
            .iter()
            .flat_map(|(kind, count)| std::iter::repeat_n(*kind, *count));
        let mut nodes = match chain {
            Chain::Regtest => vec![NodeSpec::new("bitcoind", NodeKind::Bitcoind)],
            Chain::Mutinynet => Vec::new(),
        };
        let mut taken = vec!["bitcoind".to_owned()];
        for kind in kinds {
            let name = next_name(&taken);
            taken.push(name.clone());
            nodes.push(NodeSpec::new(name, kind));
        }
        Self {
            name: name.into(),
            chain,
            mine_every: None,
            payments: None,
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
        if self.mine_every.is_some_and(|s| !EVERY.contains(&s)) {
            return Err(Error::invalid(
                "the time between blocks must be between 1 second and 24 hours",
            ));
        }
        if self.chain.is_public() && self.mine_every.is_some() {
            return Err(self.only_on_regtest());
        }
        if let Some(payments) = &self.payments {
            self.validate_payments(payments)?;
        }
        let mut seen = HashSet::new();
        let mut volumes = HashSet::new();
        for node in &self.nodes {
            validate_name(&node.name)?;
            if !self.chain.supports(node.kind) {
                return Err(Error::invalid(format!(
                    "`{}` cannot run on Mutinynet, only LDK Server can",
                    node.name
                )));
            }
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
        if self.chain.is_public() {
            return Ok(());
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

    /// Whether these payments can be made between nodes of this network.
    pub fn validate_payments(&self, payments: &AutoPay) -> Result<()> {
        if self.chain.is_public() {
            return Err(self.only_on_regtest());
        }
        if !EVERY.contains(&payments.every) {
            return Err(Error::invalid(
                "the time between payments must be between 1 second and 24 hours",
            ));
        }
        if payments.min_sat == 0 || payments.min_sat > payments.max_sat {
            return Err(Error::invalid(
                "the smallest payment must be at least 1 sat and no more than the largest",
            ));
        }
        if payments.max_sat > ALL_SATS {
            return Err(Error::invalid("there are not that many bitcoin"));
        }
        for name in payments.from.iter().chain(&payments.to) {
            if !self.node(name)?.kind.is_lightning() {
                return Err(Error::invalid(format!("`{name}` is not a Lightning node")));
            }
        }
        if self.pairs(payments).is_empty() {
            return Err(Error::invalid(
                "automatic payments need a node that pays and another one that is paid",
            ));
        }
        Ok(())
    }

    /// Every sender with every receiver.
    pub fn pairs(&self, payments: &AutoPay) -> Vec<(&str, &str)> {
        let chosen = |names: &[String]| {
            self.lightning_nodes()
                .map(|n| n.name.as_str())
                .filter(|name| names.is_empty() || names.iter().any(|n| n == name))
                .collect::<Vec<_>>()
        };
        let receivers = chosen(&payments.to);
        chosen(&payments.from)
            .into_iter()
            .flat_map(|from| receivers.iter().map(move |to| (from, *to)))
            .filter(|(from, to)| from != to)
            .collect()
    }

    /// Removes a node. Automatic payments that were only for this node are turned off, instead of
    /// going to the others.
    pub fn remove(&mut self, name: &str) {
        self.nodes.retain(|n| n.name != name);
        let Some(payments) = &mut self.payments else {
            return;
        };
        let mut emptied = false;
        for names in [&mut payments.from, &mut payments.to] {
            let chosen = !names.is_empty();
            names.retain(|n| n != name);
            emptied |= chosen && names.is_empty();
        }
        if emptied
            || self
                .payments
                .as_ref()
                .is_some_and(|p| self.pairs(p).is_empty())
        {
            self.payments = None;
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
        if let Some(payments) = &mut renamed.payments {
            let names = payments.from.iter_mut().chain(&mut payments.to);
            names.filter(|n| *n == from).for_each(|n| *n = to.into());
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

    fn only_on_regtest(&self) -> Error {
        Error::invalid(format!(
            "`{}` runs on Mutinynet, and this only works on regtest",
            self.name
        ))
    }

    /// The network's own bitcoind. Fails on a public chain, where there is none.
    pub fn bitcoind(&self) -> Result<&NodeSpec> {
        if self.chain.is_public() {
            return Err(self.only_on_regtest());
        }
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
            chain: Chain::Regtest,
            mine_every: None,
            payments: None,
            nodes,
        }
    }

    fn payments(from: &[&str], to: &[&str]) -> AutoPay {
        let names = |names: &[&str]| names.iter().map(|&n| n.into()).collect();
        AutoPay {
            every: 5,
            min_sat: 1,
            max_sat: 10,
            from: names(from),
            to: names(to),
        }
    }

    #[test]
    fn payments_go_between_the_chosen_nodes() {
        let mut spec = NetworkSpec::generate("demo", &[(NodeKind::Lnd, 3)]);
        assert_eq!(spec.pairs(&payments(&[], &[])).len(), 6);
        let chosen = payments(&["alice", "bob"], &["bob"]);
        assert_eq!(spec.pairs(&chosen), [("alice", "bob")]);
        for (valid, payments) in [
            (true, chosen.clone()),
            (false, payments(&["bob"], &["bob"])),
            (false, payments(&["dave"], &[])),
            (false, payments(&["bitcoind"], &[])),
            (
                false,
                AutoPay {
                    every: 0,
                    ..payments(&[], &[])
                },
            ),
            (
                false,
                AutoPay {
                    min_sat: 0,
                    ..payments(&[], &[])
                },
            ),
            (
                false,
                AutoPay {
                    min_sat: 11,
                    ..payments(&[], &[])
                },
            ),
            (
                false,
                AutoPay {
                    max_sat: u64::MAX,
                    ..payments(&[], &[])
                },
            ),
        ] {
            assert_eq!(
                spec.validate_payments(&payments).is_ok(),
                valid,
                "{payments:?}"
            );
        }

        spec.payments = Some(chosen);
        spec.rename("alice", "shop").unwrap();
        assert_eq!(spec.payments.as_ref().unwrap().from, ["shop", "bob"]);
        spec.remove("carol");
        assert!(spec.payments.is_some());
        // Nobody is left to be paid, which must not come to mean everybody.
        spec.remove("bob");
        assert_eq!(spec.payments, None);
        spec.validate().unwrap();
    }

    #[test]
    fn toml_round_trips() {
        let mut lnd = NodeSpec::new("alice", NodeKind::Lnd);
        lnd.tor = true;
        lnd.lnc = true;
        lnd.command = Some("\nlnd --x='''a''' \\\n\t--b=\"c\"\n\n".into());
        lnd.args.push("--debuglevel=debug".into());
        lnd.env.insert("A".into(), "b".into());
        let mut spec = spec(vec![NodeSpec::new("bitcoind", NodeKind::Bitcoind), lnd]);
        spec.nodes.push(NodeSpec::new("bob", NodeKind::Cln));
        spec.mine_every = Some(30);
        spec.payments = Some(payments(&["alice"], &[]));
        assert_eq!(
            NetworkSpec::from_toml(&spec.to_toml().unwrap()).unwrap(),
            spec
        );
    }

    #[test]
    fn a_public_chain_has_no_bitcoind_and_no_mining() {
        let counts = [(NodeKind::LdkServer, 2)];
        let spec = NetworkSpec::generate_on(Chain::Mutinynet, "demo", &counts);
        spec.validate().unwrap();
        assert_eq!(spec.nodes.len(), 2);
        assert!(spec.bitcoind().is_err());
        let text = spec.to_toml().unwrap();
        assert!(text.contains(r#"chain = "mutinynet""#), "{text}");
        assert_eq!(NetworkSpec::from_toml(&text).unwrap(), spec);

        for kind in [NodeKind::Bitcoind, NodeKind::Lnd, NodeKind::Cln] {
            let added = spec.clone().add(NodeSpec::new("other", kind));
            assert!(added.is_err(), "{kind:?}");
        }
        let mined = NetworkSpec {
            mine_every: Some(30),
            ..spec
        };
        assert!(mined.validate().is_err());
        let payments = AutoPay {
            every: 5,
            min_sat: 1,
            max_sat: 10,
            from: Vec::new(),
            to: Vec::new(),
        };
        assert!(mined.validate_payments(&payments).is_err());
        let paying = NetworkSpec {
            mine_every: None,
            payments: Some(payments),
            ..mined
        };
        assert!(paying.validate().is_err());
        // Files from before there was a choice stay as they are.
        let text = NetworkSpec::generate("demo", &[]).to_toml().unwrap();
        assert!(!text.contains("chain"), "{text}");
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

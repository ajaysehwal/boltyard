//! Reads networks that Polar exported.
//!
//! Its archive has `export.json`, which describes the network and how it is drawn, and the data of
//! every node under `volumes`. Checked against Polar 4.0.0.
//!
//! Polar's images contain the same programs as the official ones, so their data can be used as it
//! is. Only what Polar sets up differently has to be moved or left out.

use std::collections::{BTreeMap, HashMap};

use boltyard_adapters::ECLAIR_VERSION;
use boltyard_core::{Error, NetworkSpec, NodeKind, NodeSpec, Result, validate_name, validate_tag};
use serde::Deserialize;

use crate::{
    export::next_free,
    import::{ImportNote, ImportSource, NodeData, NoteKind, Plan, note},
    memory::Nodes,
    versions::{self, VersionChange, version_changes},
};

pub(crate) const DESCRIPTION: &str = "export.json";

#[derive(Deserialize)]
struct Export {
    network: Network,
    #[serde(default)]
    chart: Chart,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Network {
    name: String,
    nodes: NodeLists,
    /// In seconds, or zero.
    #[serde(default)]
    auto_mine_mode: u32,
    simulation: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct NodeLists {
    bitcoin: Vec<Node>,
    lightning: Vec<Node>,
    /// Exports from before 2.0 have none.
    #[serde(default)]
    tap: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    name: String,
    implementation: String,
    version: String,
    #[serde(default)]
    docker: Custom,
}

/// What the user chose instead of Polar's own image and command, or empty.
#[derive(Default, Deserialize)]
struct Custom {
    #[serde(default)]
    image: String,
    #[serde(default)]
    command: String,
}

#[derive(Default, Deserialize)]
struct Chart {
    #[serde(default)]
    nodes: HashMap<String, Drawn>,
}

#[derive(Deserialize)]
struct Drawn {
    position: Position,
}

#[derive(Deserialize)]
struct Position {
    x: f64,
    y: f64,
}

/// How an implementation looks in Polar.
struct Implementation {
    kind: NodeKind,
    label: &'static str,
    /// Its folder under `volumes`, and the one with the data inside that of a node.
    folder: &'static str,
    inside: &'static str,
    /// Goes before a version to make it a tag of the official image.
    prefix: &'static str,
    /// The oldest version that runs with the options that Boltyard uses. Every node can open the
    /// data of older ones.
    oldest: &'static str,
    /// A version with a bug, and the release that only fixes it.
    broken: Option<[&'static str; 2]>,
    place: fn(&str) -> Option<String>,
}

const BITCOIND: Implementation = Implementation {
    kind: NodeKind::Bitcoind,
    label: "Bitcoin Core",
    folder: "bitcoind",
    inside: "",
    prefix: "",
    oldest: "27.0",
    broken: None,
    place: |path| match path {
        // It has no name in Polar. Boltyard looks for one with this name to mine and pay with.
        "regtest/wallets/wallet.dat" => Some("regtest/wallets/boltyard/wallet.dat".into()),
        "regtest/wallets/wallet.dat-journal" => {
            Some("regtest/wallets/boltyard/wallet.dat-journal".into())
        }
        // Names the wallets to load, which would no longer include that one.
        "regtest/settings.json" => None,
        "regtest/debug.log" | "regtest/.cookie" | "regtest/.lock" | "regtest/bitcoind.pid" => None,
        _ if path.starts_with("regtest/wallets/boltyard/") => None,
        _ => Some(path.into()),
    },
};

const LND: Implementation = Implementation {
    kind: NodeKind::Lnd,
    label: "LND",
    folder: "lnd",
    inside: "",
    prefix: "v",
    oldest: "0.18.0-beta",
    broken: None,
    place: |path| match path {
        // LND creates new ones, for the names that the node has here.
        "tls.cert" | "tls.key" => None,
        _ if path.starts_with("logs/") => None,
        _ => Some(path.into()),
    },
};

const CLN: Implementation = Implementation {
    kind: NodeKind::Cln,
    label: "Core Lightning",
    folder: "c-lightning",
    inside: "/lightningd",
    prefix: "v",
    oldest: "24.11.1",
    // It cannot spend what was sent to its own addresses.
    broken: Some(["25.12", "25.12.1"]),
    place: |path| match path {
        "debug.log" | "lightningd-regtest.pid" | "regtest/lightning-rpc" => None,
        // Certificates, which Core Lightning creates again.
        _ if path.starts_with("regtest/") && path.ends_with(".pem") => None,
        _ => Some(path.into()),
    },
};

const ECLAIR: Implementation = Implementation {
    kind: NodeKind::Eclair,
    label: "Eclair",
    folder: "eclair",
    inside: "",
    prefix: "",
    oldest: ECLAIR_VERSION,
    broken: None,
    place: |path| match path {
        "node_seed.dat" | "channel_seed.dat" => Some(path.into()),
        _ if path.starts_with("regtest/") => Some(path.into()),
        // Logs and settings.
        _ => None,
    },
};

fn implementation(name: &str) -> Option<&'static Implementation> {
    match name {
        "bitcoind" => Some(&BITCOIND),
        "LND" => Some(&LND),
        "c-lightning" => Some(&CLN),
        "eclair" => Some(&ECLAIR),
        _ => None,
    }
}

fn unsupported(implementation: &str) -> &str {
    match implementation {
        "litd" => "a Lightning Terminal node",
        "tapd" => "a Taproot Assets node",
        "btcd" => "a btcd node",
        other => other,
    }
}

fn numbers(version: &str) -> Vec<u32> {
    let parts = version.split(['.', '-']);
    parts.map_while(|part| part.parse().ok()).collect()
}

/// Makes a name from Polar valid here, where it is also a host name.
fn valid_name(name: &str, otherwise: &str) -> String {
    let lower = name.to_lowercase();
    let words = lower.split(|c: char| !c.is_ascii_alphanumeric());
    let mut valid = words
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    valid.truncate(32);
    let valid = valid.trim_end_matches('-');
    match validate_name(valid) {
        Ok(()) => valid.into(),
        Err(_) => otherwise.into(),
    }
}

/// Plans one node, and tells what is different about it here.
fn convert(
    node: &Node,
    name: String,
    known: &'static Implementation,
    notes: &mut Vec<ImportNote>,
) -> Result<(NodeSpec, NodeData)> {
    let label = known.label;
    let mut version = node.version.as_str();
    if numbers(version) < numbers(known.oldest) {
        notes.push(note(
            NoteKind::Changed,
            format!(
                "{name} moves from {label} {version} to {}, the oldest version that works in \
                 Boltyard.",
                known.oldest
            ),
        ));
        version = known.oldest;
    }
    if let Some([broken, fixed]) = known.broken
        && version == broken
    {
        notes.push(note(
            NoteKind::Changed,
            format!(
                "{name} moves from {label} {broken} to {fixed}, which fixes a bug that kept it \
                 from spending its coins."
            ),
        ));
        version = fixed;
    }
    if !node.docker.image.is_empty() {
        notes.push(note(
            NoteKind::Changed,
            format!(
                "{name} ran the Docker image {} in Polar. Here it runs the usual one of \
                 {label} {version}.",
                node.docker.image
            ),
        ));
    }
    if !node.docker.command.is_empty() {
        notes.push(note(
            NoteKind::LeftOut,
            format!("the start command that {name} had in Polar."),
        ));
    }
    let mut spec = NodeSpec::new(name, known.kind);
    let tag = format!("{}{version}", known.prefix);
    validate_tag(&tag)?;
    spec.version = Some(tag);
    let data = NodeData {
        folder: format!("volumes/{}/{}{}", known.folder, node.name, known.inside),
        owner: [0, 0],
        place: known.place,
    };
    Ok((spec, data))
}

pub(crate) fn plan(text: &str) -> Result<Plan> {
    let Export { network, chart } = serde_json::from_str(text)
        .map_err(|e| Error::invalid(format!("cannot read this export of Polar: {e}")))?;
    let mut notes = Vec::new();
    let mut nodes = Vec::new();
    let mut data = Vec::new();
    let mut renamed = BTreeMap::new();
    let mut positions = BTreeMap::new();
    let mut taken = std::collections::HashSet::new();

    let NodeLists {
        bitcoin,
        lightning,
        tap,
    } = &network.nodes;
    let is_known = |n: &&Node| implementation(&n.implementation).is_some();
    // Polar mines with the first one, so that is the one with money.
    let chain = bitcoin.iter().find(is_known).ok_or_else(|| {
        Error::invalid("this network has no Bitcoin Core node, which Boltyard needs")
    })?;
    for node in std::iter::once(chain).chain(lightning) {
        let Some(known) = implementation(&node.implementation) else {
            continue;
        };
        let name = match known.kind {
            NodeKind::Bitcoind => "bitcoind".into(),
            _ => next_free(&valid_name(&node.name, "node"), &taken),
        };
        taken.insert(name.clone());
        if name != node.name {
            renamed.insert(name.clone(), node.name.clone());
        }
        if let Some(Drawn { position }) = chart.nodes.get(&node.name) {
            positions.insert(name.clone(), [position.x, position.y]);
        }
        let (spec, files) = convert(node, name, known, &mut notes)?;
        nodes.push(spec);
        data.push(files);
    }

    let eclair = nodes.iter().filter(|n| n.kind == NodeKind::Eclair);
    let eclair: Vec<_> = eclair.map(|n| n.name.as_str()).collect();
    if !eclair.is_empty() {
        let names = eclair.join(" and ");
        notes.push(note(
            NoteKind::Changed,
            format!(
                "{names} had on-chain coins in the same wallet as Bitcoin Core in Polar. They stay \
                 there, and so does what comes back from channels opened in Polar. Each Eclair node \
                 starts with a new, empty wallet, and keeps its channels."
            ),
        ));
    }
    let changes = version_changes(&nodes);
    versions::apply(&changes, &mut nodes);
    for VersionChange {
        name,
        kind,
        from,
        to,
    } in changes
    {
        let text = match kind {
            NodeKind::Bitcoind => {
                format!("{name} moves from Bitcoin Core {from} to {to}, for Eclair.")
            }
            _ => format!(
                "{name} moves from LND {from} to {to}, because older versions do not start with \
                 this Bitcoin Core."
            ),
        };
        notes.push(note(NoteKind::Changed, text));
    }

    let others = bitcoin.iter().filter(|n| !std::ptr::eq(*n, chain));
    for node in others {
        notes.push(note(
            NoteKind::LeftOut,
            format!(
                "{} and its wallet. A network in Boltyard has one Bitcoin Core node.",
                node.name
            ),
        ));
    }
    let left_out = |n: &&Node| implementation(&n.implementation).is_none();
    for node in lightning.iter().filter(left_out) {
        notes.push(note(
            NoteKind::LeftOut,
            format!(
                "{}, {}. Others keep their channels to it, but cannot use them.",
                node.name,
                unsupported(&node.implementation)
            ),
        ));
    }
    for node in tap {
        notes.push(note(
            NoteKind::LeftOut,
            format!("{}, {}.", node.name, unsupported(&node.implementation)),
        ));
    }
    if network.simulation.is_some() {
        notes.push(note(NoteKind::LeftOut, "the payment simulation."));
    }

    if nodes.len() > 1 {
        notes.push(note(
            NoteKind::Changed,
            "The nodes keep their keys. Do not run this network in Polar, or a second import of \
             it, at the same time, or their channels can be closed.",
        ));
    }

    let spec = NetworkSpec {
        name: valid_name(&network.name, "polar"),
        mine_every: (network.auto_mine_mode > 0).then_some(network.auto_mine_mode),
        payments: None,
        nodes,
    };
    spec.validate()?;
    Ok(Plan {
        source: ImportSource::Polar,
        created_at: None,
        network: spec,
        renamed,
        seen: Nodes::new(),
        layout: None,
        positions,
        notes,
        data,
    })
}

#[cfg(test)]
mod tests {
    use boltyard_adapters::{ECLAIR_BITCOIND, default_version};
    use serde_json::{Value, json};

    use super::*;

    fn node(name: &str, implementation: &str, version: &str) -> Value {
        let docker = json!({ "image": "", "command": "" });
        json!({ "id": 0, "name": name, "implementation": implementation, "version": version,
                "status": 3, "docker": docker, "ports": { "rest": 8081 } })
    }

    fn export(bitcoin: Vec<Value>, lightning: Vec<Value>, tap: Vec<Value>) -> Value {
        json!({
            "network": {
                "id": 1, "name": "My Shop #1", "description": "", "status": 3,
                "path": "/Users/someone/.polar/networks/1", "autoMineMode": 30,
                "nodes": { "bitcoin": bitcoin, "lightning": lightning, "tap": tap }
            },
            "chart": { "offset": { "x": 0, "y": 0 }, "nodes": {
                "alice": { "id": "alice", "position": { "x": 50, "y": 100.5 } }
            } }
        })
    }

    fn texts(plan: &Plan, kind: NoteKind) -> Vec<&str> {
        let notes = plan.notes.iter().filter(|n| n.kind == kind);
        notes.map(|n| n.text.as_str()).collect()
    }

    #[test]
    fn supported_nodes_come_across_and_the_others_are_named() {
        let export = export(
            vec![
                node("backend1", "bitcoind", "30.0"),
                node("backend2", "bitcoind", "30.0"),
            ],
            vec![
                node("alice", "LND", "0.20.0-beta"),
                node("bob", "c-lightning", "25.12"),
                node("carol", "eclair", "0.13.1"),
                node("dave", "litd", "0.16.0-alpha"),
            ],
            vec![node("alice-tap", "tapd", "0.7.0-alpha")],
        );
        let plan = plan(&export.to_string()).unwrap();
        assert_eq!(plan.network.name, "my-shop-1");
        assert_eq!(plan.network.mine_every, Some(30));
        let nodes = plan.network.nodes.iter();
        let nodes: Vec<_> = nodes
            .map(|n| (n.name.as_str(), n.version.as_deref().unwrap()))
            .collect();
        assert_eq!(
            nodes,
            [
                ("bitcoind", ECLAIR_BITCOIND),
                ("alice", default_version(NodeKind::Lnd)),
                ("bob", "v25.12.1"),
                ("carol", ECLAIR_VERSION)
            ]
        );
        assert_eq!(plan.renamed["bitcoind"], "backend1");
        assert_eq!(plan.positions["alice"], [50.0, 100.5]);
        let folders: Vec<_> = plan.data.iter().map(|d| d.folder.as_str()).collect();
        assert_eq!(
            folders,
            [
                "volumes/bitcoind/backend1",
                "volumes/lnd/alice",
                "volumes/c-lightning/bob/lightningd",
                "volumes/eclair/carol"
            ]
        );
        let left_out = texts(&plan, NoteKind::LeftOut).join("\n");
        for name in ["backend2", "dave", "alice-tap"] {
            assert!(left_out.contains(name), "{left_out}");
        }
        let changed = texts(&plan, NoteKind::Changed);
        let expected = [
            "25.12.1",
            "Eclair 0.13.1",
            "new, empty wallet",
            "Bitcoin Core 30.0",
            "alice moves from LND v0.20.0-beta",
            "keep their keys",
        ];
        assert_eq!(changed.len(), expected.len());
        for (note, part) in changed.iter().zip(expected) {
            assert!(note.contains(part), "{note}");
        }
    }

    #[test]
    fn names_and_versions_are_made_to_fit() {
        let mut custom = node("Alice Shop", "LND", "0.16.4-beta");
        custom["docker"] = json!({ "image": "mine/lnd:1", "command": "lnd --x" });
        let nodes = vec![
            custom,
            node("alice_shop", "LND", "0.19.3-beta"),
            node("bitcoind", "LND", "0.19.3-beta"),
        ];
        let export = export(vec![node("backend1", "bitcoind", "30.0")], nodes, vec![]);
        let plan = plan(&export.to_string()).unwrap();
        let names: Vec<_> = plan.network.nodes.iter().map(|n| &*n.name).collect();
        assert_eq!(
            names,
            ["bitcoind", "alice-shop", "alice-shop-2", "bitcoind-2"]
        );
        assert_eq!(plan.renamed["alice-shop"], "Alice Shop");
        assert_eq!(plan.data[1].folder, "volumes/lnd/Alice Shop");
        let oldest = format!("v{}", LND.oldest);
        assert_eq!(plan.network.nodes[1].version, Some(oldest));
        assert!(plan.network.nodes[1].image.is_none());
        assert_eq!(texts(&plan, NoteKind::Changed).len(), 3, "and keys");
        assert_eq!(texts(&plan, NoteKind::LeftOut).len(), 1, "command");
    }

    #[test]
    fn exports_that_cannot_be_used_are_refused() {
        assert!(plan("{}").is_err());
        let empty = export(vec![], vec![], vec![]).to_string();
        assert!(plan(&empty).is_err(), "no Bitcoin Core");
        let bad = export(vec![node("b", "bitcoind", "30.0@evil")], vec![], vec![]);
        assert!(plan(&bad.to_string()).is_err(), "not a version");
        // Before 2.0 there were no Taproot Assets nodes, and before 0.3 no custom images.
        let mut old = export(vec![node("b", "bitcoind", "27.0")], vec![], vec![]);
        old["network"]["nodes"]
            .as_object_mut()
            .unwrap()
            .remove("tap");
        old["network"]["nodes"]["bitcoin"][0]
            .as_object_mut()
            .unwrap()
            .remove("docker");
        plan(&old.to_string()).unwrap();
    }

    #[test]
    fn the_wallet_with_the_money_becomes_the_miners() {
        let place = |known: &Implementation, path| (known.place)(path);
        let wallet = place(&BITCOIND, "regtest/wallets/wallet.dat");
        assert_eq!(wallet.unwrap(), "regtest/wallets/boltyard/wallet.dat");
        assert_eq!(place(&BITCOIND, "regtest/settings.json"), None);
        let block = "regtest/blocks/blk00000.dat";
        assert_eq!(place(&BITCOIND, block).unwrap(), block);
        assert_eq!(place(&LND, "tls.key"), None);
        assert!(place(&LND, "data/graph/regtest/channel.db").is_some());
        assert_eq!(place(&CLN, "regtest/server.pem"), None);
        assert!(place(&CLN, "regtest/hsm_secret").is_some());
        assert!(place(&ECLAIR, "node_seed.dat").is_some());
        assert!(place(&ECLAIR, "regtest/eclair.sqlite").is_some());
        for path in ["eclair.log", "eclair.conf", "boltyard/wallet"] {
            assert_eq!(place(&ECLAIR, path), None);
        }
    }

    #[test]
    fn versions_are_compared_by_number() {
        assert!(numbers("0.9.3") < numbers("0.18.0-beta"));
        assert!(numbers("25.12") > numbers("25.02.2"));
    }
}

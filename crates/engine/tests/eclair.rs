//! Eclair keeps its coins in Bitcoin Core, so its nodes depend on more than their own data.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test eclair -- --ignored`

use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
    process::Command,
    time::Duration,
};

use boltyard_core::{Channel, ChannelState, NodeKind, NodeSpec, Result};
use boltyard_engine::{Engine, NetworkState, NodeState, NoteKind};
use tokio::time::sleep;
use zip::{ZipWriter, write::SimpleFileOptions};

const FUNDS: u64 = 10_000_000;
const CAPACITY: u64 = 1_000_000;

/// Runs a test on a network of its own. Everything whose name starts with that of the network is
/// removed, whatever the outcome.
async fn with_network(
    name: &str,
    nodes: &[(NodeKind, usize)],
    test: impl AsyncFnOnce(&Engine, &str, &Path) -> Result<()>,
) {
    let network = format!("test-{name}-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let spec = engine.draft(&network, nodes).unwrap();
    engine.create(&spec).unwrap();
    let result = test(&engine, &network, &home).await;
    for network in engine.list().await.unwrap() {
        engine.remove(&network.name).await.unwrap();
    }
    let _ = fs::remove_dir_all(&home);
    result.unwrap();
}

fn node<'a>(state: &'a NetworkState, name: &str) -> &'a NodeState {
    state.nodes.iter().find(|n| n.name == name).unwrap()
}

fn onchain(state: &NetworkState, name: &str) -> u64 {
    node(state, name).balance.onchain_sat
}

/// The only channel of a node.
fn channel<'a>(state: &'a NetworkState, name: &str) -> &'a Channel {
    let [channel] = &node(state, name).channels[..] else {
        panic!("{:?}", node(state, name));
    };
    channel
}

fn pubkey(state: &NetworkState, name: &str) -> String {
    node(state, name).info.as_ref().unwrap().pubkey.clone()
}

async fn pay(engine: &Engine, network: &str, from: &str, to: &str, sats: u64) -> Result<()> {
    let mut tries = 0;
    loop {
        let invoice = engine
            .create_invoice(network, to, sats * 1000, "test")
            .await?;
        // Nodes learn about each other's channels a moment after a start.
        match engine.pay_invoice(network, from, &invoice.bolt11).await {
            Err(_) if tries < 40 => tries += 1,
            result => return result.map(|_| ()),
        }
        sleep(Duration::from_millis(500)).await;
    }
}

/// The state once a node has this much in its only channel.
async fn settled(engine: &Engine, network: &str, name: &str, sats: u64) -> Result<NetworkState> {
    for _ in 0..60 {
        let state = engine.state(network).await?;
        let channel = channel(&state, name);
        if channel.local_msat == sats * 1000 && channel.state == ChannelState::Active {
            return Ok(state);
        }
        sleep(Duration::from_millis(500)).await;
    }
    panic!("{:?}", engine.state(network).await?);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn two_nodes_have_separate_wallets_that_follow_snapshots() {
    let nodes = [(NodeKind::Eclair, 2)];
    with_network("eclair-wallets", &nodes, async |engine, network, _| {
        engine.up(network).await?;
        engine.fund(network, "alice", FUNDS).await?;
        let state = engine.state(network).await?;
        let coins = |state: &NetworkState| ["alice", "bob"].map(|n| onchain(state, n));
        assert_eq!(coins(&state), [FUNDS, 0]);

        engine
            .open_channel(network, "alice", "bob", CAPACITY)
            .await?;
        pay(engine, network, "alice", "bob", 100_000).await?;
        let before = settled(engine, network, "bob", 100_000).await?;
        let outpoint = channel(&before, "alice").funding_outpoint.clone();
        engine.save_snapshot(network, "open", None).await?;

        // Money and channels move on, and then everything goes back.
        engine.fund(network, "bob", FUNDS).await?;
        engine
            .close_channel(network, "alice", outpoint.as_ref().unwrap(), false)
            .await?;
        assert!(onchain(&engine.state(network).await?, "bob") > FUNDS);
        engine.restore_snapshot(network, "open").await?;
        let after = settled(engine, network, "bob", 100_000).await?;
        assert_eq!(coins(&after), coins(&before));
        assert_eq!(channel(&after, "alice").funding_outpoint, outpoint);
        for name in ["alice", "bob"] {
            assert_eq!(pubkey(&after, name), pubkey(&before, name));
        }
        pay(engine, network, "bob", "alice", 40_000).await?;

        // A copy has wallets of its own as well.
        let copy = format!("{network}-copy");
        engine.duplicate(network, &copy).await?;
        // They have the same keys, so only one can run.
        engine.down(network).await?;
        engine.up(&copy).await?;
        let copied = settled(engine, &copy, "bob", 60_000).await?;
        assert_eq!(coins(&copied), coins(&before));
        engine.fund(&copy, "bob", FUNDS).await?;
        engine.down(&copy).await?;
        engine.up(network).await?;
        assert_eq!(coins(&engine.state(network).await?), coins(&before));
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn an_older_bitcoin_core_is_named_before_anything_starts() {
    let nodes = [(NodeKind::Lnd, 1)];
    with_network("eclair-core", &nodes, async |engine, network, _| {
        let version = |v: &str| {
            let mut chain = engine.spec(network)?.node("bitcoind")?.clone();
            chain.version = Some(v.into());
            engine.configure_node(network, chain)
        };
        version("31.3")?;
        engine.up(network).await?;
        engine.fund(network, "alice", FUNDS).await?;
        let eclair = NodeSpec::new("bob", NodeKind::Eclair);
        let refused = engine.add_node(network, eclair.clone()).unwrap_err();
        assert!(refused.to_string().contains("32"), "{refused}");
        assert_eq!(engine.spec(network)?.nodes.len(), 2);

        // Moving Bitcoin Core keeps everything, and works while other nodes run.
        version("32.1")?;
        engine.start_node(network, "bitcoind").await?;
        engine.add_node(network, eclair)?;
        engine.start_node(network, "bob").await?;
        assert_eq!(onchain(&engine.state(network).await?, "alice"), FUNDS);
        engine
            .open_channel(network, "alice", "bob", CAPACITY)
            .await?;
        assert!(version("31.3").is_err(), "it cannot go back with Eclair");
        Ok(())
    })
    .await;
}

/// LND 0.20 does not start with the Bitcoin Core that Eclair needs.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn nodes_that_would_stop_are_updated_with_bitcoin_core() {
    let nodes = [(NodeKind::Lnd, 1)];
    with_network("eclair-lnd", &nodes, async |engine, network, _| {
        let versions = || -> Result<Vec<_>> {
            let nodes = engine.spec(network)?.nodes.into_iter();
            Ok(nodes.map(|n| n.version.unwrap()).collect())
        };
        let old = ["31.3", "v0.20.0-beta"];
        engine.set_node_version(network, "bitcoind", old[0])?;
        engine.set_node_version(network, "alice", old[1])?;
        engine.up(network).await?;
        engine.fund(network, "alice", FUNDS).await?;
        let refused = engine.set_node_version(network, "bitcoind", "32.1");
        assert!(refused.unwrap_err().to_string().contains("alice"));

        // A startup command from before Boltyard had Eclair. Nothing changes if one node cannot follow.
        let eclair = engine.draft_node(NodeKind::Eclair, &["alice".into()])?;
        let mut chain = engine.spec(network)?.node("bitcoind")?.clone();
        let command = engine.default_command(NodeKind::Bitcoind);
        let lines = command.lines().filter(|l| !l.contains("hashblock"));
        chain.command = Some(lines.collect::<Vec<_>>().join("\n"));
        engine.configure_node(network, chain.clone())?;
        let refused = engine.add_node_and_update(network, eclair.clone());
        assert!(refused.unwrap_err().to_string().contains("hashblock"));
        assert_eq!(versions()?, old);

        chain.command = None;
        engine.configure_node(network, chain)?;
        assert!(engine.add_node(network, eclair.clone()).is_err());
        assert_eq!(versions()?, old);
        engine.add_node_and_update(network, eclair.clone())?;
        // Brings the others along, because Bitcoin Core restarts.
        engine.start_node(network, &eclair.name).await?;
        assert_eq!(onchain(&engine.state(network).await?, "alice"), FUNDS);
        engine
            .open_channel(network, "alice", &eclair.name, CAPACITY)
            .await?;
        Ok(())
    })
    .await;
}

fn docker(args: &[&str]) {
    let done = Command::new("docker").args(args).output().unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
}

fn add(zip: &mut ZipWriter<File>, folder: &Path, root: &Path) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.strip_prefix(root).unwrap().to_str().unwrap();
        let options = SimpleFileOptions::default();
        if path.is_dir() {
            add(zip, &path, root);
        } else if path.is_file() {
            zip.start_file(name, options).unwrap();
            io::copy(&mut File::open(&path).unwrap(), zip).unwrap();
        }
    }
}

/// Lays the data of nodes out as Polar does, where Eclair uses the wallet that Bitcoin Core mines to.
/// The data is not written by the versions that Polar has.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn nodes_from_polar_keep_their_channels() {
    let nodes = [(NodeKind::Eclair, 1), (NodeKind::Lnd, 1)];
    with_network("eclair-polar", &nodes, async |engine, network, home| {
        let spec = engine.spec(network)?;
        let name = |kind| {
            let node = spec.nodes.iter().find(|n| n.kind == kind).unwrap();
            node.name.clone()
        };
        let (eclair, lnd) = (name(NodeKind::Eclair), name(NodeKind::Lnd));
        engine.up(network).await?;
        engine.fund(network, &eclair, FUNDS).await?;
        engine
            .open_channel(network, &eclair, &lnd, CAPACITY)
            .await?;
        pay(engine, network, &eclair, &lnd, 200_000).await?;
        let before = settled(engine, network, &eclair, 800_000).await?;
        engine.down(network).await?;

        let polar = home.join("polar");
        for (node, inside, folder) in [
            ("bitcoind", "/home/bitcoin/.bitcoin", "bitcoind/backend1"),
            (&*eclair, "/data", "eclair/shop"),
            (&*lnd, "/root/.lnd", "lnd/client"),
        ] {
            let folder = polar.join("volumes").join(folder);
            fs::create_dir_all(&folder).unwrap();
            let from = format!("boltyard-{network}--{node}:{inside}/.");
            docker(&["cp", &from, folder.to_str().unwrap()]);
        }
        let wallets = polar.join("volumes/bitcoind/backend1/regtest/wallets");
        fs::rename(
            wallets.join("boltyard/wallet.dat"),
            wallets.join("wallet.dat"),
        )
        .unwrap();
        let node = |name: &str, implementation: &str, version: &str| {
            serde_json::json!({ "name": name, "implementation": implementation, "version": version })
        };
        let description = serde_json::json!({ "network": { "name": format!("{network}-came"),
            "nodes": { "bitcoin": [node("backend1", "bitcoind", "30.0")],
                "lightning": [node("shop", "eclair", "0.13.1"), node("client", "LND", "0.20.0-beta")]
            } } });
        let path = home.join("network.polar.zip");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        zip.start_file("export.json", SimpleFileOptions::default())
            .unwrap();
        // The LND of this test is newer than any of Polar, and nodes cannot go back.
        let version = spec.node(&lnd)?.version.clone().unwrap();
        let text = description.to_string();
        let text = text.replace("0.20.0-beta", version.trim_start_matches('v'));
        zip.write_all(text.as_bytes()).unwrap();
        add(&mut zip, &polar, &polar);
        zip.finish().unwrap();

        let plan = engine.plan_import(&path).await?;
        assert!(plan.notes.iter().all(|n| n.kind != NoteKind::LeftOut));
        let imported = engine.import(&path, None).await?.name;
        engine.up(&imported).await?;
        let after = settled(engine, &imported, "shop", 800_000).await?;
        assert_eq!(pubkey(&after, "shop"), pubkey(&before, &eclair));
        assert_eq!(onchain(&after, "shop"), 0, "a wallet of its own");
        pay(engine, &imported, "client", "shop", 50_000).await?;
        engine.fund(&imported, "shop", FUNDS).await?;
        engine
            .open_channel(&imported, "shop", "client", CAPACITY)
            .await?;
        Ok(())
    })
    .await;
}

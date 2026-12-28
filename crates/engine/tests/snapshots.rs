//! A snapshot brings a whole network back, as often as needed, or changes nothing at all.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test snapshots -- --ignored`

use std::{collections::BTreeMap, fs, path::Path, process::Command, time::Duration};

use boltyard_core::{ChannelState, NodeKind, NodeSpec, Result};
use boltyard_engine::{Engine, NetworkState, NodeStatus};
use tokio::time::sleep;

/// Runs a test on a network of its own, which is removed whatever the outcome.
async fn with_network(
    name: &str,
    nodes: &[(NodeKind, usize)],
    test: impl AsyncFnOnce(&Engine, &str, &Path) -> Result<()>,
) {
    let network = format!("test-{name}-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    engine
        .create(&engine.draft(&network, nodes).unwrap())
        .unwrap();
    let result = test(&engine, &network, &home).await;
    let removed = engine.remove(&network).await;
    let snapshots_left = home.join("snapshots").join(&network).exists();
    let _ = fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
    assert_eq!(volumes(&network), [""; 0], "deleting must leave nothing");
    assert!(!snapshots_left);
}

fn docker(args: &[&str]) -> String {
    let done = Command::new("docker").args(args).output().unwrap();
    assert!(done.status.success(), "{done:?}");
    String::from_utf8(done.stdout).unwrap()
}

fn volumes(network: &str) -> Vec<String> {
    let filter = format!("label=dev.boltyard.network={network}");
    let names = docker(&["volume", "ls", "-q", "--filter", &filter]);
    names.lines().map(String::from).collect()
}

/// Public key, Lightning balance, and the outpoint, local balance and usability of each channel.
type Essence = (String, u64, Vec<(String, u64, bool)>);

/// What has to be the same after a restore, by node.
fn essence(state: &NetworkState) -> BTreeMap<String, Essence> {
    let nodes = state.nodes.iter().filter(|n| n.kind.is_lightning());
    nodes
        .map(|n| {
            let mut channels: Vec<_> = n
                .channels
                .iter()
                .map(|c| {
                    let active = c.state == ChannelState::Active;
                    (c.funding_outpoint.clone().unwrap(), c.local_msat, active)
                })
                .collect();
            channels.sort();
            let pubkey = n.info.as_ref().unwrap().pubkey.clone();
            (n.name.clone(), (pubkey, n.balance.lightning_sat, channels))
        })
        .collect()
}

fn ports(state: &NetworkState) -> Vec<(String, BTreeMap<u16, u16>)> {
    let ports = |n: &boltyard_engine::NodeState| (n.name.clone(), n.ports.clone());
    state.nodes.iter().map(ports).collect()
}

fn height(state: &NetworkState) -> u32 {
    let heights = state.nodes.iter().filter_map(|n| n.block_height);
    heights.max().unwrap()
}

/// Nodes learn about each other's channels a moment after a start, so the first try can fail.
async fn pay(engine: &Engine, network: &str, from: &str, to: &str, sats: u64) -> Result<()> {
    let invoice = engine
        .create_invoice(network, to, sats * 1000, "test")
        .await?;
    let mut tries = 0;
    loop {
        match engine.pay_invoice(network, from, &invoice.bolt11).await {
            Err(_) if tries < 20 => tries += 1,
            result => return result.map(|_| ()),
        }
        sleep(Duration::from_millis(500)).await;
    }
}

/// Whether no LND node has a payment in its channels. While it does, it keeps back a higher fee, so
/// its balance is a little lower than it will be.
fn is_idle(network: &str, state: &NetworkState) -> bool {
    let is_lnd = |kind| matches!(kind, NodeKind::Lnd | NodeKind::Litd);
    let mut nodes = state.nodes.iter().filter(|n| is_lnd(n.kind));
    nodes.all(|n| {
        let container = format!("boltyard-{network}--{}", n.name);
        let command = ["lncli", "--network=regtest", "listchannels"];
        let listed = docker(&[&["exec", &container], &command[..]].concat());
        let listed: serde_json::Value = serde_json::from_str(&listed).unwrap();
        let mut channels = listed["channels"].as_array().unwrap().iter();
        channels.all(|c| c["pending_htlcs"].as_array().unwrap().is_empty())
    })
}

/// The state once bob has received a payment. The sender is told first, and the channel changes later.
async fn settled(engine: &Engine, network: &str, sats: u64) -> Result<NetworkState> {
    for _ in 0..40 {
        let state = engine.state(network).await?;
        let nodes = essence(&state);
        let done = |n: &Essence| n.2.iter().map(|c| c.1).sum::<u64>() / 1000 == n.1;
        if nodes["bob"].1 == sats && nodes.values().all(done) && is_idle(network, &state) {
            // Asked again, because the balances above can be from just before.
            return engine.state(network).await;
        }
        sleep(Duration::from_millis(250)).await;
    }
    panic!("the payment never settled");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_network_can_go_back_again_and_again() {
    let nodes = [(NodeKind::Lnd, 1), (NodeKind::Cln, 1)];
    with_network("restore", &nodes, async |engine, network, home| {
        engine.up(network).await?;
        engine.fund(network, "alice", 10_000_000).await?;
        engine
            .open_channel(network, "alice", "bob", 1_000_000)
            .await?;
        pay(engine, network, "alice", "bob", 100_000).await?;
        let before = settled(engine, network, 100_000).await?;

        let snapshot = engine
            .save_snapshot(network, "funded", Some("mine".into()))
            .await?;
        assert!(snapshot.size_bytes > 1_000_000, "{snapshot:?}");
        assert_eq!(engine.snapshots(network)?, [snapshot]);
        assert!(engine.save_snapshot(network, "funded", None).await.is_err());
        let after = engine.state(network).await?;
        assert_eq!(essence(&after), essence(&before), "saving changes nothing");
        assert_eq!(ports(&after), ports(&before));

        // First money and nodes change, then the channel is gone altogether.
        pay(engine, network, "alice", "bob", 250_000).await?;
        engine.add_node(network, NodeSpec::new("carol", NodeKind::Lnd))?;
        engine.start_node(network, "carol").await?;
        let kept = engine.save_keys(network, "alice").await?;
        let gone = engine.save_keys(network, "carol").await?;
        let layout = engine.restore_snapshot(network, "funded").await?;
        assert!(kept.exists() && !gone.exists(), "carol is gone, alice not");
        assert_eq!(layout.as_deref(), Some("mine"));
        let first = engine.state(network).await?;
        assert_eq!(essence(&first), essence(&before));
        assert_eq!(ports(&first), ports(&before), "saved addresses stay valid");
        assert_eq!(volumes(network).len(), 6, "{:?}", volumes(network));

        let outpoint = &essence(&first)["alice"].2[0].0;
        engine
            .close_channel(network, "alice", outpoint, false)
            .await?;
        engine.mine(network, 20).await?;
        engine.restore_snapshot(network, "funded").await?;
        let second = engine.state(network).await?;
        assert_eq!(essence(&second), essence(&before));
        // Every start adds a block.
        assert!(height(&second) <= height(&before) + 1);
        pay(engine, network, "alice", "bob", 50_000).await?;
        pay(engine, network, "bob", "alice", 50_000).await?;

        // A stopped network stays stopped, and shows the state it went back to.
        pay(engine, network, "alice", "bob", 10_000).await?;
        engine.state(network).await?;
        engine.down(network).await?;
        engine.restore_snapshot(network, "funded").await?;
        let fresh = Engine::new(home).await?;
        let state = fresh.state(network).await?;
        assert!(state.nodes.iter().all(|n| n.status == NodeStatus::Stopped));
        let sats = |s: &NetworkState| essence(s)["bob"].1;
        assert_eq!(sats(&state), sats(&before));
        fresh.up(network).await?;
        assert_eq!(ports(&fresh.state(network).await?), ports(&before));
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_failed_restore_changes_nothing() {
    let nodes = [(NodeKind::Lnd, 1)];
    with_network("damaged", &nodes, async |engine, network, _| {
        engine.up(network).await?;
        engine.save_snapshot(network, "one", None).await?;
        engine.rename_snapshot(network, "one", "damaged").await?;
        engine.fund(network, "alice", 1_000_000).await?;
        let (before, spec) = (engine.state(network).await?, engine.spec(network)?);

        let all = volumes(network);
        let part = all
            .iter()
            .find(|v| v.contains("snapshot") && v.ends_with("alice"));
        docker(&["volume", "rm", part.unwrap()]);
        let error = engine.restore_snapshot(network, "damaged").await;
        assert!(error.unwrap_err().to_string().contains("missing"));

        let after = engine.state(network).await?;
        assert_eq!(engine.spec(network)?, spec);
        assert_eq!(after.nodes[1].status, NodeStatus::Running);
        assert_eq!(after.nodes[1].balance, before.nodes[1].balance);
        assert_eq!(height(&after), height(&before), "it kept running");
        assert_eq!(volumes(network).len(), all.len() - 1);

        engine.remove_snapshot(network, "damaged").await?;
        assert_eq!(engine.snapshots(network)?, []);
        assert_eq!(volumes(network).len(), 2);
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_node_comes_back_with_its_old_name_and_settings() {
    let nodes = [(NodeKind::Lnd, 1)];
    with_network("settings", &nodes, async |engine, network, _| {
        engine.up(network).await?;
        // One that never started has nothing to copy, which must not matter.
        engine.add_node(network, NodeSpec::new("bob", NodeKind::Lnd))?;
        let pubkey = |s: NetworkState| s.nodes[1].info.clone().unwrap().pubkey;
        let before = pubkey(engine.state(network).await?);
        engine.save_snapshot(network, "start", None).await?;
        let state = engine.state(network).await?;
        assert_eq!(state.nodes[2].status, NodeStatus::Stopped);

        engine.rename_node(network, "alice", "shop").await?;
        let mut shop = engine.spec(network)?.node("shop")?.clone();
        shop.args.push("--debuglevel=debug".into());
        engine.configure_node(network, shop)?;
        engine.remove_node(network, "bob").await?;
        engine.restore_snapshot(network, "start").await?;

        let spec = engine.spec(network)?;
        let names: Vec<_> = spec.nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["bitcoind", "alice", "bob"]);
        assert!(spec.node("alice")?.args.is_empty());
        engine.up(network).await?;
        assert_eq!(pubkey(engine.state(network).await?), before);
        Ok(())
    })
    .await;
}

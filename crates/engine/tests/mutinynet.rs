//! Runs nodes on the public Mutinynet, so it needs the internet and its servers.
//!
//! Without coins, because those have to come from its faucet by hand.

use std::time::{Duration, Instant};

use boltyard_core::{Chain, NodeKind, NodeSpec, Result};
use boltyard_engine::Engine;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker and mutinynet.com"]
async fn ldk_servers_run_on_mutinynet() {
    let home = std::env::temp_dir().join(format!("boltyard-mutinynet-{}", std::process::id()));
    let engine = Engine::new(&home).await.unwrap();
    let network = format!("test-mutinynet-{}", std::process::id());
    let result = check(&engine, &network).await;
    let removed = engine.remove(&network).await;
    std::fs::remove_dir_all(&home).unwrap();
    result.unwrap();
    removed.unwrap();
}

/// Returns problems as errors rather than panicking, so that the network is always removed.
macro_rules! ensure {
    ($condition:expr, $($text:tt)*) => {
        if !$condition {
            return Err(boltyard_core::Error::invalid(format!($($text)*)));
        }
    };
}

async fn check(engine: &Engine, network: &str) -> Result<()> {
    let nodes = [(NodeKind::LdkServer, 2)];
    let spec = engine.draft(network, Chain::Mutinynet, &nodes)?;
    engine.create(&spec)?;
    let started = Instant::now();
    engine.up(network).await?;
    println!("up after {:?}", started.elapsed());

    let state = engine.state(network).await?;
    ensure!(state.chain == Chain::Mutinynet, "{state:?}");
    ensure!(state.nodes.len() == 2, "{state:?}");
    for node in &state.nodes {
        // Far above anything that a chain of its own could have reached.
        ensure!(node.block_height > Some(3_000_000), "{node:?}");
    }

    let address = engine.new_address(network, "alice").await?;
    ensure!(address.starts_with("tb1"), "{address}");
    let alice = engine.seed_phrase(network, "alice").await?;
    let bob = engine.seed_phrase(network, "bob").await?;
    ensure!(alice.split_whitespace().count() == 24, "not 24 words");
    ensure!(alice != bob, "both nodes have the same seed");

    // What needs a chain of its own is refused, and says why.
    let refused = [
        engine.mine(network, 1).await.map(drop),
        engine.fund(network, "alice", 1000).await,
        engine.set_auto_mine(network, Some(30)),
        engine.save_snapshot(network, "one", None).await.map(drop),
        engine.duplicate(network, "test-mutinynet-copy").await,
        engine.add_node(network, NodeSpec::new("carol", NodeKind::Lnd)),
    ];
    for (i, result) in refused.into_iter().enumerate() {
        let error = result.err().map(|e| e.to_string()).unwrap_or_default();
        ensure!(error.contains("Mutinynet"), "{i}: {error:?}");
    }
    // Without coins there is nothing to open a channel with.
    let opened = engine.open_channel(network, "alice", "bob", 100_000).await;
    println!("opening without coins: {:?}", opened.as_ref().err());
    ensure!(opened.is_err(), "{opened:?}");
    let opened = engine
        .open_channel(network, "alice", "nobody", 100_000)
        .await;
    ensure!(opened.is_err(), "{opened:?}");

    // The view does not wait for a node that does not answer. This address is never in use.
    let nobody =
        "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798@192.0.2.1:9735";
    let slow = async {
        let started = Instant::now();
        let result = engine.open_channel(network, "alice", nobody, 100_000).await;
        (result, started.elapsed())
    };
    let look = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let started = Instant::now();
        engine.state(network).await.map(|_| started.elapsed())
    };
    let ((slow, waited), looked) = tokio::join!(slow, look);
    let looked = looked?;
    println!("no answer after {waited:?}, and the state took {looked:?}");
    ensure!(slow.is_err(), "{slow:?}");
    ensure!(looked < Duration::from_secs(3), "{looked:?}");

    let pubkey = |state: &boltyard_engine::NetworkState| {
        let info = state.nodes[0].info.as_ref();
        info.map(|i| i.pubkey.clone())
    };
    engine.restart_node(network, "alice").await?;
    let after = engine.state(network).await?;
    ensure!(pubkey(&after) == pubkey(&state), "alice has another key");
    ensure!(
        engine.seed_phrase(network, "alice").await? == alice,
        "alice has another seed"
    );
    engine.down(network).await
}

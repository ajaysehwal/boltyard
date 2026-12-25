//! Blocks that arrive at any moment must not disturb anything else.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test automine -- --ignored`

use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use boltyard_core::{NetworkSpec, NodeKind, Result};
use boltyard_engine::Engine;
use tokio::time::{Instant, sleep};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn blocks_are_mined_while_the_network_runs() {
    let network = format!("test-automine-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Arc::new(Engine::new(&home).await.expect("Docker must be running"));
    let spec = NetworkSpec::generate(&network, &[(NodeKind::Lnd, 1), (NodeKind::Cln, 1)]);
    engine.create(&spec).unwrap();
    let miner = engine.clone();
    let miner = tokio::spawn(async move { miner.auto_mine().await });
    let result = run(&engine, &home, &network).await;
    let removed = engine.remove(&network).await;
    engine.shutdown().await.unwrap();
    // Ends by itself on shutdown.
    miner.await.unwrap();
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

async fn run(engine: &Engine, home: &std::path::Path, network: &str) -> Result<()> {
    // Saved before the start, so blocks also come while the nodes are starting.
    engine.set_auto_mine(network, Some(1))?;
    assert!(engine.set_auto_mine(network, Some(0)).is_err());
    engine.up(network).await?;
    assert_eq!(engine.state(network).await?.mine_every, Some(1));
    wait_for_blocks(engine, network, 2).await?;

    // The time that clients count down to, known at once and the same until the block comes.
    engine.set_auto_mine(network, Some(60))?;
    let left = (next_block(engine, network).await? - now()).as_secs();
    assert!((55..=60).contains(&left), "{left} s left");
    let next = next_block(engine, network).await?;
    sleep(Duration::from_secs(3)).await;
    let later = next_block(engine, network).await?;
    assert!(later.abs_diff(next) <= Duration::from_millis(100));
    engine.set_auto_mine(network, Some(1))?;

    // Both wait for a transaction, which can be in a block before they see it.
    for (from, to) in [("alice", "bob"), ("bob", "alice")] {
        engine.fund(network, from, 10_000_000).await?;
        for _ in 0..3 {
            let channel = engine.open_channel(network, from, to, 1_000_000).await?;
            let outpoint = channel.funding_outpoint.unwrap();
            engine
                .close_channel(network, from, &outpoint, false)
                .await?;
        }
    }

    // A snapshot stops the nodes for a moment, and the blocks go on afterwards.
    engine.save_snapshot(network, "mined", None).await?;
    wait_for_blocks(engine, network, 2).await?;
    engine.down(network).await?;
    sleep(Duration::from_secs(3)).await;
    engine.up(network).await?;
    wait_for_blocks(engine, network, 2).await?;

    // Another client, such as the command line, shares only the files.
    let other = Engine::new(home).await?;
    other.set_auto_mine(network, None)?;
    sleep(Duration::from_secs(7)).await;
    let before = height(engine, network).await?;
    sleep(Duration::from_secs(3)).await;
    assert_eq!(height(engine, network).await?, before);
    assert_eq!(engine.state(network).await?.next_block_at, None);
    Ok(())
}

fn now() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap()
}

async fn next_block(engine: &Engine, network: &str) -> Result<Duration> {
    let at = engine.state(network).await?.next_block_at;
    Ok(Duration::from_millis(
        at.expect("a time for the next block"),
    ))
}

async fn height(engine: &Engine, network: &str) -> Result<u32> {
    let state = engine.state(network).await?;
    Ok(state.nodes[0].block_height.unwrap_or_default())
}

async fn wait_for_blocks(engine: &Engine, network: &str, blocks: u32) -> Result<()> {
    let goal = height(engine, network).await? + blocks;
    let deadline = Instant::now() + Duration::from_secs(20);
    while height(engine, network).await? < goal {
        assert!(Instant::now() < deadline, "no blocks are mined");
        sleep(Duration::from_millis(200)).await;
    }
    Ok(())
}

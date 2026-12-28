//! Live statistics, checked against real nodes.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test statistics -- --ignored`

use std::{process::Command, sync::Arc, time::Duration};

use boltyard_core::{NetworkSpec, NodeKind, NodeSpec, Result};
use boltyard_engine::{Engine, NodeStatistics, Statistics};
use tokio::time::sleep;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn counts_payments_and_what_nodes_use() {
    let network = format!("test-statistics-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Arc::new(Engine::new(&home).await.expect("Docker must be running"));
    engine
        .create(&NetworkSpec {
            name: network.clone(),
            chain: boltyard_core::Chain::Regtest,
            mine_every: None,
            payments: None,
            nodes: vec![
                NodeSpec::new("bitcoind", NodeKind::Bitcoind),
                NodeSpec::new("alice", NodeKind::Lnd),
                NodeSpec::new("bob", NodeKind::Lnd),
                NodeSpec::new("carol", NodeKind::Cln),
            ],
        })
        .unwrap();
    let watcher = engine.clone();
    let watcher = tokio::spawn(async move { watcher.watch_statistics().await });
    let result = run(&engine, &network).await;
    let removed = engine.remove(&network).await;
    assert!(engine.statistics(&network).is_err());
    engine.shutdown().await.unwrap();
    // Ends by itself on shutdown.
    watcher.await.unwrap();
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

/// alice (LND) - carol (Core Lightning) - bob (LND)
async fn run(engine: &Engine, network: &str) -> Result<()> {
    // Watching can start before the network does.
    let stopped = wait_for(engine, network, |_| true).await?;
    assert!(stopped.nodes.iter().all(|n| n.memory_bytes.is_none()));
    engine.up(network).await?;
    let used = |n: &NodeStatistics| n.cpu_percent.is_some() && n.memory_bytes > Some(10_000_000);
    wait_for(engine, network, |s| s.nodes.iter().all(used)).await?;

    engine.fund(network, "alice", 10_000_000).await?;
    engine.fund(network, "carol", 10_000_000).await?;
    let channel = async |from, to| engine.open_channel(network, from, to, 1_000_000).await;
    channel("alice", "carol").await?;
    channel("carol", "bob").await?;
    pay(engine, network, "alice", "carol", 300_000).await?;
    // Until every node knows about every channel.
    while pay(engine, network, "alice", "bob", 200_000).await.is_err() {
        sleep(Duration::from_secs(1)).await;
    }
    sleep(Duration::from_secs(5)).await;

    // What happened before does not count, and neither does the same payment twice.
    engine.reset_statistics(network);
    let fresh = wait_for(engine, network, |_| true).await?;
    assert_eq!((fresh.paid, fresh.failed), (0, 0), "{fresh:?}");
    pay(engine, network, "alice", "bob", 10_000).await?;
    pay(engine, network, "bob", "alice", 5_000).await?;
    pay(engine, network, "carol", "alice", 5_000).await?;
    // The way other software pays, without Boltyard.
    let invoice = engine
        .create_invoice(network, "carol", 7_000_000, "")
        .await?;
    let container = format!("boltyard-{network}--alice");
    let paid = Command::new("docker")
        .args(["exec", &container, "lncli", "--network=regtest"])
        .args(["payinvoice", "--force", &invoice.bolt11])
        .output()
        .expect("docker must be installed");
    assert!(paid.status.success(), "{paid:?}");
    assert!(
        pay(engine, network, "alice", "bob", 5_000_000)
            .await
            .is_err()
    );

    let done = |s: &Statistics| s.paid >= 4 && s.failed >= 1 && node(s, "carol").routed >= 2;
    let numbers = wait_for(engine, network, done).await?;
    sleep(Duration::from_secs(5)).await;
    let later = engine.statistics(network)?.unwrap();
    assert_eq!((later.paid, later.failed), (4, 1), "{numbers:?} {later:?}");
    assert_eq!(later.amount_msat, 27_000_000);
    assert!(!later.missed);
    let counts = |name| {
        let n = node(&later, name);
        (n.sent, n.failed, n.received, n.routed)
    };
    assert_eq!(counts("alice"), (2, 1, 2, 0));
    assert_eq!(counts("bob"), (1, 0, 1, 0));
    assert_eq!(counts("carol"), (1, 0, 1, 2));
    // Carol is the only one in the middle, so she earned everything that was paid.
    assert!(later.fee_msat > 0);
    assert_eq!(node(&later, "carol").earned_msat, later.fee_msat);
    let sum = |of: fn(&boltyard_engine::PaymentCount) -> u32| -> u32 {
        later.history.iter().map(of).sum()
    };
    assert_eq!((sum(|c| c.paid), sum(|c| c.failed)), (4, 1));

    // The numbers of a node survive a new name and a restart, and so do those of the network.
    engine.rename_node(network, "carol", "dave").await?;
    engine.start_node(network, "dave").await?;
    let again = wait_for(engine, network, |s| node(s, "dave").memory_bytes.is_some()).await?;
    assert_eq!(node(&again, "dave").routed, 2);
    engine.down(network).await?;
    engine.up(network).await?;
    sleep(Duration::from_secs(5)).await;
    let after = engine.statistics(network)?.unwrap();
    assert_eq!((after.paid, after.failed, after.missed), (4, 1, false));
    Ok(())
}

/// LDK Server says less than others, so the receiver has to be found another way.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn ldk_server_payments_are_listed_and_counted() {
    let network = format!("test-ldk-payments-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Arc::new(Engine::new(&home).await.expect("Docker must be running"));
    let nodes = [(NodeKind::LdkServer, 2)];
    let chain = boltyard_core::Chain::Regtest;
    let spec = engine.draft(&network, chain, &nodes).unwrap();
    engine.create(&spec).unwrap();
    let watcher = engine.clone();
    let watcher = tokio::spawn(async move { watcher.watch_statistics().await });
    let result = run_ldk(&engine, &network).await;
    let removed = engine.remove(&network).await;
    engine.shutdown().await.unwrap();
    watcher.await.unwrap();
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

async fn run_ldk(engine: &Engine, network: &str) -> Result<()> {
    engine.up(network).await?;
    engine.fund(network, "alice", 10_000_000).await?;
    let opened = engine
        .open_channel(network, "alice", "bob", 1_000_000)
        .await?;
    wait_for(engine, network, |_| true).await?;
    pay(engine, network, "alice", "bob", 100_000).await?;
    pay(engine, network, "alice", "bob", 50_000).await?;
    pay(engine, network, "bob", "alice", 20_000).await?;
    let too_much = pay(engine, network, "bob", "alice", 900_000).await;
    assert!(too_much.is_err());

    let numbers = wait_for(engine, network, |s| s.paid >= 3).await?;
    assert_eq!((numbers.paid, numbers.amount_msat), (3, 170_000_000));
    let counts = |name| (node(&numbers, name).sent, node(&numbers, name).received);
    assert_eq!((counts("alice"), counts("bob")), ((2, 1), (1, 2)));

    let payments = engine.payments(network).await?;
    let mut paid: Vec<_> = payments
        .iter()
        .filter(|p| p.failure.is_none())
        .map(|p| (&*p.from, &*p.to, p.amount_msat))
        .collect();
    paid.sort_unstable();
    let expected = [
        ("alice", "bob", 50_000_000),
        ("alice", "bob", 100_000_000),
        ("bob", "alice", 20_000_000),
    ];
    assert_eq!(paid, expected);

    // LDK refuses this for a moment after a payment.
    let outpoint = opened.funding_outpoint.unwrap();
    pay(engine, network, "alice", "bob", 1_000).await?;
    engine
        .close_channel(network, "alice", &outpoint, false)
        .await
}

async fn pay(engine: &Engine, network: &str, from: &str, to: &str, sat: u64) -> Result<()> {
    let invoice = engine.create_invoice(network, to, sat * 1000, "").await?;
    engine.pay_invoice(network, from, &invoice.bolt11).await?;
    Ok(())
}

fn node<'a>(statistics: &'a Statistics, name: &str) -> &'a NodeStatistics {
    statistics.nodes.iter().find(|n| n.name == name).unwrap()
}

async fn wait_for(
    engine: &Engine,
    network: &str,
    done: impl Fn(&Statistics) -> bool,
) -> Result<Statistics> {
    let mut latest = None;
    for _ in 0..240 {
        latest = engine.statistics(network)?;
        if let Some(numbers) = latest.as_ref().filter(|s| done(s)) {
            return Ok(numbers.clone());
        }
        sleep(Duration::from_millis(250)).await;
    }
    panic!("still {latest:?}");
}

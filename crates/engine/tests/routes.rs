//! Payments must be traced through nodes of every implementation, whoever sends them.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test routes -- --ignored`

use std::time::Duration;

use boltyard_core::{Error, NetworkSpec, NodeKind, NodeSpec, Result};
use boltyard_engine::{Engine, Route};

/// Each has a channel to the next.
const NODES: [(&str, NodeKind); 4] = [
    ("alice", NodeKind::Lnd),
    ("bob", NodeKind::Lnd),
    ("carol", NodeKind::Cln),
    ("dave", NodeKind::Cln),
];

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn payments_are_traced_through_every_implementation() {
    let network = format!("test-routes-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let mut nodes = vec![NodeSpec::new("bitcoind", NodeKind::Bitcoind)];
    nodes.extend(NODES.map(|(name, kind)| NodeSpec::new(name, kind)));
    let name = network.clone();
    engine
        .create(&NetworkSpec {
            name,
            mine_every: None,
            nodes,
        })
        .unwrap();

    let result = run(&engine, &network).await;
    let removed = engine.remove(&network).await;
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

async fn run(engine: &Engine, network: &str) -> Result<()> {
    engine.up(network).await?;
    assert_eq!(engine.payments(network).await?, []);
    let names = NODES.map(|(name, _)| name);
    for pair in names.windows(2) {
        engine.fund(network, pair[0], 10_000_000).await?;
        engine
            .open_channel(network, pair[0], pair[1], 1_000_000)
            .await?;
    }

    pay(engine, network, &names, 200_000_000).await?;
    let mut back = names;
    back.reverse();
    pay(engine, network, &back, 50_000_000).await?;
    pay(engine, network, &["carol", "dave"], 1_000_000).await?;

    // It is still known after a restart, and a stopped node only hides what it did itself.
    engine.down(network).await?;
    assert_eq!(engine.payments(network).await?, []);
    engine.up(network).await?;
    let payments = engine.payments(network).await?;
    assert_eq!(payments.len(), 3);
    assert!(payments.iter().all(|p| p.complete), "{payments:?}");
    Ok(())
}

/// Pays along the only way there is, and waits until every node has reported its part.
async fn pay(engine: &Engine, network: &str, way: &[&str], amount_msat: u64) -> Result<()> {
    let (from, to) = (way[0], way[way.len() - 1]);
    let mut attempts = 0;
    let payment = loop {
        let invoice = engine
            .create_invoice(network, to, amount_msat, "route")
            .await?;
        match engine.pay_invoice(network, from, &invoice.bolt11).await {
            // The sender has not heard of every channel yet.
            Err(Error::Node { .. }) if attempts < 30 => attempts += 1,
            result => break result?,
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };

    let mut found: Option<Route> = None;
    for _ in 0..60 {
        let payments = engine.payments(network).await?;
        found = payments
            .into_iter()
            .find(|p| p.payment_hash == payment.payment_hash);
        if found.as_ref().is_some_and(|p| p.complete) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let route = found.expect("the payment is listed");
    assert!(route.complete, "{route:?}");
    assert_eq!((&*route.from, &*route.to), (from, to));
    assert_eq!(
        (route.amount_msat, route.fee_msat),
        (amount_msat, payment.fee_msat)
    );
    let [path] = &route.paths[..] else {
        panic!("one way, so one path: {route:?}");
    };
    let mut nodes = vec![path[0].from.as_str()];
    nodes.extend(path.iter().map(|h| h.to.as_str()));
    assert_eq!(nodes, way);
    assert_eq!(path[0].amount_msat, amount_msat + payment.fee_msat);
    assert_eq!(path[path.len() - 1].amount_msat, amount_msat);
    Ok(())
}

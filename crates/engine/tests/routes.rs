//! Payments must be traced through nodes of every implementation, whoever sends them, and those that
//! fail must say where and why.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test routes -- --ignored`

use std::time::{Duration, Instant};

use boltyard_core::{Error, NetworkSpec, NodeKind, NodeSpec, Result};
use boltyard_engine::{Engine, Route};

/// Each has a channel to the next.
const NODES: [(&str, NodeKind); 4] = [
    ("alice", NodeKind::Lnd),
    ("bob", NodeKind::Lnd),
    ("carol", NodeKind::Cln),
    ("dave", NodeKind::Cln),
];
const ECLAIR_NODES: [(&str, NodeKind); 4] = [
    ("alice", NodeKind::Eclair),
    ("bob", NodeKind::Lnd),
    ("carol", NodeKind::Eclair),
    ("dave", NodeKind::Cln),
];

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn payments_are_traced_through_every_implementation() {
    in_network("routes", &NODES, run).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn payments_are_traced_through_eclair() {
    in_network("routes-eclair", &ECLAIR_NODES, run).await;
}

/// As the one that cannot pass a payment on, and as a sender.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn failures_at_an_eclair_node_are_explained() {
    let nodes = [
        ("alice", NodeKind::Lnd),
        ("bob", NodeKind::Eclair),
        ("carol", NodeKind::Eclair),
    ];
    in_network("failures-eclair", &nodes, fail).await;
}

/// `bob` is LND, because Eclair cannot close an invoice that a payer already has.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn failures_that_eclair_hears_of_are_explained() {
    let nodes = [
        ("alice", NodeKind::Eclair),
        ("bob", NodeKind::Lnd),
        ("carol", NodeKind::Eclair),
    ];
    in_network("heard-eclair", &nodes, async |engine, network| {
        fail(engine, network).await?;
        refuse(engine, network).await
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn failures_at_an_lnd_node_are_explained() {
    let nodes = [
        ("alice", NodeKind::Lnd),
        ("bob", NodeKind::Lnd),
        ("carol", NodeKind::Cln),
    ];
    in_network("failures-lnd", &nodes, async |engine, network| {
        fail(engine, network).await?;
        refuse(engine, network).await
    })
    .await;
}

/// It runs LND inside, as the sender and on the way.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn failures_at_lightning_terminal_are_explained() {
    let nodes = [
        ("alice", NodeKind::Litd),
        ("bob", NodeKind::Litd),
        ("carol", NodeKind::Cln),
    ];
    in_network("failures-litd", &nodes, async |engine, network| {
        fail(engine, network).await?;
        refuse(engine, network).await
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn failures_at_a_core_lightning_node_are_explained() {
    let nodes = [
        ("alice", NodeKind::Lnd),
        ("bob", NodeKind::Cln),
        ("carol", NodeKind::Cln),
    ];
    in_network("failures-cln", &nodes, fail).await;
}

/// Takes over two minutes, because that is how long LND holds the parts that arrived.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn split_payments_that_arrive_in_part_fail_with_the_reason() {
    let nodes = [
        ("alice", NodeKind::Lnd),
        ("carol", NodeKind::Cln),
        ("bob", NodeKind::Lnd),
    ];
    in_network("split", &nodes, arrive_in_part).await;
}

/// Runs a test in a network of its own, and removes it whatever happens.
async fn in_network(
    name: &str,
    nodes: &[(&str, NodeKind)],
    test: impl AsyncFnOnce(&Engine, &str) -> Result<()>,
) {
    let network = format!("test-{name}-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let mut specs = vec![NodeSpec::new("bitcoind", NodeKind::Bitcoind)];
    specs.extend(nodes.iter().map(|(name, kind)| NodeSpec::new(*name, *kind)));
    engine
        .create(&NetworkSpec {
            name: network.clone(),
            mine_every: None,
            payments: None,
            nodes: specs,
        })
        .unwrap();

    let result = test(&engine, &network).await;
    let removed = engine.remove(&network).await;
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

/// `alice` and `carol` have a channel to `bob`, who has nothing to pass on.
async fn fail(engine: &Engine, network: &str) -> Result<()> {
    engine.up(network).await?;
    for from in ["alice", "carol"] {
        engine.fund(network, from, 10_000_000).await?;
        engine.open_channel(network, from, "bob", 1_000_000).await?;
    }
    for (from, to) in [("alice", "carol"), ("carol", "alice")] {
        let payment = fail_to_pay(engine, network, from, to, 100_000_000, |p| {
            p.failure.as_ref().is_some_and(|f| f.at.is_some())
        })
        .await?;
        let failure = payment.failure.as_ref().unwrap();
        assert_eq!(
            failure.reason,
            "bob did not have enough balance to pass this on"
        );
        let at = failure.at.as_ref().unwrap();
        assert_eq!((&*at.from, &*at.to), ("bob", to));
        let hops: Vec<_> = payment.paths.iter().flatten().collect();
        assert_eq!((&*hops[0].from, &*hops[0].to), (from, "bob"));
        assert!(payment.complete, "{payment:?}");

        let payment = fail_to_pay(engine, network, from, "bob", 2_000_000_000, |_| true).await?;
        assert!(payment.paths.is_empty(), "{payment:?}");
        assert_eq!(
            payment.failure.unwrap().reason,
            format!("{from} did not have enough balance in active channels")
        );
    }

    // Everything is still known after a restart.
    let before = engine.payments(network).await?;
    engine.down(network).await?;
    engine.up(network).await?;
    assert_eq!(engine.payments(network).await?, before);
    Ok(())
}

/// `bob` turns payments away that reached him.
async fn refuse(engine: &Engine, network: &str) -> Result<()> {
    // Only LND can close an invoice that a payer already has.
    let invoice = engine
        .create_hold_invoice(network, "bob", 1_000_000, "closed")
        .await?;
    engine
        .cancel_invoice(network, "bob", &invoice.payment_hash)
        .await?;
    for from in ["alice", "carol"] {
        let paid = engine.pay_invoice(network, from, &invoice.bolt11).await;
        assert!(matches!(paid, Err(Error::Node { .. })), "{paid:?}");
    }
    let payments = engine.payments(network).await?;
    let refused = payments
        .iter()
        .filter(|p| p.payment_hash == invoice.payment_hash);
    let refused: Vec<_> = refused.collect();
    assert_eq!(refused.len(), 2);
    for payment in refused {
        let failure = payment.failure.as_ref().unwrap();
        assert!(
            failure.reason.starts_with("bob did not accept it"),
            "{payment:?}"
        );
        assert!(payment.complete && failure.at.is_none(), "{payment:?}");
    }
    Ok(())
}

/// `alice` pays `bob` through `carol`, who can pass on only a part of it.
async fn arrive_in_part(engine: &Engine, network: &str) -> Result<()> {
    engine.up(network).await?;
    for (from, to) in [("alice", "carol"), ("carol", "bob")] {
        engine.fund(network, from, 10_000_000).await?;
        engine.open_channel(network, from, to, 1_000_000).await?;
    }
    pay(engine, network, &["carol", "bob"], 740_000_000).await?;
    // Afterwards alice has heard of every channel.
    pay(engine, network, &["alice", "carol", "bob"], 1_000_000).await?;

    let invoice = engine
        .create_invoice(network, "bob", 400_000_000, "split")
        .await?;
    let started = Instant::now();
    let paid = engine.pay_invoice(network, "alice", &invoice.bolt11).await;
    // Otherwise no part has arrived, and there was nothing to wait for.
    assert!(started.elapsed() > Duration::from_secs(100), "{paid:?}");
    let Err(Error::Node { message, .. }) = &paid else {
        panic!("not the answer of the node: {paid:?}");
    };
    assert!(message.starts_with("payment failed: "), "{message}");

    // It is over by then, so it is listed with the cause.
    let payments = engine.payments(network).await?;
    let failed = payments
        .iter()
        .find(|p| p.payment_hash == invoice.payment_hash);
    let failure = failed.and_then(|p| p.failure.as_ref());
    assert_eq!(
        failure.expect("it is listed as failed").reason,
        "carol did not have enough balance to pass this on"
    );
    Ok(())
}

/// Repeats a payment until it fails in the expected way, because the sender first has to hear of
/// every channel.
async fn fail_to_pay(
    engine: &Engine,
    network: &str,
    from: &str,
    to: &str,
    amount_msat: u64,
    expected: impl Fn(&Route) -> bool,
) -> Result<Route> {
    let mut last = None;
    for _ in 0..30 {
        let invoice = engine
            .create_invoice(network, to, amount_msat, "fails")
            .await?;
        let paid = engine.pay_invoice(network, from, &invoice.bolt11).await;
        assert!(matches!(paid, Err(Error::Node { .. })), "{paid:?}");
        let payments = engine.payments(network).await?;
        let found = payments
            .into_iter()
            .find(|p| p.payment_hash == invoice.payment_hash)
            .expect("the payment is listed");
        assert_eq!((&*found.from, &*found.to), (from, to));
        assert_eq!(found.amount_msat, amount_msat);
        if expected(&found) {
            return Ok(found);
        }
        last = Some(found);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    panic!("failed in another way: {last:?}");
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
    let mut payments = engine.payments(network).await?;
    // Those from before the sender had heard of every channel.
    payments.retain(|p| p.failure.is_none());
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

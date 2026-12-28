//! BOLT 12 offers between implementations, checked against real nodes.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test offers -- --ignored`

use std::{sync::Arc, time::Duration};

use boltyard_core::{Error, NetworkSpec, NodeKind, NodeSpec, Payment, Result};
use boltyard_engine::{Engine, Route};
use tokio::time::sleep;

/// What LND needs to receive payments to offers.
const LND_OPTIONS: [&str; 3] = [
    "--db.backend=sqlite",
    "--db.use-native-sql",
    "--protocol.bolt12-offers",
];

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn offers_are_paid_across_implementations() {
    let network = format!("test-offers-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Arc::new(Engine::new(&home).await.expect("Docker must be running"));
    let mut shop = NodeSpec::new("shop", NodeKind::Lnd);
    shop.args = LND_OPTIONS.map(String::from).into();
    let mut nodes = vec![NodeSpec::new("bitcoind", NodeKind::Bitcoind), shop];
    nodes.extend([
        NodeSpec::new("payer", NodeKind::Cln),
        NodeSpec::new("middle", NodeKind::Cln),
        NodeSpec::new("plain", NodeKind::Lnd),
    ]);
    engine
        .create(&NetworkSpec {
            name: network.clone(),
            mine_every: None,
            payments: None,
            nodes,
        })
        .unwrap();

    let watcher = engine.clone();
    let watcher = tokio::spawn(async move { watcher.watch_statistics().await });
    let result = run(&engine, &network).await;
    let removed = engine.remove(&network).await;
    engine.shutdown().await.unwrap();
    watcher.await.unwrap();
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

/// `payer - middle - shop`, and a node without offers.
async fn run(engine: &Engine, network: &str) -> Result<()> {
    engine.up(network).await?;
    for node in ["payer", "middle"] {
        engine.fund(network, node, 5_000_000).await?;
    }
    engine
        .open_channel(network, "middle", "shop", 1_000_000)
        .await?;
    // Two nodes with nobody around them, which LND's own offers do not work for.
    let direct = engine
        .create_offer(network, "shop", Some(1_000_000), "")
        .await?;
    pay(engine, network, "middle", &direct.bolt12, None).await?;
    engine
        .open_channel(network, "payer", "middle", 1_000_000)
        .await?;

    let state = engine.state(network).await?;
    let can = |name: &str| {
        let node = state.nodes.iter().find(|n| n.name == name).unwrap();
        let can = node.capabilities.unwrap();
        (can.create_offers, can.pay_offers)
    };
    assert_eq!(can("shop"), (true, false));
    assert_eq!(can("payer"), (true, true));
    assert_eq!(can("plain"), (false, false));

    while engine.statistics(network)?.is_none() {
        sleep(Duration::from_millis(250)).await;
    }
    // LND wants a description for an amount, which people can leave out.
    let coffee = engine
        .create_offer(network, "shop", Some(20_000_000), "")
        .await?;
    let paid = pay(engine, network, "payer", &coffee.bolt12, None).await?;
    assert_eq!(paid.amount_msat, 20_000_000);
    assert!(paid.fee_msat > 0, "middle takes a fee");

    let route = route(engine, network, &paid).await?;
    assert_eq!((&*route.from, &*route.to), ("payer", "shop"));
    let hops: Vec<_> = route.paths[0].iter().map(|h| (&*h.from, &*h.to)).collect();
    assert_eq!(hops, [("payer", "middle"), ("middle", "shop")]);
    // Statistics count it for both ends.
    let mut counted = (0, 0);
    for _ in 0..40 {
        let statistics = engine.statistics(network)?.unwrap();
        let shop = statistics.nodes.iter().find(|n| n.name == "shop").unwrap();
        counted = (statistics.paid, shop.received);
        if counted.0 > 0 {
            break;
        }
        sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(counted, (1, 1));

    // Copied text often has something around it.
    let tips = engine.create_offer(network, "shop", None, "tips").await?;
    let read = engine.decode_offer(network, "payer", &tips.bolt12).await?;
    assert_eq!((read.amount_msat, &*read.description), (None, "tips"));
    let paid = pay(
        engine,
        network,
        "payer",
        &format!(" {}\n", tips.bolt12),
        Some(7_000_000),
    )
    .await?;
    assert_eq!(paid.amount_msat, 7_000_000);

    // Too much for the channels. The payment fails, and is listed like any other.
    let failed = engine
        .pay_offer(network, "payer", &tips.bolt12, Some(2_000_000_000))
        .await;
    assert!(matches!(failed, Err(Error::Node { .. })), "{failed:?}");
    let payments = engine.payments(network).await?;
    let failed = payments.iter().find(|p| p.failure.is_some()).unwrap();
    assert_eq!((&*failed.to, failed.amount_msat), ("shop", 2_000_000_000));

    for (node, words) in [("shop", "cannot pay"), ("plain", "cannot pay")] {
        let refused = engine
            .pay_offer(network, node, &coffee.bolt12, None)
            .await
            .unwrap_err();
        assert!(refused.to_string().contains(words), "{refused}");
    }
    let refused = engine.create_offer(network, "plain", None, "").await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("--protocol.bolt12-offers"), "{refused}");

    // An offer whose node is gone fails soon, and says so.
    engine.stop_node(network, "shop").await?;
    let gone = engine
        .pay_offer(network, "payer", &coffee.bolt12, None)
        .await;
    let gone = gone.unwrap_err().to_string();
    assert!(gone.contains("may be stopped"), "{gone}");
    Ok(())
}

async fn pay(
    engine: &Engine,
    network: &str,
    node: &str,
    offer: &str,
    amount: Option<u64>,
) -> Result<Payment> {
    let mut attempts = 0;
    loop {
        match engine.pay_offer(network, node, offer, amount).await {
            // The payer has not heard of the channels yet.
            Err(Error::Node { .. }) if attempts < 40 => attempts += 1,
            result => return result,
        }
        sleep(Duration::from_millis(500)).await;
    }
}

/// Nodes can take some seconds to report what they passed on.
async fn route(engine: &Engine, network: &str, payment: &Payment) -> Result<Route> {
    for _ in 0..60 {
        let payments = engine.payments(network).await?;
        let found = payments
            .into_iter()
            .find(|p| p.payment_hash == payment.payment_hash);
        if let Some(route) = found.filter(|r| r.complete) {
            return Ok(route);
        }
        sleep(Duration::from_millis(500)).await;
    }
    Err(Error::Timeout("the route of the payment".into()))
}

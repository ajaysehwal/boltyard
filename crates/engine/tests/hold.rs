//! The receiver of a hold invoice decides whether it keeps the payment, whoever sends it.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test hold -- --ignored`

use std::time::{Duration, Instant};

use boltyard_core::{Error, HoldStatus, Invoice, NetworkSpec, NodeKind, NodeSpec, Payment, Result};
use boltyard_engine::{Engine, Route};
use tokio::time::sleep;

const SATS: u64 = 50_000;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn held_payments_can_be_settled_and_canceled() {
    let network = format!("test-hold-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let nodes = [
        ("bitcoind", NodeKind::Bitcoind),
        ("shop", NodeKind::Lnd),
        ("lnd", NodeKind::Lnd),
        ("cln", NodeKind::Cln),
    ];
    let spec = NetworkSpec {
        name: network.clone(),
        mine_every: None,
        payments: None,
        nodes: nodes.map(|(n, kind)| NodeSpec::new(n, kind)).into(),
    };
    engine.create(&spec).unwrap();
    let result = run(&engine, &network).await;
    let removed = engine.remove(&network).await;
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

async fn run(engine: &Engine, network: &str) -> Result<()> {
    engine.up(network).await?;
    for payer in ["lnd", "cln"] {
        engine.fund(network, payer, 10_000_000).await?;
        engine
            .open_channel(network, payer, "shop", 1_000_000)
            .await?;
    }
    for payer in ["lnd", "cln"] {
        // An ordinary one first, which must not be mistaken for a hold invoice.
        let ordinary = engine
            .create_invoice(network, "shop", SATS * 1000, "")
            .await?;
        let start = balance(engine, network, "shop").await? + SATS;
        assert!(!pay(engine, network, payer, &ordinary).await?.held);
        wait_for_balance(engine, network, "shop", start).await?;

        let kept = hold(engine, network, payer).await?;
        assert_eq!(balance(engine, network, "shop").await?, start);
        // Works from another client too, because nothing about it is stored.
        engine.settle_invoice(network, "shop", &kept).await?;
        assert_eq!(status(engine, network, &kept).await?, HoldStatus::Settled);
        wait_for_balance(engine, network, "shop", start + SATS).await?;

        // The payer hears about the end a moment later.
        sleep(Duration::from_secs(1)).await;
        let paid = balance(engine, network, payer).await?;
        let returned = hold(engine, network, payer).await?;
        engine.cancel_invoice(network, "shop", &returned).await?;
        assert_eq!(
            status(engine, network, &returned).await?,
            HoldStatus::Canceled
        );
        wait_for_balance(engine, network, payer, paid).await?;
        assert_eq!(balance(engine, network, "shop").await?, start + SATS);
        assert!(
            engine
                .settle_invoice(network, "shop", &returned)
                .await
                .is_err()
        );

        // The payer knows how it ended, although nobody waited for it.
        assert_eq!(ended(engine, network, &kept).await?.failure, None);
        let returned = ended(engine, network, &returned).await?;
        let reason = returned.failure.expect("it was sent back").reason;
        assert!(reason.starts_with("shop did not accept it"), "{reason}");
    }
    assert_eq!(engine.hold_invoices(network, "shop").await?.len(), 4);

    let refused = engine.create_hold_invoice(network, "cln", 1000, "").await;
    assert!(matches!(refused, Err(Error::Invalid(_))));
    Ok(())
}

/// Creates a hold invoice and pays it, which must not wait for the receiver's decision.
async fn hold(engine: &Engine, network: &str, payer: &str) -> Result<String> {
    let invoice = engine
        .create_hold_invoice(network, "shop", SATS * 1000, "order 1")
        .await?;
    let listed = engine.hold_invoices(network, "shop").await?.remove(0);
    assert_eq!(listed.bolt11, invoice.bolt11);
    assert_eq!(
        (listed.amount_msat, &*listed.memo),
        (SATS * 1000, "order 1")
    );
    assert!(listed.can_settle && listed.status == HoldStatus::Waiting);

    let started = Instant::now();
    let payment = pay(engine, network, payer, &invoice).await?;
    assert!(payment.held && payment.payment_hash == invoice.payment_hash);
    assert!(started.elapsed() < Duration::from_secs(20));
    let now = status(engine, network, &invoice.payment_hash).await?;
    assert_eq!(now, HoldStatus::Held);
    Ok(invoice.payment_hash)
}

async fn pay(engine: &Engine, network: &str, payer: &str, invoice: &Invoice) -> Result<Payment> {
    let mut attempts = 0;
    loop {
        match engine.pay_invoice(network, payer, &invoice.bolt11).await {
            // The payer has not heard of the channel yet.
            Err(Error::Node { .. }) if attempts < 20 => attempts += 1,
            result => return result,
        }
        sleep(Duration::from_millis(500)).await;
    }
}

async fn status(engine: &Engine, network: &str, hash: &str) -> Result<HoldStatus> {
    let invoices = engine.hold_invoices(network, "shop").await?;
    let invoice = invoices.iter().find(|i| i.payment_hash == hash);
    Ok(invoice.expect("it is listed").status)
}

/// Waits until the payer lists a payment, which can be a moment after its balance has changed.
async fn ended(engine: &Engine, network: &str, hash: &str) -> Result<Route> {
    for _ in 0..40 {
        let payments = engine.payments(network).await?;
        if let Some(payment) = payments.into_iter().find(|p| p.payment_hash == hash) {
            return Ok(payment);
        }
        sleep(Duration::from_millis(250)).await;
    }
    panic!("{hash} is not listed");
}

async fn balance(engine: &Engine, network: &str, node: &str) -> Result<u64> {
    let state = engine.state(network).await?;
    let node = state.nodes.iter().find(|n| n.name == node).unwrap();
    Ok(node.balance.lightning_sat)
}

async fn wait_for_balance(engine: &Engine, network: &str, node: &str, sats: u64) -> Result<()> {
    for _ in 0..40 {
        if balance(engine, network, node).await? == sats {
            return Ok(());
        }
        sleep(Duration::from_millis(250)).await;
    }
    panic!("{node} has {} sat", balance(engine, network, node).await?);
}

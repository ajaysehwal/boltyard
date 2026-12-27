//! Automatic payments go both ways, and never get in the way of anything else.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test autopay -- --ignored`

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use boltyard_core::{AutoPay, NetworkSpec, NodeKind, Result};
use boltyard_engine::{AutoPayOutcome, AutoPayTally, Engine};
use tokio::time::{Instant, sleep, timeout};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn nodes_pay_each_other_while_the_network_runs() {
    let network = format!("test-autopay-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Arc::new(Engine::new(&home).await.expect("Docker must be running"));
    let spec = NetworkSpec::generate(&network, &[(NodeKind::Lnd, 2), (NodeKind::Cln, 1)]);
    engine.create(&spec).unwrap();
    let payer = engine.clone();
    let payer = tokio::spawn(async move { payer.auto_pay().await });
    let result = run(&engine, &network).await;
    let removed = engine.remove(&network).await;
    engine.shutdown().await.unwrap();
    // Ends by itself on shutdown.
    payer.await.unwrap();
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

fn payments(from: &[&str], to: &[&str], min_sat: u64, max_sat: u64) -> AutoPay {
    let names = |names: &[&str]| names.iter().map(|&n| n.into()).collect();
    AutoPay {
        every: 1,
        min_sat,
        max_sat,
        from: names(from),
        to: names(to),
    }
}

/// alice (LND) - carol (Core Lightning) - bob (LND)
async fn run(engine: &Engine, network: &str) -> Result<()> {
    let everybody = payments(&[], &[], 1_000, 20_000);
    assert!(engine.simulate_payment(network, &everybody).await.is_err());
    // Saved before the start, so they are also due while the nodes are starting.
    engine.set_auto_pay(network, Some(everybody.clone()))?;
    let unknown = payments(&["dave"], &[], 1, 1);
    assert!(engine.set_auto_pay(network, Some(unknown)).is_err());
    engine.up(network).await?;
    assert_eq!(
        engine.state(network).await?.payments,
        Some(everybody.clone())
    );
    // Without channels, nothing is tried.
    let tally = wait_for(engine, network, |t| t.skipped >= 2).await?;
    assert_eq!((tally.paid, tally.failed), (0, 0), "{tally:?}");

    engine.fund(network, "alice", 10_000_000).await?;
    engine.fund(network, "carol", 10_000_000).await?;
    engine
        .open_channel(network, "alice", "carol", 1_000_000)
        .await?;
    engine
        .open_channel(network, "carol", "bob", 1_000_000)
        .await?;

    // Each implementation pays the other, directly and through a node in the middle.
    // Back in smaller amounts, so that no channel runs dry yet.
    for (from, to, min, max) in [
        ("alice", "carol", 50_000, 60_000),
        ("carol", "bob", 50_000, 60_000),
        ("alice", "bob", 50_000, 60_000),
        ("carol", "alice", 5_000, 6_000),
        ("bob", "carol", 5_000, 6_000),
        ("bob", "alice", 5_000, 6_000),
    ] {
        // Starts the numbers over.
        engine.set_auto_pay(network, None)?;
        engine.set_auto_pay(network, Some(payments(&[from], &[to], min, max)))?;
        let tally = wait_for(engine, network, |t| t.paid >= 2).await?;
        assert_eq!(tally.failed, 0, "{from} to {to}: {tally:?}");
        let last = tally.last.unwrap();
        assert!((min..=max).contains(&last.amount_sat));
    }

    // A channel that runs dry stops them without failures. Another setting keeps the numbers.
    engine.set_auto_pay(network, None)?;
    engine.set_auto_pay(network, Some(payments(&["alice"], &["bob"], 1_000, 1_000)))?;
    wait_for(engine, network, |t| t.paid >= 1).await?;
    engine.set_auto_pay(
        network,
        Some(payments(&["alice"], &["bob"], 200_000, 300_000)),
    )?;
    let tally = wait_for(engine, network, |t| t.skipped >= 3 && t.paid >= 2).await?;
    assert_eq!(tally.failed, 0, "{tally:?}");
    assert_eq!(tally.last.unwrap().outcome, AutoPayOutcome::Skipped);

    // Stopping one node, or the whole network, never waits for a payment and is not a failure.
    engine.set_auto_pay(network, Some(everybody.clone()))?;
    sleep(Duration::from_secs(2)).await;
    engine.stop_node(network, "carol").await?;
    let before = tally_of(engine, network).await?;
    let tally = wait_for(engine, network, |t| t.skipped > before.skipped + 1).await?;
    assert_eq!(tally.failed, 0, "{tally:?}");
    engine.start_node(network, "carol").await?;
    wait_for(engine, network, |t| t.paid > tally.paid).await?;
    timeout(Duration::from_secs(60), engine.down(network))
        .await
        .expect("the network stops in time")?;
    let stopped = tally_of(engine, network).await?;
    sleep(Duration::from_secs(3)).await;
    assert_eq!(tally_of(engine, network).await?, stopped);
    engine.up(network).await?;
    let tally = wait_for(engine, network, |t| t.paid > stopped.paid).await?;
    assert_eq!(tally.failed, 0, "{tally:?}");

    restarts_are_not_failures(engine, network).await?;

    // Off means off, but the numbers stay until the next time.
    engine.set_auto_pay(network, None)?;
    sleep(Duration::from_secs(2)).await;
    let ended = tally_of(engine, network).await?;
    sleep(Duration::from_secs(3)).await;
    assert_eq!(tally_of(engine, network).await?, ended);
    assert_eq!(engine.state(network).await?.payments, None);
    Ok(())
}

/// Payments fail when a node on their way stops, and LND then avoids that way for a while.
async fn restarts_are_not_failures(engine: &Engine, network: &str) -> Result<()> {
    engine.set_auto_pay(network, None)?;
    let direct = payments(&["alice"], &["carol"], 1_000, 1_000);
    let restarted = AtomicBool::new(false);
    let restart = async {
        let result = engine.restart_node(network, "carol").await;
        restarted.store(true, Ordering::Relaxed);
        result
    };
    let pay = async {
        while !restarted.load(Ordering::Relaxed) {
            if let Ok(payment) = engine.simulate_payment(network, &direct).await {
                assert_ne!(payment.outcome, AutoPayOutcome::Failed, "{payment:?}");
            }
            sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::join!(restart, pay).0?;

    let invoice = engine
        .create_invoice(network, "bob", 1_000_000, "while bob is stopped")
        .await?;
    engine.stop_node(network, "bob").await?;
    let paid = engine.pay_invoice(network, "alice", &invoice.bolt11).await;
    assert!(paid.is_err(), "{paid:?}");
    engine.start_node(network, "bob").await?;
    // At least as much, which is what LND does not even try.
    let same_way = payments(&["alice"], &["bob"], 1_000, 1_000);
    let payment = engine.simulate_payment(network, &same_way).await?;
    assert_ne!(payment.outcome, AutoPayOutcome::Failed, "{payment:?}");
    Ok(())
}

async fn tally_of(engine: &Engine, network: &str) -> Result<AutoPayTally> {
    Ok(engine
        .state(network)
        .await?
        .payment_tally
        .unwrap_or_default())
}

async fn wait_for(
    engine: &Engine,
    network: &str,
    done: impl Fn(&AutoPayTally) -> bool,
) -> Result<AutoPayTally> {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let tally = tally_of(engine, network).await?;
        if done(&tally) {
            return Ok(tally);
        }
        assert!(Instant::now() < deadline, "still {tally:?}");
        sleep(Duration::from_millis(200)).await;
    }
}

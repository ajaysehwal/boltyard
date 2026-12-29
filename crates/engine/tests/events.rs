//! The timeline of events, checked against what real nodes do.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test events -- --ignored`

use std::{process::Command, sync::Arc, time::Duration};

use boltyard_core::{NetworkSpec, NodeKind, NodeSpec, Result};
use boltyard_engine::{Engine, EventKind, EventTopic, NetworkEvent};
use tokio::time::sleep;

const MEMO: &str = "private words";

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn tells_what_happened_on_every_node() {
    let network = format!("test-events-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Arc::new(Engine::new(&home).await.expect("Docker must be running"));
    let watcher = engine.clone();
    let watcher = tokio::spawn(async move { watcher.watch_events(None).await });
    let nodes = [
        ("bitcoind", NodeKind::Bitcoind),
        ("alice", NodeKind::Lnd),
        ("carol", NodeKind::Cln),
        ("bob", NodeKind::Lnd),
        ("dave", NodeKind::Cln),
    ];
    let mut nodes = nodes.map(|(n, kind)| NodeSpec::new(n, kind));
    // What LND needs for offers.
    nodes[3].args = [
        "--db.backend=sqlite",
        "--db.use-native-sql",
        "--protocol.bolt12-offers",
    ]
    .map(String::from)
    .into();
    let nodes = nodes.into();
    engine
        .create(&NetworkSpec {
            name: network.clone(),
            mine_every: None,
            payments: None,
            nodes,
        })
        .unwrap();
    let result = run(&engine, &network).await;
    let removed = engine.remove(&network).await;
    assert!(engine.network_events(&network, None).is_err());
    engine.shutdown().await.unwrap();
    // Ends by itself on shutdown.
    watcher.await.unwrap();
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

/// alice (LND) - carol (Core Lightning) - bob (LND) - dave (Core Lightning)
async fn run(engine: &Engine, network: &str) -> Result<()> {
    use EventKind::*;

    engine.up(network).await?;
    for node in ["bitcoind", "alice", "bob", "carol", "dave"] {
        wait_for(engine, network, |e| e.kind == NodeStarted && e.node == node).await;
    }
    for (from, to) in [("alice", "carol"), ("carol", "bob"), ("bob", "dave")] {
        engine.fund(network, from, 10_000_000).await?;
        engine.open_channel(network, from, to, 1_000_000).await?;
        let opened = |e: &NetworkEvent| {
            e.kind == ChannelOpened && e.node == from && e.to.as_deref() == Some(to)
        };
        wait_for(engine, network, opened).await;
    }
    let events = all(engine, network);
    assert_eq!(count(&events, ChannelOpening), 3, "{events:#?}");
    assert_eq!(count(&events, ChannelOpened), 3);
    assert!(count(&events, BlockMined) >= 3);
    assert_eq!(count(&events, NodeStarted), 5);
    assert_eq!(count(&events, NodeStopped) + count(&events, NodeCrashed), 0);

    // Until every node knows about every channel.
    while pay(engine, network, "alice", "dave", 300_000)
        .await
        .is_err()
    {
        sleep(Duration::from_secs(1)).await;
    }

    // Both ways, through both kinds of nodes. Each step is told by the node it happened on.
    for (from, to, middle) in [
        ("alice", "dave", ["carol", "bob"]),
        ("dave", "alice", ["bob", "carol"]),
    ] {
        let hash = pay(engine, network, from, to, 20_000).await?;
        let [first, second] = middle;
        let steps = [
            (InvoiceCreated, to),
            (PaymentStarted, from),
            (PaymentForwarded, first),
            (PaymentForwarded, second),
            (PaymentReceived, to),
            (PaymentSettled, from),
        ];
        let told = story(engine, network, &hash, &steps).await;
        let settled = told.iter().find(|e| e.kind == PaymentSettled).unwrap();
        assert_eq!(settled.amount_msat, Some(20_000_000));
        let earned = told.iter().filter(|e| e.kind == PaymentForwarded);
        let earned = earned.map(|e| e.fee_msat.unwrap()).sum();
        assert_eq!(settled.fee_msat, Some(earned), "{told:#?}");
        assert!(settled.fee_msat > Some(0));
        let forward = told.iter().find(|e| e.node == second).unwrap();
        assert_eq!(forward.from.as_deref(), Some(first), "{forward:?}");
        assert_eq!(forward.to.as_deref(), Some(to));
        let received = told.iter().find(|e| e.kind == PaymentReceived).unwrap();
        assert_eq!(received.from.as_deref(), Some(from));
    }

    // The way other software pays, without Boltyard.
    let invoice = engine
        .create_invoice(network, "bob", 7_000_000, MEMO)
        .await?;
    lncli(
        network,
        "alice",
        &["payinvoice", "--force", &invoice.bolt11],
    );
    let steps = [
        (InvoiceCreated, "bob"),
        (PaymentStarted, "alice"),
        (PaymentForwarded, "carol"),
        (PaymentReceived, "bob"),
        (PaymentSettled, "alice"),
    ];
    story(engine, network, &invoice.payment_hash, &steps).await;

    // An offer. LND hides who it is from the sender, but its own invoice tells.
    let offer = engine
        .create_offer(network, "bob", Some(30_000_000), MEMO)
        .await?;
    let paid = engine
        .pay_offer(network, "dave", &offer.bolt12, None)
        .await?;
    let about = |e: &NetworkEvent| e.payment_hash.as_ref() == Some(&paid.payment_hash);
    wait_for(engine, network, |e| about(e) && e.kind == PaymentReceived).await;
    wait_for(engine, network, |e| about(e) && e.kind == PaymentSettled).await;
    // LND chooses which of its neighbours the payment passes.
    let told: Vec<_> = all(engine, network)
        .into_iter()
        .filter(|e| about(e) && e.kind != PaymentForwarded)
        .collect();
    let steps: Vec<_> = told.iter().map(|e| (e.kind, e.node.as_str())).collect();
    let expected = [
        (InvoiceCreated, "bob"),
        (PaymentStarted, "dave"),
        (PaymentReceived, "bob"),
        (PaymentSettled, "dave"),
    ];
    assert_eq!(steps, expected, "{}", lines(&told));
    let started = told.iter().find(|e| e.kind == PaymentStarted).unwrap();
    assert_eq!(started.amount_msat, Some(30_000_000));
    assert_eq!(started.to.as_deref(), Some("bob"), "{started:?}");

    held_and_unpaid_invoices(engine, network).await?;
    failures(engine, network).await?;
    let file = exported(engine, network);
    assert!(!file.contains("lnbc") && !file.contains("lno1") && !file.contains(MEMO));
    let payments = lncli(network, "alice", &["listpayments"]);
    let payments: serde_json::Value = serde_json::from_str(&payments).unwrap();
    let payments = payments["payments"].as_array().unwrap();
    assert!(!payments.is_empty());
    for payment in payments {
        assert!(!file.contains(payment["payment_preimage"].as_str().unwrap()));
    }
    stops_and_crashes(engine, network).await
}

async fn held_and_unpaid_invoices(engine: &Engine, network: &str) -> Result<()> {
    use EventKind::*;

    let invoice = engine
        .create_hold_invoice(network, "bob", 9_000_000, "")
        .await?;
    let hash = invoice.payment_hash;
    let payment = engine
        .pay_invoice(network, "alice", &invoice.bolt11)
        .await?;
    assert!(payment.held);
    let about = |kind| move |e: &NetworkEvent| e.kind == kind;
    let held = wait_for(engine, network, about(PaymentHeld)).await;
    assert_eq!((&*held.node, held.from.as_deref()), ("bob", Some("alice")));
    engine.cancel_invoice(network, "bob", &hash).await?;
    let steps = [
        (InvoiceCreated, "bob"),
        (PaymentStarted, "alice"),
        (PaymentForwarded, "carol"),
        (PaymentHeld, "bob"),
        (InvoiceCanceled, "bob"),
        (ForwardReturned, "carol"),
        (PaymentFailed, "alice"),
    ];
    story(engine, network, &hash, &steps).await;

    lncli(network, "bob", &["addinvoice", "--amt=5", "--expiry=2"]);
    let expired = wait_for(engine, network, about(InvoiceExpired)).await;
    assert_eq!((&*expired.node, expired.amount_msat), ("bob", Some(5_000)));
    Ok(())
}

async fn failures(engine: &Engine, network: &str) -> Result<()> {
    use EventKind::*;

    // More than they have.
    for payer in ["alice", "dave"] {
        let to = if payer == "alice" { "bob" } else { "alice" };
        let invoice = engine
            .create_invoice(network, to, 5_000_000_000, "")
            .await?;
        let hash = invoice.payment_hash;
        let paid = engine.pay_invoice(network, payer, &invoice.bolt11).await;
        assert!(paid.is_err());
        let failed =
            |e: &NetworkEvent| e.kind == PaymentFailed && e.payment_hash.as_ref() == Some(&hash);
        let failed = wait_for(engine, network, failed).await;
        assert_eq!(failed.node, payer);
        let reason = failed.reason.unwrap();
        assert!(reason.contains(payer), "{reason}");
        let events = all(engine, network);
        let same = |e: &&NetworkEvent| e.payment_hash.as_ref() == Some(&hash);
        let started = events
            .iter()
            .filter(same)
            .filter(|e| e.kind == PaymentStarted);
        assert_eq!(started.count(), 1);
    }

    // More than carol has left, which only she knows.
    pay(engine, network, "carol", "bob", 450_000).await?;
    let invoice = engine
        .create_invoice(network, "bob", 400_000_000, "")
        .await?;
    // In one part, because the receiver waits two minutes for the rest of one that was split.
    let container = format!("boltyard-{network}--alice");
    let paid = Command::new("docker")
        .args([
            "exec",
            &container,
            "lncli",
            "--network=regtest",
            "payinvoice",
        ])
        .args(["--force", "--max_parts=1", &invoice.bolt11])
        .output()
        .expect("docker must be installed");
    assert!(!paid.status.success(), "{paid:?}");
    let of = |e: &NetworkEvent| e.payment_hash.as_ref() == Some(&invoice.payment_hash);
    wait_for(engine, network, |e| of(e) && e.kind == PaymentFailed).await;
    sleep(Duration::from_secs(1)).await;
    let mut told = all(engine, network);
    told.retain(of);
    let failed = told.iter().find(|e| e.kind == ForwardFailed).unwrap();
    assert_eq!(failed.node, "carol");
    let end = told.last().unwrap();
    assert_eq!((end.kind, &*end.node), (PaymentFailed, "alice"));
    assert_eq!(end.reason, failed.reason, "{told:#?}");
    Ok(())
}

async fn stops_and_crashes(engine: &Engine, network: &str) -> Result<()> {
    use EventKind::*;

    let since = all(engine, network).len();
    let container = format!("boltyard-{network}--dave");
    docker(&["kill", "--signal=KILL", &container]);
    let crashed = wait_for(engine, network, |e| e.kind == NodeCrashed).await;
    assert_eq!(crashed.node, "dave");
    engine.start_node(network, "dave").await?;
    engine.restart_node(network, "bob").await?;
    engine.rename_node(network, "carol", "clara").await?;
    engine.start_node(network, "clara").await?;
    wait_for(engine, network, |e| {
        e.kind == NodeStarted && e.node == "clara" && e.id > crashed.id
    })
    .await;
    let new: Vec<_> = all(engine, network).split_off(since);
    let nodes: Vec<_> = new
        .iter()
        .filter(|e| e.topic == EventTopic::Nodes)
        .map(|e| (e.kind, &*e.node))
        .collect();
    assert_eq!(
        nodes,
        [
            (NodeCrashed, "dave"),
            (NodeStarted, "dave"),
            (NodeStopped, "bob"),
            (NodeStarted, "bob"),
            (NodeStopped, "clara"),
            (NodeRenamed, "clara"),
            (NodeStarted, "clara"),
        ],
    );
    // Channels are the same as before, whatever happened to their nodes.
    let channels = new.iter().filter(|e| e.topic == EventTopic::Channels);
    assert_eq!(channels.count(), 0, "{new:#?}");

    // Nodes that come back are followed again.
    while pay(engine, network, "alice", "clara", 1_000).await.is_err() {
        sleep(Duration::from_secs(1)).await;
    }
    let hash = pay(engine, network, "alice", "clara", 2_000).await?;
    let steps = [
        (InvoiceCreated, "clara"),
        (PaymentStarted, "alice"),
        (PaymentReceived, "clara"),
        (PaymentSettled, "alice"),
    ];
    story(engine, network, &hash, &steps).await;

    let before = engine.network_events(network, None)?;
    engine.clear_events(network);
    let after = engine.network_events(network, Some((before.epoch, before.revision)))?;
    assert_ne!(after.epoch, before.epoch);
    assert_eq!(after.events, []);
    Ok(())
}

/// Returns the payment hash.
async fn pay(engine: &Engine, network: &str, from: &str, to: &str, sat: u64) -> Result<String> {
    let invoice = engine.create_invoice(network, to, sat * 1000, MEMO).await?;
    engine.pay_invoice(network, from, &invoice.bolt11).await?;
    Ok(invoice.payment_hash)
}

/// Waits until a payment is told completely. Everything has to be there once,
/// and in order.
async fn story(
    engine: &Engine,
    network: &str,
    hash: &str,
    steps: &[(EventKind, &str)],
) -> Vec<NetworkEvent> {
    let sorted = |mut steps: Vec<(EventKind, String)>| {
        steps.sort_by_key(|(kind, node)| (format!("{kind:?}"), node.clone()));
        steps
    };
    let expected = sorted(steps.iter().map(|(k, n)| (*k, (*n).to_owned())).collect());
    let mut told = Vec::new();
    for _ in 0..60 {
        told = all(engine, network);
        told.retain(|e| e.payment_hash.as_deref() == Some(hash));
        if sorted(told.iter().map(|e| (e.kind, e.node.clone())).collect()) == expected {
            // Nothing comes twice, even later.
            sleep(Duration::from_secs(1)).await;
            let mut later = all(engine, network);
            later.retain(|e| e.payment_hash.as_deref() == Some(hash));
            assert_eq!(later.len(), told.len(), "{later:#?}");
            let order = |e: &NetworkEvent| (e.kind, e.node.clone());
            let told: Vec<_> = later.iter().map(order).collect();
            let expected: Vec<_> = steps.iter().map(|(k, n)| (*k, (*n).to_owned())).collect();
            assert_eq!(told, expected, "{}", lines(&later));
            return later;
        }
        sleep(Duration::from_millis(250)).await;
    }
    panic!(
        "expected {steps:?}, but got\n{}\nof\n{}",
        lines(&told),
        lines(&all(engine, network))
    );
}

fn lines(events: &[NetworkEvent]) -> String {
    let line = |e: &NetworkEvent| {
        let hash = e.payment_hash.as_deref().unwrap_or_default();
        let hash = hash.get(..6).unwrap_or_default();
        format!("{} {} {}: {} {hash}\n", e.time, e.node, e.title, e.detail)
    };
    events.iter().map(line).collect()
}

fn all(engine: &Engine, network: &str) -> Vec<NetworkEvent> {
    engine.network_events(network, None).unwrap().events
}

fn count(events: &[NetworkEvent], kind: EventKind) -> usize {
    events.iter().filter(|e| e.kind == kind).count()
}

fn exported(engine: &Engine, network: &str) -> String {
    let path = std::env::temp_dir().join(format!("{network}.json"));
    let count = engine.export_events(network, None, &path).unwrap();
    assert!(count > 0);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    text
}

fn docker(args: &[&str]) -> String {
    let output = Command::new("docker").args(args).output();
    let output = output.expect("docker must be installed");
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn lncli(network: &str, node: &str, args: &[&str]) -> String {
    let container = format!("boltyard-{network}--{node}");
    let command = ["exec", &container, "lncli", "--network=regtest"];
    docker(&[&command, args].concat())
}

async fn wait_for(
    engine: &Engine,
    network: &str,
    is: impl Fn(&NetworkEvent) -> bool,
) -> NetworkEvent {
    for _ in 0..120 {
        if let Some(event) = all(engine, network).into_iter().find(&is) {
            return event;
        }
        sleep(Duration::from_millis(250)).await;
    }
    panic!("it is not among\n{}", lines(&all(engine, network)));
}

//! Templates must become networks in which the payments that they are for work, or fail on purpose.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test templates -- --ignored`

use std::sync::Mutex;

use boltyard_core::{ChannelState, NodeKind, Result};
use boltyard_engine::{Engine, SetupProgress};

/// From, to, amount in sat, and whether it can arrive.
type Attempt = (&'static str, &'static str, u64, bool);

async fn check(template: &str, attempts: &[Attempt]) {
    let network = format!("test-{template}-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let result = run(&engine, &network, template, attempts).await;
    let removed = engine.remove(&network).await;
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

async fn run(engine: &Engine, network: &str, template: &str, attempts: &[Attempt]) -> Result<()> {
    let (spec, channels) = engine.draft_template(network, template)?;
    engine.create(&spec)?;
    let seen = Mutex::new(Vec::new());
    engine
        .set_up(network, &channels, |p| seen.lock().unwrap().push(p))
        .await?;
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen[..2], [SetupProgress::Starting, SetupProgress::Funding]);
    assert_eq!(seen.last(), Some(&SetupProgress::Announcing));

    let state = engine.state(network).await?;
    for planned in &channels {
        let node = |name: &str| state.nodes.iter().find(|n| n.name == name).unwrap();
        let peer = &node(&planned.to).info.as_ref().unwrap().pubkey;
        let opened = node(&planned.from).channels.iter().find(|c| {
            c.peer_pubkey == *peer && c.opened_by_us && c.capacity_sat == planned.capacity_sat
        });
        let channel = opened.unwrap_or_else(|| panic!("{planned:?} is missing"));
        assert_eq!(channel.state, ChannelState::Active);
        assert_eq!(channel.remote_msat, planned.push_sat * 1000, "{planned:?}");
    }
    for node in state.nodes.iter().filter(|n| n.kind != NodeKind::Bitcoind) {
        assert!(node.balance.onchain_sat > 1_000_000);
    }

    for &(from, to, sats, arrives) in attempts {
        let invoice = engine.create_invoice(network, to, sats * 1000, "").await?;
        let paid = engine.pay_invoice(network, from, &invoice.bolt11).await;
        assert_eq!(
            paid.is_ok(),
            arrives,
            "{from} to {to}, {sats} sat: {paid:?}"
        );
    }
    Ok(())
}

macro_rules! templates {
    ($($test:ident: $id:literal, $attempts:expr;)*) => {$(
        #[tokio::test(flavor = "multi_thread")]
        #[ignore = "needs Docker"]
        async fn $test() {
            check($id, &$attempts).await;
        }
    )*};
}

templates! {
    first_payment: "first-payment", [("alice", "bob", 100_000, true), ("bob", "alice", 100_000, true)];
    routed_payment: "routed-payment", [("alice", "carol", 100_000, true), ("carol", "alice", 100_000, true)];
    mixed: "mixed", [("alice", "carol", 100_000, true), ("dave", "bob", 100_000, true)];
    shop: "shop", [("customer-1", "shop", 100_000, true), ("customer-3", "shop", 100_000, true), ("shop", "customer-2", 50_000, true)];
    split_payment: "split-payment", [("alice", "dave", 700_000, true)];
    no_liquidity: "no-liquidity", [("alice", "carol", 100_000, false), ("alice", "bob", 100_000, true)];
    large: "large", [("alice", "dave", 100_000, true), ("grace", "erin", 100_000, true)];
}

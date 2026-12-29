//! A Cashu mint belongs to its node: it keeps its address and its ecash with it, and never gets in
//! the way of the network.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test cashu -- --ignored`

use std::{path::Path, process::Command, time::Duration};

use boltyard_core::{NodeKind, Result};
use boltyard_engine::Engine;
use serde_json::{Value, json};
use tokio::time::sleep;

/// Runs a test on a network of its own, which is removed whatever the outcome.
async fn with_network(name: &str, test: impl AsyncFnOnce(&Engine, &str) -> Result<()>) {
    let network = format!("test-{name}-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let kinds = [(NodeKind::Lnd, 1), (NodeKind::Cln, 1)];
    let spec = engine.draft(&network, &kinds).unwrap();
    engine.create(&spec).unwrap();
    let result = test(&engine, &network).await;
    engine.remove(&network).await.unwrap();
    remove_home(&home);
    result.unwrap();
}

fn remove_home(home: &Path) {
    let _ = std::fs::remove_dir_all(home);
}

/// Runs a command on the files of a node's mint, through the node.
fn in_mint_data(network: &str, node: &str, command: &str) {
    let container = format!("boltyard-{network}--{node}");
    let command = format!(
        "cd $(dirname $(find / -path '*/boltyard-cashu/seed*' 2>/dev/null | head -1)) && {command}"
    );
    let ran = Command::new("docker")
        .args(["exec", &container, "sh", "-c", &command])
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
}

async fn url(engine: &Engine, network: &str, node: &str) -> String {
    let mint = engine.cashu(network, node).await.unwrap();
    mint.url.unwrap_or_else(|| panic!("{:?}", mint.error))
}

/// Where the mint is, and the key that says which one it is.
async fn identity(engine: &Engine, network: &str, node: &str) -> (String, String) {
    let url = url(engine, network, node).await;
    let info = reqwest::get(format!("{url}/v1/info")).await.unwrap();
    let info: Value = info.json().await.unwrap();
    (url, info["pubkey"].as_str().unwrap().into())
}

async fn quote(url: &str, sats: u64) -> Value {
    let request = reqwest::Client::new()
        .post(format!("{url}/v1/mint/quote/bolt11"))
        .json(&json!({ "amount": sats, "unit": "sat" }));
    let reply = request.send().await.unwrap().error_for_status().unwrap();
    reply.json().await.unwrap()
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn mints_take_payments_and_keep_their_address_and_keys() {
    with_network("cashu-keeps", async |engine, network| {
        // Both, because they could get each other's address.
        engine.up(network).await?;
        for node in ["alice", "bob"] {
            engine.set_cashu(network, node, true).await?;
        }
        let alice = identity(engine, network, "alice").await;
        let bob = identity(engine, network, "bob").await;
        assert_ne!(alice.0, bob.0);
        assert_ne!(alice.1, bob.1);
        engine.save_snapshot(network, "mints", None).await?;

        engine.fund(network, "bob", 10_000_000).await?;
        engine
            .open_channel(network, "bob", "alice", 1_000_000)
            .await?;
        let asked = quote(&alice.0, 1000).await;
        let invoice = asked["request"].as_str().unwrap();
        let mut tries = 0;
        while let Err(e) = engine.pay_invoice(network, "bob", invoice).await {
            tries += 1;
            assert!(tries < 20, "{e}");
            sleep(Duration::from_millis(500)).await;
        }
        let id = asked["quote"].as_str().unwrap();
        let state = async || {
            let url = format!("{}/v1/mint/quote/bolt11/{id}", alice.0);
            let quote: Value = reqwest::get(url).await.unwrap().json().await.unwrap();
            quote["state"].as_str().unwrap().to_owned()
        };
        while state().await != "PAID" {
            tries += 1;
            assert!(tries < 60, "the mint did not see the payment");
            sleep(Duration::from_millis(500)).await;
        }

        engine.restart_node(network, "alice").await?;
        assert_eq!(identity(engine, network, "alice").await, alice);
        assert_eq!(state().await, "PAID");

        engine.restore_snapshot(network, "mints").await?;
        assert_eq!(identity(engine, network, "alice").await, alice);
        assert_eq!(identity(engine, network, "bob").await, bob);

        // Also when the network is stopped, and with an invoice, which needs the node's new name.
        engine.down(network).await?;
        engine.restore_snapshot(network, "mints").await?;
        engine.rename_node(network, "alice", "shop").await?;
        engine.up(network).await?;
        assert_eq!(identity(engine, network, "shop").await, alice);
        assert_eq!(identity(engine, network, "bob").await, bob);
        quote(&alice.0, 1000).await;
        Ok(())
    })
    .await;
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_broken_mint_does_not_stop_the_network() {
    with_network("cashu-broken", async |engine, network| {
        engine.up(network).await?;
        engine.set_cashu(network, "alice", true).await?;
        let alice = identity(engine, network, "alice").await;

        in_mint_data(network, "alice", "mv seed seed.away");
        engine.down(network).await?;
        engine.up(network).await?;
        let state = engine.state(network).await?;
        let node = state.nodes.iter().find(|n| n.name == "alice").unwrap();
        assert!(node.cashu && !node.cashu_running);
        assert!(node.info.is_some(), "{node:?}");
        let mint = engine.cashu(network, "alice").await?;
        assert!(mint.enabled && mint.url.is_none());
        let error = mint.error.unwrap();
        assert!(error.contains("seed of the mint is missing"), "{error}");
        let retried = engine.set_cashu(network, "alice", true).await;
        assert!(retried.unwrap_err().to_string().contains("seed"));

        in_mint_data(network, "alice", "mv seed.away seed");
        engine.set_cashu(network, "alice", true).await?;
        assert_eq!(identity(engine, network, "alice").await, alice);
        Ok(())
    })
    .await;
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn an_interrupted_setup_starts_over() {
    with_network("cashu-setup", async |engine, network| {
        engine.up(network).await?;
        engine.set_cashu(network, "alice", true).await?;
        engine.set_cashu(network, "alice", false).await?;
        // As if it stopped after the database was made, but before it was moved.
        let half_done = "mkdir new && mv cdk-mintd.sqlite new/ && test ! -e cdk-mintd.sqlite-wal";
        in_mint_data(network, "alice", half_done);
        engine.set_cashu(network, "alice", true).await?;
        quote(&url(engine, network, "alice").await, 1000).await;
        Ok(())
    })
    .await;
}

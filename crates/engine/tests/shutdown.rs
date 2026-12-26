//! Quitting the app must leave nothing running, even when a network is still starting.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test shutdown -- --ignored`

use std::{sync::Arc, time::Duration};

use boltyard_core::{Chain, NodeKind};
use boltyard_engine::Engine;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn stops_running_and_starting_networks() {
    let id = std::process::id();
    let (running, starting) = (format!("test-running-{id}"), format!("test-starting-{id}"));
    let home = std::env::temp_dir().join(&running);
    let engine = Arc::new(Engine::new(&home).await.expect("Docker must be running"));

    let result = run(&engine, &running, &starting).await;
    for network in [&running, &starting] {
        engine.remove(network).await.unwrap();
    }
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
}

async fn run(engine: &Arc<Engine>, running: &str, starting: &str) -> boltyard_core::Result<()> {
    for network in [running, starting] {
        let nodes = [(NodeKind::Lnd, 1), (NodeKind::Cln, 1)];
        engine.create(&engine.draft(network, Chain::Regtest, &nodes)?)?;
    }
    engine.up(running).await?;

    let up = tokio::spawn({
        let (engine, network) = (engine.clone(), starting.to_owned());
        async move { engine.up(&network).await }
    });
    // Late enough for the first container to exist, and too early for the nodes to be ready.
    while engine.list().await?.iter().any(|n| n.running == 0) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await?;

    let error = up.await.unwrap().unwrap_err();
    assert_eq!(error.to_string(), "Boltyard is quitting");
    let networks = engine.list().await?;
    assert_eq!(networks.len(), 2);
    assert!(networks.iter().all(|n| n.running == 0), "{networks:?}");

    engine.up(running).await.unwrap_err();
    assert!(engine.list().await?.iter().all(|n| n.running == 0));
    Ok(())
}

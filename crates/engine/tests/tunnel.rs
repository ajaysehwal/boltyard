//! Opens real public tunnels, so this needs Docker and the internet:
//! `cargo test -p boltyard-engine --test tunnel -- --ignored`

use boltyard_core::{Chain, NodeKind, Result};
use boltyard_engine::Engine;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker and the internet"]
async fn nodes_can_be_reached_from_outside() {
    let network = format!("test-tunnel-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let result = run(&engine, &network).await;
    let removed = engine.remove(&network).await;
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

async fn run(engine: &Engine, network: &str) -> Result<()> {
    engine.create(&engine.draft(
        network,
        Chain::Regtest,
        &[(NodeKind::Lnd, 1), (NodeKind::Cln, 1)],
    )?)?;
    assert!(
        engine.open_tunnel(network, "alice").await.is_err(),
        "it is not running"
    );
    engine.up(network).await?;
    assert!(engine.open_tunnel(network, "bitcoind").await.is_err());

    engine.open_tunnel(network, "alice").await?;
    let tunnel = engine.open_tunnel(network, "bob").await?;
    assert!(tunnel.link.starts_with("clnrest+https://"));
    // The way a phone does it: a public address, a normal certificate check, and the secret.
    let get_info = |rune: &str| {
        reqwest::Client::new()
            .post(format!("{}/v1/getinfo", tunnel.url))
            .header("Rune", rune)
            .send()
    };
    let reply = get_info(&tunnel.secret.value).await.unwrap();
    assert!(reply.text().await.unwrap().contains("\"alias\":\"bob\""));
    assert!(!get_info("").await.unwrap().status().is_success());

    // The address survives a restart, but not a stop.
    engine.restart_node(network, "bob").await?;
    let again = engine.tunnel(network, "bob").await?.map(|t| t.url);
    assert_eq!(again, Some(tunnel.url.clone()));
    engine.stop_node(network, "bob").await?;
    let open = |nodes: Vec<boltyard_engine::NodeState>| -> Vec<_> {
        nodes.into_iter().map(|n| n.tunnel).collect()
    };
    assert_eq!(
        open(engine.state(network).await?.nodes),
        [false, true, false]
    );
    engine.close_tunnel(network, "alice").await?;
    assert_eq!(open(engine.state(network).await?.nodes), [false; 3]);
    Ok(())
}

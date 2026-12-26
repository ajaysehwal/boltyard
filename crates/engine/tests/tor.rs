//! Uses the real Tor network, so this needs Docker, curl and the internet:
//! `cargo test -p boltyard-engine --test tor -- --ignored`

use std::process::Command;

use boltyard_core::{Chain, ChannelState, NodeKind, Result};
use boltyard_engine::{Engine, Tor};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker and the internet"]
async fn nodes_work_over_tor() {
    let network = format!("test-tor-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let result = run(&engine, &network).await;
    let removed = engine.remove(&network).await;
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

/// Calls a node's API the way a wallet does, through a Tor process that is not the node's own.
/// Tor drops a connection now and then, so this tries more than once.
fn call(proxy: &Tor, target: &Tor, header: &str, path: &str, body: &str) -> String {
    let url = format!("{}{path}", target.url);
    let secret = format!("{header}: {}", target.secret.value);
    let mut command = Command::new("curl");
    command.args(["-sk", "-m", "30", "--retry", "4", "--retry-all-errors"]);
    command.args(["--socks5-hostname", &proxy.socks, "-H", &secret, &url]);
    if !body.is_empty() {
        command.args(["-d", body]);
    }
    String::from_utf8(command.output().expect("curl must be installed").stdout).unwrap()
}

async fn run(engine: &Engine, network: &str) -> Result<()> {
    let mut spec = engine.draft(
        network,
        Chain::Regtest,
        &[(NodeKind::Lnd, 1), (NodeKind::Cln, 1), (NodeKind::Litd, 1)],
    )?;
    spec.nodes[2].tor = true;
    spec.nodes[3].tor = true;
    engine.create(&spec)?;
    assert!(engine.set_tor(network, "bitcoind", true).await.is_err());
    engine.up(network).await?;
    // Two are created with Tor, the other gets it while running.
    engine.set_tor(network, "alice", true).await?;
    let (alice, bob, carol) = tokio::try_join!(
        engine.wait_for_tor(network, "alice"),
        engine.wait_for_tor(network, "bob"),
        engine.wait_for_tor(network, "carol")
    )?;
    assert!(alice.link.starts_with("lndconnect://") && alice.link.contains(".onion:8080?"));
    assert!(bob.link.starts_with("clnrest+https://") && bob.link.contains(".onion:3010?"));

    let macaroon = "Grpc-Metadata-macaroon";
    let info = call(&bob, &alice, macaroon, "/v1/getinfo", "");
    assert!(info.contains("\"alias\":\"alice\""), "{info}");
    let info = call(&alice, &bob, "Rune", "/v1/getinfo", "{}");
    assert!(info.contains("\"alias\":\"bob\""), "{info}");
    let info = call(&alice, &carol, macaroon, "/v1/getinfo", "");
    assert!(info.contains("\"alias\":\"carol\""), "{info}");
    assert!(carol.link.starts_with("lndconnect://") && carol.peer.is_some());

    // Peers connect by onion address, and a channel works over that connection.
    let peer = bob.peer.clone().expect("bob announces an onion address");
    let (pubkey, host) = peer.split_once('@').unwrap();
    assert!(host.ends_with(".onion:9735"), "{host}");
    let body = format!(
        r#"{{"addr":{{"pubkey":"{pubkey}","host":"{host}"}},"perm":false,"timeout":"60"}}"#
    );
    call(&bob, &alice, macaroon, "/v1/peers", &body);
    let peers = call(&bob, &alice, macaroon, "/v1/peers", "");
    assert!(peers.contains(host), "{peers}");
    engine.fund(network, "alice", 5_000_000).await?;
    engine
        .open_channel(network, "alice", "bob", 1_000_000)
        .await?;
    let invoice = engine
        .create_invoice(network, "bob", 1_000_000, "over Tor")
        .await?;
    engine
        .pay_invoice(network, "alice", &invoice.bolt11)
        .await?;

    // Addresses belong to a node's data: they outlast stopping and renaming it.
    engine.down(network).await?;
    assert!(engine.state(network).await?.nodes.iter().all(|n| !n.tor));
    engine.rename_node(network, "alice", "shop").await?;
    engine.up(network).await?;
    let (shop, same) = tokio::try_join!(
        engine.wait_for_tor(network, "shop"),
        engine.wait_for_tor(network, "bob")
    )?;
    assert_eq!((shop.url, shop.peer), (alice.url, alice.peer));
    assert_eq!(
        (same.url, same.peer, same.socks),
        (bob.url, bob.peer, bob.socks)
    );

    // Without Tor everything goes back to normal, and the channel stays.
    engine.set_tor(network, "shop", false).await?;
    assert!(engine.tor(network, "shop").await?.is_none());
    let state = engine.state(network).await?;
    let tor: Vec<_> = state.nodes.iter().map(|n| n.tor).collect();
    assert_eq!(tor, [false, false, true, true]);
    assert_eq!(state.nodes[1].channels[0].state, ChannelState::Active);
    Ok(())
}

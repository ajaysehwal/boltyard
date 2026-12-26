//! Channels must stay visible while nodes are renamed, restarted or stopped.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test memory -- --ignored`

use std::{path::Path, time::Duration};

use boltyard_core::{Chain, ChannelState, NodeKind, Result};
use boltyard_engine::{Engine, NetworkState, NodeStatus};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn channels_stay_visible_while_nodes_are_away() {
    let network = format!("test-memory-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let nodes = [(NodeKind::Lnd, 1), (NodeKind::Cln, 1)];
    engine
        .create(&engine.draft(&network, Chain::Regtest, &nodes).unwrap())
        .unwrap();

    let result = run(&engine, &network, &home).await;
    let removed = engine.remove(&network).await;
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

/// The states of channels that can be drawn, because both ends are known.
fn drawn(state: &NetworkState) -> Vec<ChannelState> {
    let is_known = |pubkey: &str| {
        let mut infos = state.nodes.iter().filter_map(|n| n.info.as_ref());
        infos.any(|i| i.pubkey == pubkey)
    };
    let channels = state.nodes.iter().flat_map(|n| &n.channels);
    channels
        .filter(|c| c.opened_by_us && is_known(&c.peer_pubkey))
        .map(|c| c.state)
        .collect()
}

async fn run(engine: &Engine, network: &str, home: &Path) -> Result<()> {
    engine.up(network).await?;
    let spec = engine.spec(network)?;
    let names: Vec<_> = spec.lightning_nodes().map(|n| n.name.clone()).collect();
    let [lnd, cln] = [&names[0], &names[1]];
    engine.fund(network, lnd, 10_000_000).await?;
    let channel = engine.open_channel(network, lnd, cln, 1_000_000).await?;
    assert_eq!(drawn(&engine.state(network).await?), [ChannelState::Active]);

    // Each side in turn, because only one of them opened the channel.
    for (from, to) in [(lnd.as_str(), "renamed-lnd"), (cln.as_str(), "renamed-cln")] {
        let rename = async {
            engine.rename_node(network, from, to).await?;
            engine.start_node(network, to).await
        };
        tokio::pin!(rename);
        let mut looks = 0;
        loop {
            tokio::select! {
                renamed = &mut rename => break renamed?,
                state = engine.state(network) => {
                    let state = state?;
                    assert_eq!(drawn(&state).len(), 1, "{state:?}");
                    looks += 1;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(looks > 10, "{looks}");
    }

    // A new engine only knows what was saved, like after quitting the app.
    engine.down(network).await?;
    let state = Engine::new(home).await?.state(network).await?;
    assert_eq!(drawn(&state), [ChannelState::Inactive]);
    assert!(state.nodes.iter().all(|n| n.status == NodeStatus::Stopped));

    // Closed by the other side while the opener is away.
    engine.up(network).await?;
    engine.stop_node(network, "renamed-lnd").await?;
    let outpoint = channel.funding_outpoint.unwrap();
    engine
        .close_channel(network, "renamed-cln", &outpoint, true)
        .await?;
    for _ in 0..60 {
        engine.mine(network, 10).await?;
        if drawn(&engine.state(network).await?).is_empty() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    panic!("the closed channel is still shown");
}

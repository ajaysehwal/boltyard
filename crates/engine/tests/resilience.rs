//! One broken file, one frozen node or two changes at once must not affect anything else.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test resilience -- --ignored`

use std::{fs, path::Path, process::Command, time::Duration};

use boltyard_core::{NodeKind, NodeSpec, Result};
use boltyard_engine::{Engine, NodeStatus};
use tokio::time::{sleep, timeout};

/// Runs a test on a network of its own, which is removed whatever the outcome.
async fn with_network(
    name: &str,
    nodes: &[(NodeKind, usize)],
    test: impl AsyncFnOnce(&Engine, &str, &Path) -> Result<()>,
) {
    let network = format!("test-{name}-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    engine
        .create(&engine.draft(&network, nodes).unwrap())
        .unwrap();
    let result = test(&engine, &network, &home).await;
    let removed = engine.remove(&network).await;
    let _ = fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn an_unusable_file_affects_only_its_own_network() {
    with_network("file", &[], async |engine, network, home| {
        engine.up(network).await?;
        let file = home.join("networks").join(format!("{network}.toml"));
        let intact = fs::read(&file).unwrap();
        let mut other = engine.draft("other", &[])?;
        other.name = "other".into();
        engine.create(&other)?;

        fs::write(&file, "name = ").unwrap();
        let networks = engine.list().await;
        // Quitting stops it all the same, although nothing says what belongs to it.
        let stopped = engine.shutdown().await;
        let after = engine.list().await;
        fs::write(&file, intact).unwrap();

        let networks = networks?;
        assert_eq!(networks.len(), 2, "{networks:?}");
        for summary in &networks {
            assert_eq!(summary.error.is_some(), summary.name == network);
        }
        stopped?;
        assert!(after?.iter().all(|n| n.running == 0));
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_node_added_during_a_rename_is_kept() {
    let nodes = [(NodeKind::Lnd, 1)];
    with_network("rename", &nodes, async |engine, network, _| {
        engine.up(network).await?;
        let add = async {
            // Stopping LND takes longer than this.
            sleep(Duration::from_millis(150)).await;
            engine.add_node(network, NodeSpec::new("bob", NodeKind::Lnd))
        };
        let (renamed, added) = tokio::join!(engine.rename_node(network, "alice", "zed"), add);
        renamed?;
        added?;
        let nodes = engine.spec(network)?.nodes;
        let names: Vec<_> = nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["bitcoind", "zed", "bob"]);

        // A copy starts empty, so the old name is free there.
        let mut copy = engine.spec(network)?;
        copy.name = "copy".into();
        copy.nodes.push(NodeSpec::new("alice", NodeKind::Lnd));
        engine.create(&copy)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_frozen_node_does_not_hold_up_the_view() {
    with_network("frozen", &[], async |engine, network, _| {
        engine.up(network).await?;
        let docker = |command: &str| {
            let container = format!("boltyard-{network}--bitcoind");
            let done = Command::new("docker").args([command, &container]).output();
            assert!(done.unwrap().status.success());
        };
        docker("pause");
        let state = timeout(Duration::from_secs(20), engine.state(network)).await;
        docker("unpause");
        let state = state.expect("the view must not wait for it")?;
        assert_eq!(state.nodes[0].status, NodeStatus::Starting);
        assert!(state.nodes[0].error.is_some());
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_network_can_be_watched_during_its_first_start() {
    with_network("watched", &[], async |engine, network, _| {
        // Watching connects to bitcoind too, and either side may be the one to create the wallet.
        let watch = async {
            loop {
                let _ = engine.state(network).await;
                sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::select! {
            up = engine.up(network) => up,
            () = watch => unreachable!(),
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_network_made_again_by_another_program_can_be_used() {
    let nodes = [(NodeKind::Lnd, 1), (NodeKind::Cln, 1)];
    with_network("again", &nodes, async |engine, network, home| {
        engine.up(network).await?;
        let before = engine.state(network).await?;

        let other = Engine::new(home).await?;
        other.remove(network).await?;
        other.create(&other.draft(network, &nodes)?)?;
        other.up(network).await?;

        let after = engine.state(network).await?;
        for (old, new) in before.nodes.iter().zip(&after.nodes) {
            // Otherwise this would work without connecting again.
            assert_eq!(old.ports, new.ports);
            assert_eq!(new.status, NodeStatus::Running, "{new:?}");
        }
        for node in ["alice", "bob"] {
            engine.create_invoice(network, node, 1000, "").await?;
        }
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn saving_old_settings_leaves_tor_and_lnc_on() {
    with_network(
        "old",
        &[(NodeKind::Lnd, 1)],
        async |engine, network, home| {
            let mut old = engine.spec(network)?.node("alice")?.clone();
            let other = Engine::new(home).await?;
            other.set_tor(network, "alice", true).await?;
            other.set_lnc(network, "alice", true).await?;
            old.env.insert("A".into(), "1".into());
            engine.configure_node(network, old)?;
            let spec = engine.spec(network)?;
            let alice = spec.node("alice")?;
            assert!(alice.tor && alice.lnc && alice.env.contains_key("A"));
            Ok(())
        },
    )
    .await;
}

//! Sessions meet apps at the mailbox server of Lightning Labs, so this needs Docker and the
//! internet: `cargo test -p boltyard-engine --test lnc -- --ignored`

use std::time::Duration;

use boltyard_core::{Chain, NodeKind, Result};
use boltyard_engine::{Engine, LNC_MAILBOX, LncAccess, LncStatus, NewLncSession, NodeStatus};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker and the internet"]
async fn apps_can_be_paired_with_a_node() {
    let network = format!("test-lnc-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let result = run(&engine, &network).await;
    let removed = engine.remove(&network).await;
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

fn session(label: &str, access: LncAccess) -> NewLncSession {
    NewLncSession {
        label: label.into(),
        access,
        days: 1,
        mailbox: None,
        any_certificate: false,
    }
}

/// The names of the open ones.
async fn labels(engine: &Engine, network: &str, node: &str) -> Result<Vec<String>> {
    let sessions = engine.lnc_sessions(network, node).await?;
    let open = sessions.into_iter().filter(|s| s.ended_at.is_none());
    Ok(open.map(|s| s.label).collect())
}

async fn run(engine: &Engine, network: &str) -> Result<()> {
    engine.create(&engine.draft(
        network,
        Chain::Regtest,
        &[(NodeKind::Lnd, 1), (NodeKind::Cln, 1)],
    )?)?;
    engine.up(network).await?;
    assert!(engine.set_lnc(network, "bob", true).await.is_err());
    let app = session("app", LncAccess::Admin);
    assert!(
        engine
            .add_lnc_session(network, "alice", &app)
            .await
            .is_err()
    );

    engine.set_lnc(network, "alice", true).await?;
    let state = engine.state(network).await?;
    assert!(state.nodes.iter().all(|n| n.lnc == (n.name == "alice")));
    let added = engine.add_lnc_session(network, "alice", &app).await?;
    assert_eq!(added.phrase.as_ref().unwrap().split(' ').count(), 10);
    assert_eq!(added.mailbox, LNC_MAILBOX);
    let viewer = NewLncSession {
        // Nothing has to answer there yet.
        mailbox: Some("mailbox.invalid:443".into()),
        any_certificate: true,
        ..session("it's a \"viewer\"; $HOME", LncAccess::ReadOnly)
    };
    let viewer = engine.add_lnc_session(network, "alice", &viewer).await?;
    assert_eq!(viewer.access, LncAccess::ReadOnly);
    assert_eq!(viewer.label, "it's a \"viewer\"; $HOME");
    assert_eq!(viewer.mailbox, "mailbox.invalid:443");

    engine
        .revoke_lnc_session(network, "alice", &viewer.id)
        .await?;
    assert_eq!(labels(engine, network, "alice").await?, ["app"]);
    let again = engine.revoke_lnc_session(network, "alice", &viewer.id);
    assert!(again.await.is_err());

    // Sessions belong to a node's data: they outlast restarting, stopping and renaming it.
    engine.restart_node(network, "alice").await?;
    assert_eq!(labels(engine, network, "alice").await?, ["app"]);
    // The node restarts behind the back of the engine, which breaks Lightning Terminal.
    let container = format!("boltyard-{network}--alice");
    let mut docker = std::process::Command::new("docker");
    let restarted = docker.args(["restart", &container]).output().unwrap();
    assert!(restarted.status.success());
    let is_up = async || -> Result<bool> {
        let nodes = engine.state(network).await?.nodes;
        Ok(nodes.iter().all(|n| n.status == NodeStatus::Running))
    };
    while !is_up().await? {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(engine.lnc_sessions(network, "alice").await.is_err());
    engine.start_node(network, "alice").await?;
    assert_eq!(labels(engine, network, "alice").await?, ["app"]);

    engine.down(network).await?;
    assert!(engine.lnc_sessions(network, "alice").await.is_err());
    assert!(engine.state(network).await?.nodes.iter().all(|n| !n.lnc));
    engine.rename_node(network, "alice", "shop").await?;
    engine.up(network).await?;
    let sessions = engine.lnc_sessions(network, "shop").await?;
    let find = |id: &str| sessions.iter().find(|s| s.id == id).unwrap();
    assert_eq!(find(&added.id).phrase, added.phrase);
    let revoked = find(&viewer.id);
    assert_eq!(
        (revoked.status, &revoked.phrase),
        (LncStatus::Revoked, &None)
    );
    assert!(revoked.ended_at.is_some());

    engine.set_lnc(network, "shop", false).await?;
    assert!(engine.lnc_sessions(network, "shop").await.is_err());
    assert!(engine.state(network).await?.nodes.iter().all(|n| !n.lnc));
    Ok(())
}

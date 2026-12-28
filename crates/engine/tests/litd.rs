//! What Lightning Terminal adds to LND, and that it passes payments on like any other node.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test litd -- --ignored`

use std::{collections::HashSet, time::Duration};

use boltyard_core::{ChannelState, Error, NetworkSpec, NodeKind, NodeSpec, Result};
use boltyard_engine::{Engine, LncAccess, NewLncSession};
use futures_util::StreamExt;
use tokio::time::sleep;

/// Each has a channel to the next.
const NODES: [(&str, NodeKind); 3] = [
    ("alice", NodeKind::Lnd),
    ("bob", NodeKind::Litd),
    ("carol", NodeKind::Cln),
];

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn lightning_terminal_routes_and_keeps_its_data() {
    let network = format!("test-litd-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let mut nodes = vec![NodeSpec::new("bitcoind", NodeKind::Bitcoind)];
    nodes.extend(NODES.map(|(name, kind)| NodeSpec::new(name, kind)));
    let spec = NetworkSpec {
        name: network.clone(),
        mine_every: None,
        payments: None,
        nodes,
    };
    engine.create(&spec).unwrap();
    let result = run(&engine, &network).await;
    let removed = engine.remove(&network).await;
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

async fn run(engine: &Engine, network: &str) -> Result<()> {
    engine.up(network).await?;
    for (from, to) in [("alice", "bob"), ("bob", "carol")] {
        engine.fund(network, from, 10_000_000).await?;
        engine.open_channel(network, from, to, 1_000_000).await?;
    }
    pay(engine, network, "alice", "carol", 50_000, true).await?;
    // Less than carol received, because part of it stays reserved in the channel.
    pay(engine, network, "carol", "alice", 20_000, true).await?;
    for _ in 0..60 {
        if engine
            .payments(network)
            .await?
            .iter()
            .filter(|p| p.complete && p.failure.is_none())
            .count()
            == 2
        {
            break;
        }
        sleep(Duration::from_millis(500)).await;
    }
    let mut payments = engine.payments(network).await?;
    // Those from before the sender had heard of every channel.
    payments.retain(|p| p.failure.is_none());
    assert_eq!(payments.len(), 2);
    for payment in payments {
        assert!(payment.complete, "{payment:?}");
        assert_eq!(payment.paths[0].len(), 2);
        assert_eq!(payment.paths[0][0].to, "bob");
    }

    check_web(engine, network).await?;
    let screen = shell(engine, network, "litcli status\ntapcli getinfo\n").await?;
    assert!(screen.contains("\"taproot-assets\""), "{screen}");
    assert!(screen.contains("\"lnd_identity_pubkey\""), "{screen}");

    // Sessions need no second Lightning Terminal, and cannot be turned off.
    assert!(engine.set_lnc(network, "bob", true).await.is_err());
    let session = NewLncSession {
        label: "app".into(),
        access: LncAccess::Admin,
        days: 1,
        // Nothing has to answer there yet.
        mailbox: Some("mailbox.invalid:443".into()),
        any_certificate: false,
    };
    let session = engine.add_lnc_session(network, "bob", &session).await?;
    let state = engine.state(network).await?;
    let lnc: Vec<_> = state.nodes.iter().map(|n| n.lnc).collect();
    assert_eq!(lnc, [false, false, true, false]);
    let ports: HashSet<_> = state.nodes[2].ports.values().collect();
    assert_eq!(ports.len(), 5, "{:?}", state.nodes[2].ports);

    // Payments go through it as soon as it counts as started.
    for _ in 0..3 {
        engine.restart_node(network, "bob").await?;
        pay(engine, network, "alice", "carol", 50_000, false).await?;
    }

    // Going back brings everything it knows back, not only what belongs to LND.
    engine.save_snapshot(network, "before", None).await?;
    engine
        .revoke_lnc_session(network, "bob", &session.id)
        .await?;
    shell(engine, network, "rm -r /root/.lnd/faraday/regtest\n").await?;
    engine.restore_snapshot(network, "before").await?;
    let sessions = engine.lnc_sessions(network, "bob").await?;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].ended_at, None);
    let screen = shell(
        engine,
        network,
        "ls /root/.lnd/faraday/regtest /root/.lnd/tapd\n",
    )
    .await?;
    assert!(screen.contains("faraday.db"), "{screen}");
    let restored = engine.state(network).await?;
    assert_eq!(restored.nodes[2].ports, state.nodes[2].ports);
    let channels = &restored.nodes[2].channels;
    assert!(channels.iter().all(|c| c.state == ChannelState::Active));
    pay(engine, network, "carol", "alice", 20_000, false).await?;

    // It is a new container under a new name, with the same data.
    engine.rename_node(network, "bob", "hub").await?;
    engine.start_node(network, "hub").await?;
    assert_eq!(engine.lnc_sessions(network, "hub").await?.len(), 1);
    engine.stop_node(network, "hub").await?;
    let stopped = engine.state(network).await?;
    assert!(!stopped.nodes[2].lnc && stopped.nodes[2].web.is_none());
    assert!(engine.web(network, "hub").await.is_err());

    // A node without Taproot Assets still shows how to use everything else.
    let command = engine.default_command(NodeKind::Litd).replace(
        "--taproot-assets-mode=integrated",
        "--taproot-assets-mode=disable",
    );
    let plain = NodeSpec {
        command: Some(command),
        ..NodeSpec::new("plain", NodeKind::Litd)
    };
    engine.add_node(network, plain)?;
    engine.start_node(network, "plain").await?;
    let info = engine.connect_info(network, "plain").await?;
    let has = |name: &str| info.logins.iter().any(|l| l.name == name);
    assert!(has("Admin") && has("Lightning Terminal") && has("Faraday"));
    assert!(!has("Taproot Assets"));
    assert_eq!(info.certificates.len(), 2);
    Ok(())
}

/// With `patient`, waits until the sender has heard of every channel.
async fn pay(
    engine: &Engine,
    network: &str,
    from: &str,
    to: &str,
    amount_sat: u64,
    patient: bool,
) -> Result<()> {
    let mut attempts = if patient { 30 } else { 0 };
    loop {
        let invoice = engine
            .create_invoice(network, to, amount_sat * 1000, "")
            .await?;
        match engine.pay_invoice(network, from, &invoice.bolt11).await {
            Err(Error::Node { .. }) if attempts > 0 => attempts -= 1,
            result => return result.map(drop),
        }
        sleep(Duration::from_secs(1)).await;
    }
}

/// The page opens, and its password gives access to the node.
async fn check_web(engine: &Engine, network: &str) -> Result<()> {
    assert!(engine.web(network, "alice").await.is_err());
    let web = engine.web(network, "bob").await?;
    assert_eq!(engine.state(network).await?.nodes[2].web, Some(web.clone()));
    let page = curl(&[&web.url]);
    assert!(page.contains("<title>Lightning Terminal</title>"), "{page}");
    // How the page itself calls LND: an empty gRPC message, and the password twice as a login.
    let login = |password: &str| {
        let credentials = format!("{password}:{password}");
        let answer = curl(&[
            "-i",
            "-u",
            &credentials,
            "-H",
            "Content-Type: application/grpc-web-text",
            "-d",
            "AAAAAAA=",
            &format!("{}/lnrpc.Lightning/GetInfo", web.url),
        ]);
        answer.to_lowercase()
    };
    let (right, wrong) = (login(&web.password), login("wrong-password"));
    assert!(!right.contains("grpc-status: 2"), "{right}");
    assert!(wrong.contains("grpc-status: 2"), "{wrong}");
    Ok(())
}

fn curl(args: &[&str]) -> String {
    let output = std::process::Command::new("curl")
        .args(["-s", "-m", "10"])
        .args(args)
        .output()
        .expect("curl must be installed");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Types into the terminal of the Lightning Terminal node and returns what it shows.
async fn shell(engine: &Engine, network: &str, input: &str) -> Result<String> {
    let mut terminal = engine.terminal(network, "bob").await?;
    terminal.input.resize(200, 50).await?;
    let input = format!("{input}exit\n");
    terminal.input.write(input.as_bytes()).await?;
    let mut screen = String::new();
    while let Some(chunk) = terminal.output.next().await {
        screen.push_str(&String::from_utf8_lossy(&chunk?));
    }
    Ok(screen)
}

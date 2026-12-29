//! The behaviour every driver must have, checked against real nodes.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test contract -- --ignored`

use std::path::{Path, PathBuf};

use boltyard_core::{ChannelState, ConnectInfo, NetworkSpec, NodeKind, NodeSpec};
use boltyard_engine::{Engine, NodeState, NodeStatus};
use futures_util::StreamExt;

const CHANNEL_SAT: u64 = 1_000_000;

struct Fixture {
    engine: Engine,
    network: String,
    home: PathBuf,
}

/// Runs the contract between a node of each kind, and always cleans up afterwards.
async fn contract(name: &str, first: NodeKind, second: NodeKind) {
    let network = format!("test-{name}-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let nodes = vec![
        NodeSpec::new("bitcoind", NodeKind::Bitcoind),
        NodeSpec::new("alice", first),
        NodeSpec::new("bob", second),
    ];
    engine
        .create(&NetworkSpec {
            name: network.clone(),
            mine_every: None,
            payments: None,
            nodes,
        })
        .unwrap();
    let fixture = Fixture {
        engine,
        network,
        home,
    };

    let result = run(&fixture).await;
    let removed = fixture.engine.remove(&fixture.network).await;
    let _ = std::fs::remove_dir_all(&fixture.home);
    result.unwrap();
    removed.unwrap();
}

/// Alice pays offers of Bob: one with an amount twice, and one without.
async fn check_offers(engine: &Engine, network: &str) -> boltyard_core::Result<()> {
    let fixed = engine
        .create_offer(network, "bob", Some(2_000_000), "coffee")
        .await?;
    let read = engine.decode_offer(network, "alice", &fixed.bolt12).await?;
    assert_eq!(read, fixed);
    let first = engine
        .pay_offer(network, "alice", &fixed.bolt12, None)
        .await?;
    // Core Lightning ignores peers that ask for invoices faster than this.
    let pause = || tokio::time::sleep(std::time::Duration::from_secs(1));
    pause().await;
    let second = engine
        .pay_offer(network, "alice", &fixed.bolt12, None)
        .await?;
    assert_eq!(
        (first.amount_msat, second.amount_msat),
        (2_000_000, 2_000_000)
    );
    assert_ne!(first.payment_hash, second.payment_hash);

    let open = engine.create_offer(network, "bob", None, "").await?;
    let refused = engine.pay_offer(network, "alice", &open.bolt12, None).await;
    assert!(
        matches!(refused, Err(boltyard_core::Error::Invalid(_))),
        "{refused:?}"
    );
    pause().await;
    let paid = engine
        .pay_offer(network, "alice", &open.bolt12, Some(3_000_000))
        .await?;
    assert_eq!(paid.amount_msat, 3_000_000);
    Ok(())
}

async fn run(
    Fixture {
        engine,
        network,
        home,
    }: &Fixture,
) -> boltyard_core::Result<()> {
    engine.up(network).await?;
    engine.fund(network, "alice", 10_000_000).await?;
    let opened = engine
        .open_channel(network, "alice", "bob", CHANNEL_SAT)
        .await?;
    assert_eq!(
        (opened.capacity_sat, opened.opened_by_us),
        (CHANNEL_SAT, true)
    );

    let invoice = engine
        .create_invoice(network, "bob", 250_000_000, "there")
        .await?;
    let payment = engine
        .pay_invoice(network, "alice", &invoice.bolt11)
        .await?;
    assert_eq!((payment.amount_msat, payment.fee_msat), (250_000_000, 0));
    // The payer is done first. The receiver can spend the money a moment later.
    for _ in 0..100 {
        if engine.state(network).await?.nodes[2].channels[0].local_msat == 250_000_000 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    // Paying back proves the receiver can also send.
    let invoice = engine
        .create_invoice(network, "alice", 50_000_000, "back")
        .await?;
    engine.pay_invoice(network, "bob", &invoice.bolt11).await?;
    // Implementations disagree on whether a repeated payment is an error, but it must move nothing.
    let _ = engine.pay_invoice(network, "bob", &invoice.bolt11).await;

    let info = engine.connect_info(network, "alice").await?;
    let alice = &engine.state(network).await?.nodes[1];
    check_logins(alice.kind, &info);
    if alice.kind == NodeKind::Cln {
        check_cln_apis(home, alice, &info);
    }
    check_saved_keys(engine, network, &info).await?;
    check_bitcoind(&engine.connect_info(network, "bitcoind").await?);

    // The node's own client works in the terminal without any setup.
    let mut terminal = engine.terminal(network, "alice").await?;
    let command = match engine.state(network).await?.nodes[1].kind {
        NodeKind::Lnd | NodeKind::Litd => "lncli getinfo",
        NodeKind::Cln => "lightning-cli getinfo",
        NodeKind::LdkServer => "ldk-server-cli get-node-info",
        NodeKind::Eclair => "eclair-cli getinfo",
        NodeKind::Bitcoind => unreachable!("alice is a Lightning node"),
    };
    terminal.input.resize(200, 50).await?;
    terminal
        .input
        .write(format!("{command}\nexit\n").as_bytes())
        .await?;
    let mut screen = String::new();
    while let Some(chunk) = terminal.output.next().await {
        screen.push_str(&String::from_utf8_lossy(&chunk?));
    }
    let pubkey = engine.state(network).await?.nodes[1]
        .info
        .as_ref()
        .unwrap()
        .pubkey
        .clone();
    assert!(screen.contains(&pubkey), "{screen}");

    // Channels, balances and host ports all survive a restart.
    let ports = engine.state(network).await?.nodes[1].ports.clone();
    engine.down(network).await?;
    let stopped = engine.state(network).await?;
    assert!(
        stopped
            .nodes
            .iter()
            .all(|n| n.status == NodeStatus::Stopped)
    );
    engine.up(network).await?;
    let state = engine.state(network).await?;
    assert_eq!(state.nodes[1].ports, ports);
    let bob = &state.nodes[2].channels[0];
    assert_eq!(bob.funding_outpoint, opened.funding_outpoint);
    assert_eq!(
        (bob.local_msat, bob.state),
        (200_000_000, ChannelState::Active)
    );
    let invoice = engine
        .create_invoice(network, "bob", 1_000_000, "after restart")
        .await?;
    engine
        .pay_invoice(network, "alice", &invoice.bolt11)
        .await?;
    let can = |node: usize| state.nodes[node].capabilities.unwrap();
    if can(1).pay_offers && can(2).create_offers {
        check_offers(engine, network).await?;
    }

    let outpoint = opened.funding_outpoint.unwrap();
    engine
        .close_channel(network, "alice", &outpoint, false)
        .await?;
    if !matches!(
        engine.state(network).await?.nodes[1].kind,
        NodeKind::Lnd | NodeKind::Eclair
    ) {
        return Ok(());
    }
    wait_for_state(engine, network, None).await?;

    // Both keep a channel that they closed by force until their own money is free.
    let opened = engine
        .open_channel(network, "alice", "bob", CHANNEL_SAT)
        .await?;
    let outpoint = opened.funding_outpoint.unwrap();
    engine
        .close_channel(network, "alice", &outpoint, true)
        .await?;
    wait_for_state(engine, network, Some(ChannelState::Closing)).await
}

/// Waits until the only channel of the first Lightning node is in a state, or gone.
async fn wait_for_state(
    engine: &Engine,
    network: &str,
    wanted: Option<ChannelState>,
) -> boltyard_core::Result<()> {
    let mut seen = Vec::new();
    for _ in 0..60 {
        let state = engine.state(network).await?;
        seen = state.nodes[1].channels.iter().map(|c| c.state).collect();
        if seen == Vec::from_iter(wanted) {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
    panic!("wanted {wanted:?}, but the channels are {seen:?}");
}

/// Everything a user can start before the last thing is done.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn channels_can_change_at_the_same_time() {
    use NodeKind::{Cln, Lnd};
    let name = format!("test-overlap-{}", std::process::id());
    let home = std::env::temp_dir().join(&name);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let run = async |pair: &str, kinds: &[(NodeKind, usize)]| {
        let network = format!("{name}-{pair}");
        let result = overlap(&engine, &network, kinds).await;
        result.and(engine.remove(&network).await)
    };
    let results = tokio::join!(
        run("lnd", &[(Lnd, 2)]),
        run("cln", &[(Cln, 2)]),
        run("both", &[(Lnd, 1), (Cln, 1)]),
    );
    let _ = std::fs::remove_dir_all(&home);
    results.0.unwrap();
    results.1.unwrap();
    results.2.unwrap();
}

async fn overlap(
    engine: &Engine,
    network: &str,
    kinds: &[(NodeKind, usize)],
) -> boltyard_core::Result<()> {
    engine.create(&engine.draft(network, kinds)?)?;
    engine.up(network).await?;
    engine.fund(network, "alice", 10_000_000).await?;
    engine.fund(network, "bob", 10_000_000).await?;
    let (first, second) = tokio::try_join!(
        engine.open_channel(network, "alice", "bob", CHANNEL_SAT),
        engine.open_channel(network, "bob", "alice", CHANNEL_SAT),
    )?;

    // Blocks that arrive at any moment must not hide a transaction that is being waited for.
    let change = async {
        let (first, second) = (first.funding_outpoint, second.funding_outpoint);
        engine
            .close_channel(network, "alice", &first.unwrap(), false)
            .await?;
        engine
            .open_channel(network, "alice", "bob", CHANNEL_SAT)
            .await?;
        engine
            .close_channel(network, "bob", &second.unwrap(), false)
            .await
    };
    tokio::pin!(change);
    loop {
        tokio::select! {
            changed = &mut change => return changed,
            () = tokio::time::sleep(std::time::Duration::from_millis(250)) => {
                engine.mine(network, 1).await?;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn nodes_can_be_added_configured_and_removed() {
    let network = format!("test-edit-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let result = edit(&engine, &network).await;
    let removed = engine.remove(&network).await;
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

async fn edit(engine: &Engine, network: &str) -> boltyard_core::Result<()> {
    engine.create(&engine.draft(network, &[(NodeKind::Lnd, 1)])?)?;
    engine.up(network).await?;
    let bob = engine.draft_node(NodeKind::Cln, &["bitcoind".into(), "alice".into()])?;
    assert_eq!(bob.name, "bob");
    engine.add_node(network, bob.clone())?;
    assert!(
        engine.add_node(network, bob.clone()).is_err(),
        "the name is taken"
    );
    engine.up(network).await?;
    engine.fund(network, "alice", 5_000_000).await?;
    engine
        .open_channel(network, "alice", "bob", CHANNEL_SAT)
        .await?;

    // New arguments restart only that node, and its channel comes back.
    let args = vec!["--alias=custom".to_owned()];
    engine.configure_node(
        network,
        NodeSpec {
            args,
            ..bob.clone()
        },
    )?;
    engine.up(network).await?;
    let state = engine.state(network).await?;
    assert_eq!(state.nodes[2].info.as_ref().unwrap().alias, "custom");
    assert_eq!(state.nodes[2].channels[0].state, ChannelState::Active);
    assert!(
        engine
            .configure_node(
                network,
                NodeSpec {
                    kind: NodeKind::Lnd,
                    ..bob
                }
            )
            .is_err()
    );

    // One node can be down without affecting the others, and starting it leaves the rest alone.
    engine.stop_node(network, "bob").await?;
    let state = engine.state(network).await?;
    let status: Vec<_> = state.nodes.iter().map(|n| n.status).collect();
    use NodeStatus::{Running, Stopped};
    assert_eq!(status, [Running, Running, Stopped]);
    engine.start_node(network, "bob").await?;
    // The other nodes keep working after bitcoind restarts.
    engine.restart_node(network, "bitcoind").await?;
    engine.restart_node(network, "alice").await?;
    let before = engine.state(network).await?;
    assert_eq!(before.nodes[2].channels[0].state, ChannelState::Active);

    // Both implementations keep their identity, ports and channel under a new name.
    let keys = engine.save_keys(network, "alice").await?;
    let allow = |mode| {
        let mode = std::os::unix::fs::PermissionsExt::from_mode(mode);
        std::fs::set_permissions(&keys, mode).unwrap();
    };
    // If its saved keys cannot be deleted, nothing else changes either.
    allow(0o500);
    assert!(engine.rename_node(network, "alice", "shop").await.is_err());
    assert!(engine.remove_node(network, "alice").await.is_err());
    let same = engine.state(network).await?;
    assert_eq!(
        (&*same.nodes[1].name, same.nodes[1].status),
        ("alice", Running)
    );
    allow(0o700);
    engine.rename_node(network, "alice", "shop").await?;
    assert!(!keys.exists());
    assert_eq!(engine.state(network).await?.nodes[1].status, Stopped);
    engine.start_node(network, "shop").await?;
    engine.rename_node(network, "bob", "customer").await?;
    engine.start_node(network, "customer").await?;
    let after = engine.state(network).await?;
    for (old, new) in before.nodes.iter().zip(&after.nodes) {
        assert_eq!(old.ports, new.ports);
        let pubkey = |n: &NodeState| n.info.as_ref().map(|i| i.pubkey.clone());
        assert_eq!(pubkey(old), pubkey(new));
    }
    assert_eq!(after.nodes[1].name, "shop");
    assert_eq!(after.nodes[2].channels[0].state, ChannelState::Active);
    let invoice = engine
        .create_invoice(network, "customer", 1_000_000, "renamed")
        .await?;
    engine.pay_invoice(network, "shop", &invoice.bolt11).await?;

    // A new node with the old name starts empty instead of opening the renamed node's wallet.
    engine.add_node(network, NodeSpec::new("alice", NodeKind::Lnd))?;
    engine.start_node(network, "alice").await?;
    let state = engine.state(network).await?;
    assert!(state.nodes[3].channels.is_empty());
    assert_ne!(
        state.nodes[3].info.as_ref().unwrap().pubkey,
        after.nodes[1].info.as_ref().unwrap().pubkey
    );
    engine.remove_node(network, "alice").await?;
    engine.rename_node(network, "shop", "alice").await?;
    engine.rename_node(network, "customer", "bob").await?;
    engine.up(network).await?;

    assert!(engine.remove_node(network, "bitcoind").await.is_err());
    engine.remove_node(network, "bob").await?;
    // Two nodes added at almost the same time, as when dropping them one after the other.
    engine.add_node(
        network,
        engine.draft_node(NodeKind::Lnd, &["alice".into()])?,
    )?;
    let first = engine.up(network);
    let second = async {
        engine.add_node(network, NodeSpec::new("carol", NodeKind::Lnd))?;
        engine.up(network).await
    };
    tokio::try_join!(first, second)?;
    let names: Vec<_> = engine
        .state(network)
        .await?
        .nodes
        .into_iter()
        .map(|n| n.name)
        .collect();
    assert_eq!(names, ["bitcoind", "alice", "bob", "carol"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn lnd_to_ldk_server() {
    contract("lnd-ldk", NodeKind::Lnd, NodeKind::LdkServer).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn ldk_server_to_lnd() {
    contract("ldk-lnd", NodeKind::LdkServer, NodeKind::Lnd).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker and the ldk-server image"]
async fn cln_works_with_ldk_server() {
    contract("cln-ldk", NodeKind::Cln, NodeKind::LdkServer).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker and the ldk-server image"]
async fn ldk_server_works_with_cln() {
    contract("ldk-cln", NodeKind::LdkServer, NodeKind::Cln).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn lnd_to_lnd() {
    contract("lnd-lnd", NodeKind::Lnd, NodeKind::Lnd).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn lnd_to_cln() {
    contract("lnd-cln", NodeKind::Lnd, NodeKind::Cln).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn cln_to_lnd() {
    contract("cln-lnd", NodeKind::Cln, NodeKind::Lnd).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn cln_to_cln() {
    contract("cln-cln", NodeKind::Cln, NodeKind::Cln).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn lnd_to_litd() {
    contract("lnd-litd", NodeKind::Lnd, NodeKind::Litd).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn litd_to_lnd() {
    contract("litd-lnd", NodeKind::Litd, NodeKind::Lnd).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn cln_to_litd() {
    contract("cln-litd", NodeKind::Cln, NodeKind::Litd).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn litd_to_cln() {
    contract("litd-cln", NodeKind::Litd, NodeKind::Cln).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn eclair_to_eclair() {
    contract("eclair-eclair", NodeKind::Eclair, NodeKind::Eclair).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn eclair_to_lnd() {
    contract("eclair-lnd", NodeKind::Eclair, NodeKind::Lnd).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn lnd_to_eclair() {
    contract("lnd-eclair", NodeKind::Lnd, NodeKind::Eclair).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn eclair_to_cln() {
    contract("eclair-cln", NodeKind::Eclair, NodeKind::Cln).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn cln_to_eclair() {
    contract("cln-eclair", NodeKind::Cln, NodeKind::Eclair).await;
}

/// Runs a command exactly as the app shows it.
fn shell(command: &str) -> String {
    let output = std::process::Command::new("sh")
        .args(["-c", &format!("{command} --silent --max-time 10")])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Every login works as it is shown, and allows no more than it says.
fn check_logins(kind: NodeKind, info: &ConnectInfo) {
    let names: Vec<_> = info.logins.iter().map(|l| l.name.as_str()).collect();
    let lnd = [
        "Admin",
        "Read-only",
        "Invoices",
        "Hold invoices",
        "Router",
        "Wallet",
        "Signer",
        "Chain notifier",
    ];
    let expected = match kind {
        NodeKind::Lnd => lnd.to_vec(),
        NodeKind::Litd => [
            &lnd[..],
            &["Lightning Terminal", "Taproot Assets", "Faraday"],
        ]
        .concat(),
        NodeKind::Cln => vec!["Full", "Read-only", "Invoices"],
        NodeKind::Eclair => vec!["Full"],
        _ => vec!["Admin"],
    };
    assert_eq!(names, expected);
    for login in &info.logins {
        let secrets = login.secrets.iter().flat_map(|s| &s.formats);
        assert!(
            secrets.chain(&login.links).all(|c| !c.value.is_empty()),
            "{login:?}"
        );
        assert!(
            login
                .env
                .lines()
                .all(|l| l.split_once('=').is_some_and(|(_, v)| !v.is_empty()))
        );
        if let Some(curl) = &login.curl {
            let answer: serde_json::Value = serde_json::from_str(&shell(curl)).unwrap_or_default();
            let refused = ["code", "error"]
                .iter()
                .any(|key| answer.get(key).is_some());
            let refused = refused || answer.is_null();
            assert!(!refused, "{}: {answer}", login.name);
        }
    }
    // The same request, with what makes an invoice and with what only looks.
    let create = |login: &str| {
        let curl = info
            .logins
            .iter()
            .find(|l| l.name == login)
            .unwrap()
            .curl
            .clone()
            .unwrap();
        let (command, url) = curl.rsplit_once(' ').unwrap();
        let host = url.split('/').take(3).collect::<Vec<_>>().join("/");
        let (path, body) = match kind {
            NodeKind::Cln => (
                "/v1/invoice",
                format!(r#"{{"amount_msat":1000,"label":"{login}","description":"x"}}"#),
            ),
            _ => ("/v1/invoices", r#"{"value":1}"#.into()),
        };
        let json = "--header 'Content-Type: application/json'";
        let answer = shell(&format!("{command} {json} --data '{body}' {host}{path}"));
        answer.contains("lnbcrt")
    };
    if !matches!(kind, NodeKind::LdkServer | NodeKind::Eclair) {
        assert!(create("Invoices"));
        assert!(!create("Read-only"));
    }
}

/// The files hold the same as what is shown, and there is one for every secret.
async fn check_saved_keys(
    engine: &Engine,
    network: &str,
    info: &ConnectInfo,
) -> boltyard_core::Result<()> {
    let folder = engine.save_keys(network, "alice").await?;
    let secrets = info.logins.iter().flat_map(|l| &l.secrets);
    for secret in secrets.chain(&info.certificates) {
        let content = std::fs::read(folder.join(secret.file.as_ref().unwrap())).unwrap();
        assert_eq!(content, secret.content, "{}", secret.label);
    }
    // Asking again gives the same runes instead of new ones.
    assert_eq!(&engine.connect_info(network, "alice").await?, info);
    Ok(())
}

fn check_bitcoind(info: &ConnectInfo) {
    assert!(shell(info.logins[0].curl.as_ref().unwrap()).contains("\"regtest\""));
    for address in &info.addresses {
        let host = address.value.rsplit('/').next().unwrap();
        assert!(std::net::TcpStream::connect(host).is_ok(), "{address:?}");
    }
    assert!(info.addresses.iter().any(|a| a.label == "Peer address"));
}

/// Other software can use both APIs of Core Lightning with nothing but what the app shows.
fn check_cln_apis(home: &Path, node: &NodeState, info: &ConnectInfo) {
    let value = |label: &str| {
        let found = info
            .certificates
            .iter()
            .find(|c| c.label.starts_with(label));
        found
            .and_then(|c| c.format("PEM"))
            .unwrap_or_else(|| panic!("no {label}"))
    };
    let file = |name: &str, content: &[u8]| {
        let path = home.join(name);
        std::fs::write(&path, content).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let ca = file("ca.pem", value("CA certificate").as_bytes());
    let cert = file("client.pem", value("Client certificate").as_bytes());
    let key = file("client-key.pem", value("Client key").as_bytes());
    // A gRPC message without any fields.
    let empty = format!("@{}", file("empty", &[0; 5]));

    let grpc = format!("https://localhost:{}/cln.Node/Getinfo", node.ports[&9736]);
    let call = [
        "--http2",
        "--cacert",
        &ca,
        "-H",
        "Content-Type: application/grpc",
        "-H",
        "TE: trailers",
        "--data-binary",
        &empty,
        &grpc,
    ];
    let known = curl(&[&["--cert", &cert, "--key", &key], &call[..]].concat());
    assert!(known.contains("alice"), "{known:?}");
    let unknown = curl(&call);
    assert!(!unknown.contains("alice"), "{unknown:?}");

    let rest = format!("https://localhost:{}/v1/getinfo", node.ports[&3010]);
    let rune = format!("Rune: {}", info.logins[0].secrets[0].formats[0].value);
    let info = curl(&["--cacert", &ca, "-X", "POST", "-H", &rune, &rest]);
    assert!(info.contains("alice"), "{info:?}");
}

fn curl(args: &[&str]) -> String {
    let output = std::process::Command::new("curl")
        .args(["-s", "-m", "10"])
        .args(args)
        .output()
        .expect("curl must be installed");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

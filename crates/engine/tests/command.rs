//! Nodes that start with a command of the user.

use std::process::Command;

use boltyard_core::{Chain, NodeKind, Result};
use boltyard_engine::{Engine, NodeStatus};

/// What Polar starts LND with, and a watchtower that a user added.
const POLAR: &str = "lnd
  --noseedbackup
  --debuglevel=debug
  --trickledelay=5000
  --alias={{name}}
  --watchtower.active
  --externalip={{name}}
  --tlsextradomain={{name}}
  --tlsextradomain={{containerName}}
  --tlsextradomain=host.docker.internal
  --listen=0.0.0.0:9735
  --rpclisten=0.0.0.0:10009
  --restlisten=0.0.0.0:8080
  --bitcoin.active
  --bitcoin.regtest
  --bitcoin.node=bitcoind
  --bitcoind.rpchost={{backendName}}
  --bitcoind.rpcuser={{rpcUser}}
  --bitcoind.rpcpass={{rpcPass}}
  --bitcoind.zmqpubrawblock=tcp://{{backendName}}:28334
  --bitcoind.zmqpubrawtx=tcp://{{backendName}}:28335
  --accept-keysend
  --accept-amp
";

/// Gives a node another command, or Boltyard's.
fn set(engine: &Engine, network: &str, node: &str, command: Option<String>) -> Result<()> {
    let mut spec = engine.spec(network)?.node(node)?.clone();
    spec.command = command;
    engine.configure_node(network, spec)
}

fn docker(args: &[&str]) -> String {
    let done = Command::new("docker").args(args).output().unwrap();
    String::from_utf8(done.stdout).unwrap()
}

async fn alias(engine: &Engine, network: &str, node: &str) -> Result<String> {
    let state = engine.state(network).await?;
    let node = state.nodes.into_iter().find(|n| n.name == node).unwrap();
    assert_eq!(node.status, NodeStatus::Running);
    Ok(node.info.unwrap().alias)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn nodes_start_with_the_command_of_the_user() {
    let kinds = [(NodeKind::Lnd, 1), (NodeKind::Cln, 1), (NodeKind::Litd, 1)];
    run("own", &kinds).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker and a local image"]
async fn ldk_server_starts_with_the_command_of_the_user() {
    run("ldk", &[(NodeKind::LdkServer, 1)]).await;
}

async fn run(name: &str, kinds: &[(NodeKind, usize)]) {
    let network = format!("test-command-{name}-{}", std::process::id());
    let home = std::env::temp_dir().join(&network);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    let result = configure(&engine, &network, kinds).await;
    let removed = engine.remove(&network).await;
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
    removed.unwrap();
}

async fn configure(engine: &Engine, network: &str, kinds: &[(NodeKind, usize)]) -> Result<()> {
    engine.create(&engine.draft(network, Chain::Regtest, kinds)?)?;
    engine.up(network).await?;
    let spec = engine.spec(network)?;
    for node in spec.lightning_nodes() {
        assert_eq!(alias(engine, network, &node.name).await?, node.name);
        let command = engine.default_command(node.kind, Chain::Regtest);
        let command = command.replace("alias={{name}}", "alias='my {{name}}'");
        set(engine, network, &node.name, Some(command))?;
    }
    let command = engine.default_command(NodeKind::Bitcoind, Chain::Regtest);
    let command = command.replace("rpcthreads=16", "rpcthreads=9");
    set(engine, network, "bitcoind", Some(command))?;
    engine.up(network).await?;
    for node in spec.lightning_nodes() {
        let expected = format!("my {}", node.name);
        assert_eq!(alias(engine, network, &node.name).await?, expected);
    }
    let logs = docker(&["logs", &format!("boltyard-{network}--bitcoind")]);
    assert!(logs.contains("with 9 worker threads"), "{logs}");

    for node in spec.lightning_nodes() {
        let name = node.name.as_str();
        // The node itself says what is wrong, and works again with another command.
        let command = engine.default_command(node.kind, Chain::Regtest) + "  --nonsense=1\n";
        set(engine, network, name, Some(command))?;
        let error = engine.start_node(network, name).await.unwrap_err();
        assert!(error.to_string().contains("nonsense"), "{error}");
        set(
            engine,
            network,
            name,
            Some(engine.default_command(node.kind, Chain::Regtest)),
        )?;
        assert_eq!(engine.spec(network)?.node(name)?.command, None);
        engine.start_node(network, name).await?;
        assert_eq!(alias(engine, network, name).await?, name);
    }

    let lnd = spec.lightning_nodes().find(|n| n.kind == NodeKind::Lnd);
    if let Some(node) = lnd {
        let name = node.name.as_str();
        let without = |option: &str| {
            engine
                .default_command(node.kind, Chain::Regtest)
                .replace(option, "")
        };
        let error = set(engine, network, name, Some(without("--noseedbackup"))).unwrap_err();
        assert!(error.to_string().contains("needs `--noseedbackup`"));

        // An option that is not there any more is off.
        let info = || {
            let container = format!("boltyard-{network}--{name}");
            docker(&["exec", &container, "lncli", "--network=regtest", "getinfo"])
        };
        assert!(info().contains("\"keysend\""));
        set(engine, network, name, Some(without("--accept-keysend")))?;
        engine.start_node(network, name).await?;
        let off = info();
        assert!(
            off.contains("features") && !off.contains("\"keysend\""),
            "{off}"
        );

        set(engine, network, name, Some(POLAR.into()))?;
        engine.start_node(network, name).await?;
        assert_eq!(alias(engine, network, name).await?, name);
        assert!(info().contains("\"keysend\""));
    }
    Ok(())
}

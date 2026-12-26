//! Nodes must get ports that people know, and start even when something else uses theirs.
//!
//! Needs Docker: `cargo test -p boltyard-engine --test ports -- --ignored`

use std::{
    collections::{BTreeMap, HashSet},
    net::TcpListener,
};

use boltyard_core::{Chain, Error, NodeKind, Result};
use boltyard_engine::{Engine, MovedPort};

const REST: u16 = 8080;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn nodes_get_familiar_ports_and_move_from_busy_ones() {
    let id = std::process::id();
    let networks = [format!("test-ports-a-{id}"), format!("test-ports-b-{id}")];
    let home = std::env::temp_dir().join(&networks[0]);
    let engine = Engine::new(&home).await.expect("Docker must be running");
    for network in &networks {
        let nodes = [(NodeKind::Lnd, 2), (NodeKind::Cln, 1)];
        engine
            .create(&engine.draft(network, Chain::Regtest, &nodes).unwrap())
            .unwrap();
    }

    let result = run(&engine, &networks).await;
    for network in &networks {
        engine.remove(network).await.unwrap();
    }
    let _ = std::fs::remove_dir_all(&home);
    result.unwrap();
}

type Ports = BTreeMap<String, BTreeMap<u16, u16>>;

async fn ports(engine: &Engine, network: &str) -> Result<Ports> {
    let nodes = engine.state(network).await?.nodes;
    Ok(nodes.into_iter().map(|n| (n.name, n.ports)).collect())
}

async fn run(engine: &Engine, networks: &[String; 2]) -> Result<()> {
    let [first, second] = networks;
    // Starting together is what makes them compete for the same ports.
    tokio::try_join!(engine.up(first), engine.up(second))?;
    let (a, b) = (ports(engine, first).await?, ports(engine, second).await?);
    let all: Vec<_> = a.values().chain(b.values()).flatten().collect();
    let distinct: HashSet<_> = all.iter().map(|(_, host)| **host).collect();
    assert_eq!(distinct.len(), all.len(), "{a:?} {b:?}");
    for (container, host) in &all {
        // Other programs on this computer may use some, but not many in a row.
        assert!((**container..**container + 50).contains(host), "{all:?}");
    }
    let spec = engine.spec(first)?;
    let names: Vec<_> = spec.lightning_nodes().map(|n| n.name.as_str()).collect();
    let [alice, bob, _] = names[..] else {
        panic!("{names:?}");
    };
    assert!(a[alice][&REST] < a[bob][&REST], "{a:?}");

    // Ports stay the same, and those of stopped nodes are not given away.
    engine.down(first).await?;
    let added = engine.draft_node(
        NodeKind::Lnd,
        &names.iter().map(|n| n.to_string()).collect::<Vec<_>>(),
    )?;
    let new = added.name.clone();
    engine.add_node(second, added).or_else(|e| match e {
        Error::Invalid(_) => Ok(()),
        e => Err(e),
    })?;
    engine.start_node(second, &new).await?;
    engine.up(first).await?;
    assert_eq!(ports(engine, first).await?, a);

    // A program takes a port while the node is stopped, on all addresses like many servers do.
    engine.down(first).await?;
    let busy = a[alice][&REST];
    let program = TcpListener::bind(("0.0.0.0", busy)).unwrap();
    let mut events = engine.subscribe();
    engine.up(first).await?;
    let after = ports(engine, first).await?;
    let to = after[alice][&REST];
    assert_ne!(to, busy);
    let mut expected = a.clone();
    expected.get_mut(alice).unwrap().insert(REST, to);
    assert_eq!(after, expected, "only that port moves");
    let mut moved = Vec::new();
    while let Ok(event) = events.try_recv() {
        moved.extend(
            event
                .moved_ports
                .into_iter()
                .map(|p| (event.node.clone(), p)),
        );
    }
    let port = MovedPort {
        container: REST,
        from: busy,
        to,
    };
    assert_eq!(moved, [(alice.to_owned(), port)]);

    // It does not go back, because the new address may be saved somewhere by now.
    drop(program);
    engine.restart_node(first, alice).await?;
    assert_eq!(ports(engine, first).await?, after);
    Ok(())
}

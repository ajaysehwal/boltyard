//! Drivers for each supported implementation. Adding one means adding a module and a `match` arm.

mod bitcoind;
mod cln;
mod http;
mod ldk_server;
mod litd;
mod lnd;
mod preimage;

use std::time::Duration;

use boltyard_core::{Chain, Driver, Error, NodeKind, NodeSpec, Result, Startup};
use tokio::time::timeout;

pub use bitcoind::Bitcoind;
pub use litd::{LIT_DIR, holds_sessions, litcli, sub_servers};

/// The driver for a Lightning node kind, or `None` for a node that is not one.
pub fn driver(kind: NodeKind) -> Option<&'static dyn Driver> {
    match kind {
        NodeKind::Bitcoind => None,
        NodeKind::Lnd => Some(&lnd::Lnd),
        NodeKind::Cln => Some(&cln::Cln),
        NodeKind::LdkServer => Some(&ldk_server::LdkServer),
        NodeKind::Litd => Some(&litd::Litd),
    }
}

/// The command an implementation starts with on `chain`.
pub fn startup(kind: NodeKind, chain: Chain) -> Startup {
    driver(kind).map_or_else(bitcoind::startup, |driver| driver.startup(chain))
}

/// The options a node starts with, from its own command or Boltyard's. The names of the variables
/// are the ones Polar uses.
fn options(spec: &NodeSpec, chain: Chain, bitcoind_host: &str) -> Result<Vec<String>> {
    let startup = startup(spec.kind, chain);
    let command = spec.command.clone().unwrap_or_else(|| startup.text());
    let variables = [
        ("name", spec.name.as_str()),
        ("containerName", &spec.name),
        ("backendName", bitcoind_host),
        ("rpcUser", bitcoind::RPC_USER),
        ("rpcPass", bitcoind::RPC_PASSWORD),
    ];
    startup.parse(&spec.name, &command, &variables)
}

/// The port every Lightning node listens on for peers, inside the network.
pub const P2P_PORT: u16 = 9735;

/// Where an implementation's official images live.
pub fn repository(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Bitcoind => "bitcoin/bitcoin",
        NodeKind::Lnd => "lightninglabs/lnd",
        NodeKind::Cln => "elementsproject/lightningd",
        // Built locally from images/ldk-server.
        NodeKind::LdkServer => "boltyard/ldk-server",
        NodeKind::Litd => "lightninglabs/lightning-terminal",
    }
}

/// The version Boltyard is tested with.
pub fn default_version(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Bitcoind => "31.3",
        NodeKind::Lnd => "v0.22.0-beta",
        NodeKind::Cln => "v26.12.1",
        // The commit the client dependency is pinned to.
        NodeKind::LdkServer => "e355309",
        NodeKind::Litd => "v0.18.0",
    }
}

/// The image a node runs: its own override, or the official one at its version.
pub fn image(spec: &NodeSpec) -> String {
    let version = spec
        .version
        .as_deref()
        .unwrap_or_else(|| default_version(spec.kind));
    spec.image
        .clone()
        .unwrap_or_else(|| format!("{}:{version}", repository(spec.kind)))
}

/// How to build the image of a node, if nobody publishes it.
pub fn dockerfile(spec: &NodeSpec) -> Option<&'static str> {
    let default = NodeSpec::new(&spec.name, spec.kind);
    (spec.kind == NodeKind::LdkServer && image(spec) == image(&default))
        .then_some(include_str!("../../../images/ldk-server/Dockerfile"))
}

/// An implementation's command-line clients, the main one first, each with the options it needs
/// inside the container.
pub fn cli(kind: NodeKind, chain: Chain) -> Vec<(&'static str, String)> {
    let programs: &[(&str, &str)] = match kind {
        NodeKind::Bitcoind => &[(
            "bitcoin-cli",
            "-regtest -rpcuser=boltyard -rpcpassword=boltyard -rpcwallet=boltyard",
        )],
        NodeKind::Lnd => &[("lncli", "--network=regtest")],
        NodeKind::Cln => &[("lightning-cli", "--network=regtest")],
        NodeKind::LdkServer => {
            let options = format!(
                "--base-url localhost:3536 --tls-cert /data/tls.crt --macaroon $(cat {})",
                ldk_server::macaroon_path(chain)
            );
            return vec![("ldk-server-cli", options)];
        }
        NodeKind::Litd => &[
            ("lncli", "--network=regtest"),
            ("litcli", "--network=regtest --basedir=/root/.lnd/lit"),
            (
                "tapcli",
                "--network=regtest --rpcserver=localhost:10009 --tlscertpath=/root/.lnd/tls.cert \
                 --macaroonpath=/root/.lnd/tapd/data/regtest/admin.macaroon",
            ),
        ],
    };
    let owned = programs
        .iter()
        .map(|(name, options)| (*name, (*options).into()));
    owned.collect()
}

/// Waits for a node to say how a payment ended, but not forever. The node goes on with it when
/// nobody waits any more, so running out of time does not mean that it failed.
async fn outcome<T>(
    node: &str,
    limit: Duration,
    pay: impl Future<Output = Result<T>>,
) -> Result<T> {
    timeout(limit, pay).await.unwrap_or_else(|_| {
        Err(Error::Timeout(format!(
            "{node} to finish the payment, which may still be on its way"
        )))
    })
}

#[cfg(test)]
mod tests {
    use std::{future::pending, time::Duration};

    use async_trait::async_trait;
    use boltyard_core::{
        Chain, Error, NodeAccess, NodeContext, NodeKind, NodeSpec, Result, TorAccess,
    };

    #[tokio::test]
    async fn a_payment_without_an_outcome_is_not_reported_as_failed() {
        let error = super::outcome::<()>("alice", Duration::ZERO, pending()).await;
        assert_eq!(
            error.unwrap_err().to_string(),
            "timed out waiting for alice to finish the payment, which may still be on its way"
        );
    }

    /// A node that has created its files, but not written them yet.
    struct HalfStarted;

    #[async_trait]
    impl NodeAccess for HalfStarted {
        fn chain(&self) -> Chain {
            Chain::Regtest
        }

        async fn read_file(&self, _path: &str) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }

        fn host_port(&self, _container_port: u16) -> Result<u16> {
            Ok(1)
        }

        async fn exec(&self, _command: &[&str]) -> Result<String> {
            Ok(r#"{"rune":"rune","runes":[{"rune":"rune"}]}"#.into())
        }
    }

    #[tokio::test]
    async fn an_unfinished_certificate_means_the_node_is_still_starting() {
        for kind in [
            NodeKind::Lnd,
            NodeKind::Cln,
            NodeKind::LdkServer,
            NodeKind::Litd,
        ] {
            let driver = super::driver(kind).unwrap();
            let error = driver.connect("alice", &HalfStarted).await.err().unwrap();
            assert!(
                matches!(error, Error::Unreachable { .. }),
                "{kind:?}: {error:?}"
            );
        }
    }

    /// The options of a node with Boltyard's own command.
    fn default_options(kind: NodeKind, tor: bool) -> Vec<String> {
        let spec = NodeSpec::new("alice", kind);
        let tor = tor.then_some(TorAccess {
            host: "tor",
            socks_port: 9050,
            control_port: 9051,
            password: "secret",
        });
        let ctx = NodeContext {
            spec: &spec,
            chain: Chain::Regtest,
            bitcoind_host: "btc",
            tor,
        };
        match super::driver(kind) {
            Some(driver) => driver.container(&ctx).unwrap().cmd,
            None => super::Bitcoind::container(&spec).unwrap().cmd,
        }
    }

    #[test]
    fn every_default_command_works_and_has_no_variables_left() {
        for kind in [
            NodeKind::Bitcoind,
            NodeKind::Lnd,
            NodeKind::Cln,
            NodeKind::LdkServer,
            NodeKind::Litd,
        ] {
            let options = default_options(kind, false);
            assert!(options.iter().all(|o| !o.contains("{{")), "{options:?}");
            assert!(options.iter().all(|o| o.starts_with('-')), "{options:?}");
        }
        let lnd = default_options(NodeKind::Lnd, false);
        assert!(lnd.contains(&"--bitcoind.rpchost=btc:18443".into()));
        assert!(lnd.contains(&"--bitcoind.zmqpubrawblock=tcp://btc:28334".into()));
        assert_eq!(lnd.last().unwrap(), "--externalip=alice:9735");
    }

    #[test]
    fn an_onion_address_replaces_the_usual_one() {
        for (kind, usual, onion) in [
            (NodeKind::Lnd, "--externalip=", "--tor.control=tor:9051"),
            (NodeKind::Litd, "--lnd.externalip=", "--lnd.tor.active"),
            (
                NodeKind::Cln,
                "--addr=0.0.0.0",
                "--addr=statictor:tor:9051/torport=9735",
            ),
        ] {
            let options = default_options(kind, true);
            assert!(options.iter().all(|o| !o.starts_with(usual)), "{options:?}");
            assert!(options.contains(&onion.into()), "{options:?}");
            let options = default_options(kind, false);
            assert!(options.iter().any(|o| o.starts_with(usual)), "{options:?}");
        }
    }

    #[test]
    fn ldk_server_follows_the_chain() {
        let mut spec = NodeSpec::new("alice", NodeKind::LdkServer);
        let container = |spec: &NodeSpec, chain| {
            let driver = super::driver(spec.kind).unwrap();
            driver.container(&NodeContext {
                spec,
                chain,
                bitcoind_host: "btc",
                tor: None,
            })
        };
        let options = |spec: &NodeSpec, chain| container(spec, chain).map(|c| c.cmd);
        let private = options(&spec, Chain::Regtest).unwrap();
        assert!(private.contains(&"--node-network=regtest".into()));
        assert!(private.contains(&"--bitcoind-rpc-address=btc:18443".into()));

        let public = options(&spec, Chain::Mutinynet).unwrap();
        assert!(public.contains(&"--node-network=signet".into()));
        // Its name means nothing to others, and there is no bitcoind to ask.
        let private_only = ["bitcoind", "announcement", "{{", "btc"];
        for word in private_only {
            assert!(public.iter().all(|o| !o.contains(word)), "{public:?}");
        }
        let config = public.iter().find(|o| !o.starts_with('-')).unwrap();
        // Images from before Mutinynet do not have that file.
        let files = |chain| container(&spec, chain).unwrap().files;
        assert_eq!(files(Chain::Mutinynet)[0].0, *config);
        assert!(files(Chain::Regtest).is_empty());

        // A command for one chain is refused on the other, also without the block server.
        let command = |chain| super::startup(NodeKind::LdkServer, chain).text();
        spec.command = Some(command(Chain::Regtest));
        assert!(options(&spec, Chain::Mutinynet).is_err());
        spec.command = Some(command(Chain::Mutinynet));
        assert!(options(&spec, Chain::Regtest).is_err());
        spec.command = Some(command(Chain::Mutinynet).replace(config, ""));
        assert!(options(&spec, Chain::Mutinynet).is_err());
    }

    #[test]
    fn only_the_tested_ldk_server_is_built() {
        let mut spec = NodeSpec::new("alice", NodeKind::LdkServer);
        spec.version = Some("own".into());
        assert_eq!(super::dockerfile(&spec), None);
        let lnd = NodeSpec::new("alice", NodeKind::Lnd);
        assert_eq!(super::dockerfile(&lnd), None);
    }
}

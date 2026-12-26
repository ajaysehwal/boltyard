//! Drivers for each supported implementation. Adding one means adding a module and a `match` arm.

mod bitcoind;
mod cln;
mod http;
mod ldk_server;
mod litd;
mod lnd;
mod preimage;

use boltyard_core::{Chain, Driver, NodeKind, NodeSpec};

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

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use boltyard_core::{
        Chain, Driver, Error, NodeAccess, NodeContext, NodeKind, NodeSpec, Result,
    };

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

    #[test]
    fn ldk_server_follows_the_chain() {
        let spec = NodeSpec::new("alice", NodeKind::LdkServer);
        let container = |chain| {
            super::ldk_server::LdkServer.container(&NodeContext {
                spec: &spec,
                chain,
                bitcoind_host: "bitcoind",
                tor: None,
            })
        };
        let bitcoind = "LDK_SERVER_BITCOIND_RPC_ADDRESS";
        let private = container(Chain::Regtest);
        assert_eq!(private.env["LDK_SERVER_NODE_NETWORK"], "regtest");
        assert_eq!(private.env[bitcoind], "bitcoind:18443");
        assert!(private.cmd.is_empty());

        let public = container(Chain::Mutinynet);
        assert_eq!(public.env["LDK_SERVER_NODE_NETWORK"], "signet");
        assert!(!public.env.contains_key(bitcoind));
        let config = public.cmd[0].as_str();
        assert!(super::dockerfile(&spec).unwrap().contains(config));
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

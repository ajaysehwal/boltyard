//! One CDK mint per regtest Lightning node. Its seed and SQLite database live
//! in the node volume so backups and restores cannot split the pair.
use super::{Engine, START_TIMEOUT, TUNNEL_TIMEOUT, snapshots::log_failure, tunnel, wait_for};
use boltyard_core::{Error, NodeKind, NodeSpec, Result};
use boltyard_runtime::{Helper, HelperSpec};
use futures_util::{StreamExt, future::try_join_all};
use serde::Serialize;
use ts_rs::TS;

pub(crate) const IMAGE: &str = "cashubtc/mintd:0.18.9";
const PORT: u16 = 8085;

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct CashuMint {
    pub enabled: bool,
    pub url: Option<String>,
    /// Only once it works, which takes about half a minute.
    pub public_url: Option<String>,
    /// Why the mint does not run, although its node does.
    pub error: Option<String>,
}

// Only file names reach Docker's arguments. Generate the seed inside the
// volume, never in the desktop app or in a network file.
//
// The database is made elsewhere and then moved in one step, so a setup that was
// interrupted starts over, and one that has finished is never replaced.
const START: &str = r#"set -eu
umask 077
mkdir -p /node/boltyard-cashu
cd /node/boltyard-cashu
if [ ! -f seed ]; then
    if [ -e cdk-mintd.sqlite ]; then
        echo "Error: the seed of the mint is missing from the node's data" >&2
        exit 1
    fi
    head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' > seed.tmp
    test "$(wc -c < seed.tmp)" -eq 64
    mv seed.tmp seed
fi
cat > next.toml <<EOF_CONFIG
[info]
url = "http://localhost:8085"
listen_host = "0.0.0.0"
listen_port = 8085
seed = "file:/node/boltyard-cashu/seed"
[mint_info]
name = "Boltyard regtest"
[database]
engine = "sqlite"
[payment_backend]
backend = "$BACKEND"
unit = "sat"
EOF_CONFIG
if [ "$BACKEND" = lnd ]; then
cat >> next.toml <<EOF_LND
[lnd]
address = "https://$NODE:10009"
cert_file = "/node/tls.cert"
macaroon_file = "/node/data/chain/bitcoin/regtest/admin.macaroon"
EOF_LND
else
cat >> next.toml <<EOF_CLN
[cln]
rpc_path = "/node/regtest/lightning-rpc"
bolt12 = false
EOF_CLN
fi
if [ ! -f cdk-mintd.sqlite ]; then
    rm -rf new
    mkdir new
    cdk-mintd -w "$PWD/new" config init --new-mint --file "$PWD/next.toml"
    # What is still in the log would be lost by moving only the database.
    test ! -s new/cdk-mintd.sqlite-wal
    mv new/cdk-mintd.sqlite .
    rm -rf new
else
    # A rename changes the LND host. Avoid staging a revision on every restart.
    if ! cmp -s next.toml mint.toml; then
        cdk-mintd -w "$PWD" config apply --file "$PWD/next.toml"
    fi
fi
mv next.toml mint.toml
exec cdk-mintd -w "$PWD"
"#;

fn mint_spec(node: &NodeSpec) -> Result<HelperSpec<'_>> {
    let backend = match node.kind {
        NodeKind::Lnd => "lnd",
        NodeKind::Cln => "cln",
        _ => return Err(Error::invalid("a Cashu mint needs LND or Core Lightning")),
    };
    Ok(HelperSpec {
        image: IMAGE,
        entrypoint: Some(vec!["/bin/sh".into(), "-c".into()]),
        cmd: vec![START.into()],
        env: vec![format!("NODE={}", node.name), format!("BACKEND={backend}")],
        port: Some(PORT),
        volume: Some((node.volume(), "/node")),
    })
}

impl Engine {
    /// Its tunnel stays open, so that it keeps its address while the node restarts.
    pub(crate) async fn stop_mint(&self, network: &str, node: &str) -> Result<()> {
        self.runtime.stop_helper(network, node, Helper::Mint).await
    }

    pub(crate) async fn start_mint(&self, network: &str, node: &NodeSpec) -> Result<()> {
        let name = &node.name;
        self.runtime
            .start_helper(network, name, Helper::Mint, mint_spec(node)?)
            .await?;
        let client = reqwest::Client::new();
        wait_for("the Cashu mint", START_TIMEOUT, || async {
            let Some(port) = self
                .runtime
                .helper_port(network, name, Helper::Mint)
                .await?
            else {
                return Err(Error::node(name, self.mint_error(network, name).await));
            };
            let response = client
                .get(format!("http://127.0.0.1:{port}/v1/info"))
                .send()
                .await;
            Ok(response
                .is_ok_and(|r| r.status().is_success())
                .then_some(()))
        })
        .await
    }

    /// Starts the mints of nodes that work already. One that fails is reported by
    /// [`Engine::cashu`], and does not keep the network from being used.
    pub(crate) async fn start_mints(&self, network: &str, nodes: &[&NodeSpec]) -> Result<()> {
        try_join_all(nodes.iter().map(|node| async move {
            if !node.cashu {
                return self.turn_off_mint(network, &node.name).await;
            }
            log_failure(
                &format!("start the Cashu mint of {}", node.name),
                self.start_mint(network, node).await,
            );
            Ok(())
        }))
        .await
        .map(|_| ())
    }

    async fn turn_off_mint(&self, network: &str, node: &str) -> Result<()> {
        self.runtime
            .remove_helper(network, node, Helper::MintTunnel)
            .await?;
        self.stop_mint(network, node).await
    }

    /// Moves the mint of a paused node to the node's restored data.
    pub(crate) async fn move_mint(&self, network: &str, node: &NodeSpec) -> Result<()> {
        if node.cashu {
            let spec = mint_spec(node)?;
            return self
                .runtime
                .replace_helper_data(network, &node.name, Helper::Mint, spec)
                .await;
        }
        for helper in [Helper::MintTunnel, Helper::Mint] {
            self.runtime
                .remove_helper(network, &node.name, helper)
                .await?;
        }
        Ok(())
    }

    /// Why a mint stopped. Only its own final error, because other lines of its log could contain
    /// secrets.
    async fn mint_error(&self, network: &str, node: &str) -> String {
        let logs = self.runtime.helper_logs(network, node, Helper::Mint, 20);
        let logs: String = logs
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .flatten()
            .collect();
        let reason = logs.lines().rev().find_map(|l| l.strip_prefix("Error: "));
        match reason {
            Some(reason) => format!("the Cashu mint stopped: {}", reason.trim()),
            None => "the Cashu mint is not running".into(),
        }
    }

    pub async fn cashu(&self, network: &str, node: &str) -> Result<CashuMint> {
        let enabled = self.store.load(network)?.node(node)?.cashu;
        let port = self
            .runtime
            .helper_port(network, node, Helper::Mint)
            .await?;
        let public_url = match self
            .runtime
            .helper_port(network, node, Helper::MintTunnel)
            .await?
        {
            Some(port) => self
                .reachable_host(port)
                .await?
                .map(|host| format!("https://{host}")),
            None => None,
        };
        let is_down =
            enabled && port.is_none() && self.runtime.running_ports(network, node).await?.is_some();
        let error = match is_down {
            true => Some(self.mint_error(network, node).await),
            false => None,
        };
        Ok(CashuMint {
            enabled,
            error,
            url: port.map(|p| format!("http://127.0.0.1:{p}")),
            public_url,
        })
    }

    pub async fn set_cashu(&self, network: &str, node: &str, on: bool) -> Result<()> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        let target = spec.node(node)?;
        mint_spec(target)?;
        if on && self.runtime.running_ports(network, node).await?.is_some() {
            if let Err(error) = self.until_shutdown(self.start_mint(network, target)).await {
                self.stop_mint(network, node).await?;
                return Err(error);
            }
        } else if !on {
            self.turn_off_mint(network, node).await?;
        }
        let updated = self.store.update(network, |spec| {
            let target = spec
                .nodes
                .iter_mut()
                .find(|n| n.name == node)
                .ok_or_else(|| Error::invalid("node no longer exists"))?;
            target.cashu = on;
            Ok(())
        });
        if updated.is_err() && on && !target.cashu {
            self.stop_mint(network, node).await?;
        }
        updated
    }

    /// A separate, opt-in tunnel publishes only the mint's HTTP endpoint.
    pub async fn set_cashu_tunnel(&self, network: &str, node: &str, on: bool) -> Result<()> {
        let _guard = self.change(network).await;
        self.store.load(network)?.node(node)?;
        if !on {
            return self
                .runtime
                .remove_helper(network, node, Helper::MintTunnel)
                .await;
        }
        let mint = self.cashu(network, node).await?;
        if !mint.enabled || mint.url.is_none() {
            return Err(Error::invalid("start the Cashu mint first"));
        }
        if mint.public_url.is_some() {
            return Ok(());
        }
        // One that is still running never became reachable, for instance after an interruption.
        self.runtime
            .remove_helper(network, node, Helper::MintTunnel)
            .await?;
        let helper = HelperSpec {
            image: tunnel::IMAGE,
            entrypoint: None,
            cmd: tunnel::http_command(&Helper::Mint.host(node), PORT),
            env: vec![],
            port: Some(tunnel::STATUS_PORT),
            volume: None,
        };
        self.runtime
            .start_helper(network, node, Helper::MintTunnel, helper)
            .await?;
        let result = self
            .until_shutdown(wait_for("the Cashu tunnel", TUNNEL_TIMEOUT, || async {
                self.ensure_helper(network, node, Helper::MintTunnel)
                    .await?;
                Ok(self.cashu(network, node).await?.public_url)
            }))
            .await;
        if result.is_err() {
            self.runtime
                .remove_helper(network, node, Helper::MintTunnel)
                .await?;
        }
        result.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mint_follows_the_volume_even_after_a_rename() {
        for kind in [NodeKind::Lnd, NodeKind::Cln] {
            let mut node = NodeSpec::new("shop", kind);
            node.volume = Some("alice".into());
            let spec = mint_spec(&node).unwrap();
            assert_eq!(spec.volume, Some(("alice", "/node")));
            assert_eq!(spec.port, Some(PORT));
            assert_eq!(spec.env[0], "NODE=shop");
            assert_eq!(spec.env.len(), 2);
        }
    }

    #[test]
    fn public_access_targets_only_the_mint() {
        let host = Helper::Mint.host("alice");
        let command = tunnel::http_command(&host, PORT);
        assert_eq!(command.last().unwrap(), "http://alice--mint:8085");
        assert_ne!(
            Helper::MintTunnel.host("alice"),
            Helper::Tunnel.host("alice")
        );
    }
}

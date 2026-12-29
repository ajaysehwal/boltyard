//! One CDK mint per regtest Lightning node. Its seed and SQLite database live
//! in the node volume so backups and restores cannot split the pair.
use super::{Engine, START_TIMEOUT, TUNNEL_TIMEOUT, tunnel, wait_for};
use boltyard_core::{Error, NodeKind, NodeSpec, Result};
use boltyard_runtime::{Helper, HelperSpec};
use serde::Serialize;
use ts_rs::TS;

pub(crate) const IMAGE: &str = "cashubtc/mintd:0.18.9";
const PORT: u16 = 8085;

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct CashuMint {
    pub enabled: bool,
    pub url: Option<String>,
    pub public_url: Option<String>,
}

// Only file names reach Docker's arguments. Generate the seed inside the
// volume, never in the desktop app or in a network file. Refuse partial data.
const START: &str = r#"set -eu
umask 077
mkdir -p /node/boltyard-cashu
cd /node/boltyard-cashu
if [ ! -f seed ]; then
    test ! -e initialized
    test ! -e cdk-mintd.sqlite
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
if [ ! -f initialized ]; then
    cdk-mintd -w "$PWD" config init --new-mint --file "$PWD/next.toml"
    touch initialized
else
    test -s cdk-mintd.sqlite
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
    pub(crate) async fn stop_mint(&self, network: &str, node: &str) -> Result<()> {
        self.runtime
            .remove_helper(network, node, Helper::MintTunnel)
            .await?;
        self.runtime.stop_helper(network, node, Helper::Mint).await
    }

    pub(crate) async fn start_mint(&self, network: &str, node: &NodeSpec) -> Result<()> {
        let name = &node.name;
        self.runtime
            .start_helper(network, name, Helper::Mint, mint_spec(node)?)
            .await?;
        let client = reqwest::Client::new();
        wait_for("the Cashu mint", START_TIMEOUT, || async {
            let Some(port) = self.runtime.helper_port(network, name, Helper::Mint).await? else {
                // Never forward mint logs, which could contain credential material.
                return Err(Error::node(
                    name,
                    "Cashu mint exited during startup. Check the Lightning node and its configuration.",
                ));
            };
            let response = client
                .get(format!("http://127.0.0.1:{port}/v1/info"))
                .send()
                .await;
            Ok(response.is_ok_and(|r| r.status().is_success()).then_some(()))
        }).await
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
            Some(port) => tunnel::host(port)
                .await?
                .map(|host| format!("https://{host}")),
            None => None,
        };
        Ok(CashuMint {
            enabled,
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
            self.stop_mint(network, node).await?;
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

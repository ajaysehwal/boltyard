//! One CDK mint per regtest Lightning node. Its seed and SQLite database live
//! in the node volume so backups and restores cannot split the pair.
use super::{Engine, services::Service};
use boltyard_core::{Error, NodeKind, NodeSpec, Result};
use boltyard_runtime::{Helper, HelperSpec};
use serde::Serialize;
use ts_rs::TS;

const IMAGE: &str = "cashubtc/mintd:0.18.9";
const PORT: u16 = 8085;

pub(crate) const SERVICE: Service = Service {
    name: "the Cashu mint",
    helper: Helper::Mint,
    tunnel: Helper::MintTunnel,
    image: IMAGE,
    port: PORT,
    probe: "/v1/info",
    spec: mint_spec,
    setting: |node| &mut node.cashu,
};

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
    pub async fn cashu(&self, network: &str, node: &str) -> Result<CashuMint> {
        let state = self.service(network, node, &SERVICE).await?;
        Ok(CashuMint {
            enabled: state.enabled,
            url: state.url,
            public_url: state.public_url,
            error: state.error,
        })
    }

    pub async fn set_cashu(&self, network: &str, node: &str, on: bool) -> Result<()> {
        self.set_service(network, node, &SERVICE, on).await
    }

    pub async fn set_cashu_tunnel(&self, network: &str, node: &str, on: bool) -> Result<()> {
        self.set_service_tunnel(network, node, &SERVICE, on).await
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
}

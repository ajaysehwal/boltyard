//! Lightning Terminal runs LND, Faraday and Taproot Assets as one program, with a web interface.
//!
//! Its LND is an ordinary one, so everything about channels and payments is left to that driver.

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use boltyard_core::{
    Capabilities, ContainerSpec, Credential, Driver, Error, LightningNode, NodeAccess, NodeContext,
    Result, WebInterface,
};
use serde::Deserialize;

use crate::lnd::{self, Lnd};

const HTTPS_PORT: u16 = 8443;
/// The web interface once more, without the certificate that browsers warn about.
const HTTP_PORT: u16 = 8444;
/// Well known, like the ones of Bitcoin Core. Lightning Terminal wants at least 8 characters.
const PASSWORD: &str = "boltyard";
/// Where it keeps what is not part of LND, Faraday or Taproot Assets, such as sessions of apps.
pub const LIT_DIR: &str = "/root/.lnd/lit";

pub struct Litd;

#[async_trait]
impl Driver for Litd {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            lnc_built_in: true,
            ..Lnd.capabilities()
        }
    }

    fn container(&self, ctx: &NodeContext<'_>) -> ContainerSpec {
        let mut cmd: Vec<String> = [
            "--network=regtest",
            "--lnd-mode=integrated",
            "--taproot-assets-mode=integrated",
            // These need servers of Lightning Labs, which know nothing about regtest.
            "--loop-mode=disable",
            "--pool-mode=disable",
            "--autopilot.disable",
            // Everything goes into the one volume of the node.
            "--faraday.faradaydir=/root/.lnd/faraday",
            "--taproot-assets.tapddir=/root/.lnd/tapd",
        ]
        .map(String::from)
        .into();
        cmd.extend([
            format!("--lit-dir={LIT_DIR}"),
            format!("--httpslisten=0.0.0.0:{HTTPS_PORT}"),
            format!("--insecure-httplisten=0.0.0.0:{HTTP_PORT}"),
            format!("--uipassword={PASSWORD}"),
        ]);
        let lnd = lnd::options(ctx).into_iter();
        cmd.extend(lnd.map(|option| option.replacen("--", "--lnd.", 1)));
        cmd.extend(ctx.spec.args.iter().cloned());
        let mut container = lnd::container(ctx.spec, cmd);
        container.ports.extend([HTTPS_PORT, HTTP_PORT]);
        container
    }

    async fn connect(&self, name: &str, access: &dyn NodeAccess) -> Result<Arc<dyn LightningNode>> {
        // LND answers first, but fails to pass payments on until Taproot Assets runs as well.
        // The command also fails when LND does, but still says why.
        let command = litcli(LIT_DIR, ["status"]).join(" ") + " || true";
        let status = access.exec(&["sh", "-c", &command]).await;
        let status = status.map_err(|e| Error::unreachable(name, e))?;
        ensure_started(name, &status)?;
        Lnd.connect(name, access).await
    }

    async fn credentials(&self, access: &dyn NodeAccess) -> Result<Vec<Credential>> {
        Lnd.credentials(access).await
    }

    async fn wallet_link(
        &self,
        access: &dyn NodeAccess,
        address: &str,
    ) -> Result<(String, Credential)> {
        Lnd.wallet_link(access, address).await
    }

    fn web(&self, access: &dyn NodeAccess) -> Option<WebInterface> {
        let port = access.host_port(HTTP_PORT).ok()?;
        Some(WebInterface {
            url: format!("http://localhost:{port}"),
            password: PASSWORD.into(),
        })
    }
}

/// Whether a file in the data of a node holds sessions or accounts, which let paired apps use the
/// node. Newer versions have both in `litd.db`, and older ones have a file for each.
pub fn holds_sessions(path: &str) -> bool {
    let files = ["litd.db", "session.db", "accounts.db"];
    path.strip_prefix("lit/regtest/")
        .is_some_and(|name| files.iter().any(|file| name.starts_with(file)))
}

/// A command for a Lightning Terminal that keeps its data in `dir`.
pub fn litcli(dir: &str, args: impl IntoIterator<Item: Into<String>>) -> Vec<String> {
    let program = ["litcli", "--network=regtest"].map(String::from);
    let mut command = Vec::from(program);
    command.push(format!("--basedir={dir}"));
    command.extend(args.into_iter().map(Into::into));
    command
}

/// One of the programs inside Lightning Terminal.
#[derive(Debug, Deserialize)]
pub struct SubServer {
    #[serde(default)]
    pub disabled: bool,
    pub running: bool,
    pub error: String,
}

/// Reads the output of `litcli status`. `None` while there is no complete answer.
pub fn sub_servers(output: &str) -> Option<BTreeMap<String, SubServer>> {
    #[derive(Deserialize)]
    struct Status {
        sub_servers: BTreeMap<String, SubServer>,
    }
    // The command prints a second object after this one.
    let mut objects = serde_json::Deserializer::from_str(output).into_iter::<Status>();
    Some(objects.next()?.ok()?.sub_servers)
}

fn ensure_started(name: &str, status: &str) -> Result<()> {
    let servers =
        sub_servers(status).ok_or_else(|| Error::unreachable(name, "it is still starting"))?;
    let mut waiting = None;
    for (server, state) in servers.iter().filter(|(_, s)| !s.disabled) {
        if !state.error.is_empty() {
            return Err(Error::node(name, format!("{server}: {}", state.error)));
        }
        if !state.running {
            waiting = Some(server);
        }
    }
    match waiting {
        Some(server) => Err(Error::unreachable(
            name,
            format!("{server} is still starting"),
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use boltyard_core::{Chain, NodeKind, NodeSpec};

    use super::*;

    #[test]
    fn options_of_lnd_are_passed_on_and_those_of_the_user_come_last() {
        let mut spec = NodeSpec::new("alice", NodeKind::Litd);
        spec.args.push("--lnd.debuglevel=debug".into());
        let ctx = NodeContext {
            spec: &spec,
            chain: Chain::Regtest,
            bitcoind_host: "bitcoind",
            tor: None,
        };
        let cmd = Litd.container(&ctx).cmd;
        for option in [
            "--lnd.noseedbackup",
            "--lnd.alias=alice",
            "--lnd.keep-failed-payment-attempts",
            "--lnd.externalip=alice:9735",
        ] {
            assert!(cmd.iter().any(|o| o == option), "{option}: {cmd:?}");
        }
        assert_eq!(cmd.last().unwrap(), "--lnd.debuglevel=debug");
    }

    #[test]
    fn only_the_files_with_sessions_hold_them() {
        for path in [
            "litd.db",
            "litd.db-wal",
            "litd.db.1.backup",
            "session.db",
            "accounts.db",
        ] {
            assert!(holds_sessions(&format!("lit/regtest/{path}")), "{path}");
        }
        for path in ["lit/regtest/macaroons.db", "tls.cert", "faraday/litd.db"] {
            assert!(!holds_sessions(path), "{path}");
        }
        assert!(LIT_DIR.ends_with("/lit"));
    }

    #[test]
    fn a_node_is_ready_once_every_part_that_is_on_runs() {
        let check = |running: bool, error: &str| {
            let status = format!(
                r#"{{"sub_servers":{{"lnd":{{"disabled":false,"running":true,"error":""}},
                "loop":{{"disabled":true,"running":false,"error":""}},
                "taproot-assets":{{"disabled":false,"running":{running},"error":"{error}"}}}}}}
                {{"state":"SERVER_ACTIVE"}}"#
            );
            ensure_started("alice", &status)
        };
        assert!(check(true, "").is_ok());
        assert!(matches!(check(false, ""), Err(Error::Unreachable { .. })));
        let failed = check(false, "bad database").unwrap_err();
        assert!(matches!(failed, Error::Node { .. }), "{failed:?}");
        assert!(matches!(
            ensure_started("alice", ""),
            Err(Error::Unreachable { .. })
        ));
    }
}

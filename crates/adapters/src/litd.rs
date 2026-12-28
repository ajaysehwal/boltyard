//! Lightning Terminal runs LND, Faraday and Taproot Assets as one program, with a web interface.
//!
//! Its LND is an ordinary one, so everything about channels and payments is left to that driver.

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use boltyard_core::{
    Capabilities, ConnectInfo, ContainerSpec, Credential, Driver, Error, LightningNode, Login,
    NodeAccess, NodeContext, NodeSpec, Result, Startup, WebInterface,
};
use serde::Deserialize;

use crate::{
    connect,
    lnd::{self, Lnd},
};

const HTTPS_PORT: u16 = 8443;
/// The web interface once more, without the certificate that browsers warn about.
const HTTP_PORT: u16 = 8444;
/// Well known, like the ones of Bitcoin Core. Lightning Terminal wants at least 8 characters.
const PASSWORD: &str = "boltyard";
/// Where it keeps what is not part of LND, Faraday or Taproot Assets, such as sessions of apps.
pub const LIT_DIR: &str = "/root/.lnd/lit";

/// A macaroon of a program that runs next to LND.
struct Macaroon {
    path: &'static str,
    /// What it is called next to the macaroons of LND.
    file: &'static str,
    name: &'static str,
    about: &'static str,
    /// What its variables in a `.env` file start with.
    env: &'static str,
    ask: Option<&'static str>,
}

const MACAROONS: [Macaroon; 3] = [
    Macaroon {
        path: "/root/.lnd/lit/regtest/lit.macaroon",
        file: "lit.macaroon",
        name: "Lightning Terminal",
        about: "Can manage sessions and accounts.",
        env: "LIT",
        ask: Some("/v1/sessions"),
    },
    Macaroon {
        path: "/root/.lnd/tapd/data/regtest/admin.macaroon",
        file: "tapd.macaroon",
        name: "Taproot Assets",
        about: "Can do everything with Taproot Assets.",
        env: "TAPD",
        ask: Some("/v1/taproot-assets/getinfo"),
    },
    Macaroon {
        path: "/root/.lnd/faraday/regtest/faraday.macaroon",
        file: "faraday.macaroon",
        name: "Faraday",
        about: "Can read reports about channels.",
        env: "FARADAY",
        ask: None,
    },
];

pub struct Litd;

#[async_trait]
impl Driver for Litd {
    fn capabilities(&self, spec: &NodeSpec) -> Capabilities {
        Capabilities {
            lnc_built_in: true,
            ..Lnd.capabilities(spec)
        }
    }

    fn startup(&self) -> Startup {
        let mut options: Vec<String> = [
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
        options.extend([
            format!("--lit-dir={LIT_DIR}"),
            format!("--httpslisten=0.0.0.0:{HTTPS_PORT}"),
            format!("--insecure-httplisten=0.0.0.0:{HTTP_PORT}"),
            format!("--uipassword={PASSWORD}"),
        ]);
        let of_lnd = |option: &str| option.replacen("--", "--lnd.", 1);
        options.extend(lnd::options().iter().map(|option| of_lnd(option)));
        let own = [
            ("--network", "regtest"),
            ("--lnd-mode", "integrated"),
            ("--faraday.faradaydir", "/root/.lnd/faraday"),
            ("--taproot-assets.tapddir", "/root/.lnd/tapd"),
            ("--lit-dir", LIT_DIR),
            ("--httpslisten", ":8443"),
            ("--insecure-httplisten", ":8444"),
            ("--uipassword", PASSWORD),
        ];
        let mut required = own.map(|(option, end)| (option.into(), end)).to_vec();
        required.extend(lnd::required().map(|(option, end)| (of_lnd(option), end)));
        Startup {
            program: "litd",
            options,
            required,
        }
    }

    fn container(&self, ctx: &NodeContext<'_>) -> Result<ContainerSpec> {
        let options = crate::options(ctx.spec, ctx.bitcoind_host)?;
        let mut cmd = lnd::with_tor(options, ctx.tor, "--lnd.");
        cmd.extend(ctx.spec.args.iter().cloned());
        let mut container = lnd::container(ctx.spec, cmd);
        container.ports.extend([HTTPS_PORT, HTTP_PORT]);
        Ok(container)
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

    async fn connect_info(&self, access: &dyn NodeAccess) -> Result<ConnectInfo> {
        let mut info = Lnd.connect_info(access).await?;
        let (grpc, rest) = (&info.addresses[0].value, &info.addresses[1].value);
        for macaroon in MACAROONS {
            // Each program can be turned off, and then has none.
            let Ok(content) = access.read_file(macaroon.path).await else {
                continue;
            };
            let hex = hex::encode(&content);
            info.logins.push(Login {
                name: macaroon.name.into(),
                about: macaroon.about.into(),
                links: Vec::new(),
                env: connect::env(&[
                    (&format!("{}_GRPC_HOST", macaroon.env), grpc),
                    (&format!("{}_REST_URL", macaroon.env), rest),
                    (&format!("{}_MACAROON_HEX", macaroon.env), &hex),
                    (
                        &format!("{}_TLS_CERT_BASE64", macaroon.env),
                        info.certificates[0].format("Base64").unwrap_or_default(),
                    ),
                ]),
                curl: macaroon.ask.map(|path| lnd::curl(rest, &hex, path)),
                secrets: vec![connect::binary("Macaroon", macaroon.file, content)],
            });
        }
        // The port of the web interface serves every gRPC API too, with a certificate of its own.
        let https = connect::address(access, "All APIs (gRPC)", "", "127.0.0.1", HTTPS_PORT)?;
        info.addresses.push(https);
        let cert = access.read_file(&format!("{LIT_DIR}/tls.cert")).await?;
        let label = "TLS certificate of the web interface";
        let cert = connect::pem(label, "lit-tls.cert", cert);
        info.certificates.push(cert);
        Ok(info)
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
    use boltyard_core::{NodeKind, NodeSpec};

    use super::*;

    #[test]
    fn options_of_lnd_are_passed_on_and_those_of_the_user_come_last() {
        let mut spec = NodeSpec::new("alice", NodeKind::Litd);
        spec.args.push("--lnd.debuglevel=debug".into());
        let ctx = NodeContext {
            spec: &spec,
            bitcoind_host: "bitcoind",
            tor: None,
        };
        let cmd = Litd.container(&ctx).unwrap().cmd;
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

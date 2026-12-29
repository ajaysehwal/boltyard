//! An LNDhub on top of an LND node: accounts that share its channels, for wallets that use the
//! LNDhub API, such as ZEUS and BlueWallet.
//!
//! The server is `lndhub.py`, because LndHub.go cannot pay with LND 0.21 or newer. It runs in a
//! plain Python image and needs nothing else.

use std::time::Duration;

use boltyard_core::{Error, NodeKind, NodeSpec, Result};
use boltyard_runtime::{Helper, HelperSpec};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::time::timeout;
use ts_rs::TS;

use super::{Engine, services::Service};

const IMAGE: &str = "python:3.14-alpine";
const PORT: u16 = 3000;
const SERVER: &str = include_str!("lndhub.py");
/// Where the hub takes orders from Boltyard. Only programs in its own container get there.
const ADMIN: &str = "http://127.0.0.1:3001";
/// Longer than the hub waits for LND.
const ORDER_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) const SERVICE: Service = Service {
    name: "the LNDhub",
    helper: Helper::LndHub,
    tunnel: Helper::LndHubTunnel,
    image: IMAGE,
    port: PORT,
    probe: "/",
    spec: hub_spec,
    setting: |node| &mut node.lndhub,
};

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct LndHub {
    pub enabled: bool,
    pub url: Option<String>,
    /// Only once it works, which takes about half a minute.
    pub public_url: Option<String>,
    /// Why it does not run, although its node does.
    pub error: Option<String>,
    /// Empty while it does not run.
    pub accounts: Vec<HubAccount>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct HubAccount {
    pub login: String,
    /// Empty if a wallet created it.
    pub label: String,
    /// Can be below zero for a moment, or after a payment that cost more than expected.
    #[ts(type = "number")]
    pub balance_sat: i64,
    /// What wallets import. Whoever has it can spend the balance.
    pub link: String,
    /// The same with the public address.
    pub public_link: Option<String>,
}

#[derive(Deserialize)]
struct Account {
    login: String,
    password: String,
    label: String,
    balance_sat: i64,
}

fn hub_spec(node: &NodeSpec) -> Result<HelperSpec<'_>> {
    if node.kind != NodeKind::Lnd {
        return Err(Error::invalid("an LNDhub needs LND"));
    }
    Ok(HelperSpec {
        image: IMAGE,
        entrypoint: Some(vec!["python3".into(), "-c".into()]),
        cmd: vec![SERVER.into()],
        env: vec![format!("NODE={}", node.name)],
        port: Some(PORT),
        volume: Some((node.volume(), "/node")),
    })
}

fn link(login: &str, password: &str, url: &str) -> String {
    format!("lndhub://{login}:{password}@{url}")
}

impl Engine {
    pub async fn lndhub(&self, network: &str, node: &str) -> Result<LndHub> {
        let state = self.service(network, node, &SERVICE).await?;
        let mut hub = LndHub {
            enabled: state.enabled,
            url: state.url,
            public_url: state.public_url,
            error: state.error,
            accounts: Vec::new(),
        };
        if let Some(url) = &hub.url {
            let accounts: Vec<Account> = self.order(network, node, "/accounts", None).await?;
            let public = hub.public_url.as_deref();
            hub.accounts = accounts
                .into_iter()
                .map(|a| HubAccount {
                    link: link(&a.login, &a.password, url),
                    public_link: public.map(|url| link(&a.login, &a.password, url)),
                    login: a.login,
                    label: a.label,
                    balance_sat: a.balance_sat,
                })
                .collect();
        }
        Ok(hub)
    }

    pub async fn set_lndhub(&self, network: &str, node: &str, on: bool) -> Result<()> {
        self.set_service(network, node, &SERVICE, on).await
    }

    pub async fn set_lndhub_tunnel(&self, network: &str, node: &str, on: bool) -> Result<()> {
        self.set_service_tunnel(network, node, &SERVICE, on).await
    }

    /// Creates an account without any sats, and returns its login.
    pub async fn add_hub_account(&self, network: &str, node: &str, label: &str) -> Result<String> {
        #[derive(Deserialize)]
        struct Created {
            login: String,
        }
        let order = json!({ "label": label });
        let created: Created = self.order(network, node, "/accounts", Some(&order)).await?;
        Ok(created.login)
    }

    /// Adds sats to an account without a payment. The node has to have the channels to spend them.
    pub async fn fund_hub_account(
        &self,
        network: &str,
        node: &str,
        login: &str,
        sats: u64,
    ) -> Result<()> {
        let order = json!({ "login": login, "sats": sats });
        let _: Value = self.order(network, node, "/fund", Some(&order)).await?;
        Ok(())
    }

    async fn order<T: DeserializeOwned>(
        &self,
        network: &str,
        node: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T> {
        #[derive(Deserialize)]
        struct Refused {
            message: String,
        }
        self.store.load(network)?.node(node)?;
        let running = self
            .runtime
            .is_helper_running(network, node, Helper::LndHub);
        if !running.await? {
            return Err(Error::invalid(format!("start the LNDhub of {node} first")));
        }
        let url = format!("{ADMIN}{path}");
        let body = body.map(|b| format!("--post-data={b}"));
        let mut command = vec!["wget", "-qO-"];
        command.extend(body.as_deref());
        command.push(&url);
        let asked = self
            .runtime
            .helper_exec(network, node, Helper::LndHub, &command);
        let answer = timeout(ORDER_TIMEOUT, asked)
            .await
            .map_err(|_| Error::Timeout("the LNDhub to answer".into()))??;
        if let Ok(refused) = serde_json::from_str::<Refused>(&answer) {
            return Err(Error::invalid(refused.message));
        }
        serde_json::from_str(&answer)
            .map_err(|_| Error::node(node, "the LNDhub gave an unexpected answer"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_follows_the_volume_even_after_a_rename() {
        let mut node = NodeSpec::new("shop", NodeKind::Lnd);
        node.volume = Some("alice".into());
        let spec = hub_spec(&node).unwrap();
        assert_eq!(spec.volume, Some(("alice", "/node")));
        assert_eq!(spec.env, ["NODE=shop"]);
        assert!(hub_spec(&NodeSpec::new("bob", NodeKind::Cln)).is_err());
    }

    #[test]
    fn links_are_the_ones_that_wallets_read() {
        let link = link("ab12", "cd34", "http://127.0.0.1:3000");
        assert_eq!(link, "lndhub://ab12:cd34@http://127.0.0.1:3000");
    }
}

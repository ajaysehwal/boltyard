use std::collections::BTreeMap;

use boltyard_core::{
    ConnectInfo, ContainerSpec, Credential, Error, Login, NodeAccess, NodeSpec, Result, Startup,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::{connect, http};

pub const RPC_PORT: u16 = 18443;
/// Where other Bitcoin nodes, and wallets that work like one, connect.
const P2P_PORT: u16 = 18444;
pub const ZMQ_BLOCK_PORT: u16 = 28334;
pub const ZMQ_TX_PORT: u16 = 28335;
/// Fixed on purpose: the RPC port is only published on loopback and only ever serves regtest.
pub const RPC_USER: &str = "boltyard";
pub const RPC_PASSWORD: &str = "boltyard";

const WALLET: &str = "boltyard";

pub fn startup() -> Startup {
    let mut options: Vec<String> = [
        "-regtest",
        "-server",
        "-txindex",
        "-rpcbind=0.0.0.0",
        "-rpcallowip=0.0.0.0/0",
        "-fallbackfee=0.00001",
        // Every Lightning node keeps connections open, and the default of 16 runs out quickly.
        "-rpcthreads=16",
        "-rpcworkqueue=256",
        "-rpcuser={{rpcUser}}",
        "-rpcpassword={{rpcPass}}",
    ]
    .map(String::from)
    .into();
    options.extend([
        format!("-zmqpubrawblock=tcp://0.0.0.0:{ZMQ_BLOCK_PORT}"),
        format!("-zmqpubrawtx=tcp://0.0.0.0:{ZMQ_TX_PORT}"),
        // Eclair only takes the hash of a block.
        format!("-zmqpubhashblock=tcp://0.0.0.0:{ZMQ_BLOCK_PORT}"),
    ]);
    let required = [
        ("-regtest", ""),
        ("-server", ""),
        ("-rpcbind", ""),
        ("-rpcallowip", ""),
        ("-rpcuser", RPC_USER),
        ("-rpcpassword", RPC_PASSWORD),
        ("-zmqpubrawblock", ":28334"),
        ("-zmqpubrawtx", ":28335"),
    ];
    Startup {
        program: "bitcoind",
        options,
        required: required.map(|(o, end)| (o.into(), end)).into(),
    }
}

/// The miner and faucet of a network.
pub struct Bitcoind {
    name: String,
    url: String,
    http: reqwest::Client,
}

impl Bitcoind {
    /// Fails if the node has a startup command that cannot work.
    pub fn container(spec: &NodeSpec) -> Result<ContainerSpec> {
        let mut cmd = crate::options(spec, &spec.name)?;
        cmd.extend(spec.args.iter().cloned());
        Ok(ContainerSpec {
            image: crate::image(spec),
            entrypoint: None,
            cmd,
            env: BTreeMap::clone(&spec.env),
            ports: vec![RPC_PORT, P2P_PORT, ZMQ_BLOCK_PORT, ZMQ_TX_PORT],
            data_dir: "/home/bitcoin/.bitcoin".into(),
        })
    }

    pub fn connect_info(access: &dyn NodeAccess) -> Result<ConnectInfo> {
        const HOST: &str = "127.0.0.1";
        let address = |label, scheme, port| connect::address(access, label, scheme, HOST, port);
        let rpc = address("RPC", "http://", RPC_PORT)?;
        let blocks = address("ZMQ blocks", "tcp://", ZMQ_BLOCK_PORT)?;
        let transactions = address("ZMQ transactions", "tcp://", ZMQ_TX_PORT)?;
        let mut addresses = vec![rpc.clone(), blocks.clone(), transactions.clone()];
        // A node that has been running since before an update does not publish it yet.
        addresses.extend(address("Peer address", "", P2P_PORT).ok());
        let login = format!("{RPC_USER}:{RPC_PASSWORD}");
        let link = rpc.value.replacen("://", &format!("://{login}@"), 1);
        let ask = r#"{"method":"getblockchaininfo"}"#;
        Ok(ConnectInfo {
            addresses,
            logins: vec![Login {
                name: "Full".into(),
                about: "Can do everything, including mining.".into(),
                secrets: vec![
                    connect::text("RPC user", None, RPC_USER),
                    connect::text("RPC password", None, RPC_PASSWORD),
                ],
                links: vec![Credential::new("RPC URL with login", link)],
                env: connect::env(&[
                    ("BITCOIN_NETWORK", "regtest"),
                    ("BITCOIN_RPC_URL", &rpc.value),
                    ("BITCOIN_RPC_USER", RPC_USER),
                    ("BITCOIN_RPC_PASSWORD", RPC_PASSWORD),
                    ("BITCOIN_ZMQ_BLOCK", &blocks.value),
                    ("BITCOIN_ZMQ_TX", &transactions.value),
                ]),
                curl: Some(format!("curl --user {login} --data '{ask}' {}", rpc.value)),
            }],
            ..ConnectInfo::default()
        })
    }

    /// Connects and makes sure the mining wallet is loaded. Fails while bitcoind is starting.
    pub async fn connect(name: &str, access: &dyn NodeAccess) -> Result<Self> {
        let this = Self {
            name: name.into(),
            url: format!("http://127.0.0.1:{}", access.host_port(RPC_PORT)?),
            http: http::plain_client(name)?,
        };
        let loaded: Vec<String> = this.call("", "listwallets", json!([])).await?;
        if !loaded.iter().any(|w| w == WALLET) {
            let load: Result<Value> = this.call("", "loadwallet", json!([WALLET, true])).await;
            if load.is_err() {
                let args = json!({ "wallet_name": WALLET, "load_on_startup": true });
                let created: Result<Value> = this.call("", "createwallet", args).await;
                // Another call may be creating it right now, and then the next attempt finds it.
                created.map_err(|e| Error::unreachable(name, e))?;
            }
        }
        Ok(this)
    }

    async fn call<T: DeserializeOwned>(
        &self,
        path: &str,
        method: &str,
        params: Value,
    ) -> Result<T> {
        let body = json!({ "jsonrpc": "2.0", "id": 0, "method": method, "params": params });
        let response = self
            .http
            .post(format!("{}{path}", self.url))
            .basic_auth(RPC_USER, Some(RPC_PASSWORD))
            .json(&body)
            .send()
            .await
            .map_err(|e| Error::unreachable(&self.name, e))?;
        let mut reply: Value = response
            .json()
            .await
            .map_err(|e| Error::unreachable(&self.name, e))?;
        if let Some(error) = reply.get("error").filter(|e| !e.is_null()) {
            let message = error["message"].as_str().unwrap_or("unknown error");
            // -28: still loading the block index.
            return Err(match error["code"].as_i64() {
                Some(-28) => Error::unreachable(&self.name, message),
                _ => Error::node(&self.name, format!("{method}: {message}")),
            });
        }
        serde_json::from_value(reply["result"].take()).map_err(|e| Error::node(&self.name, e))
    }

    async fn wallet<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<T> {
        self.call(&format!("/wallet/{WALLET}"), method, params)
            .await
    }

    pub async fn height(&self) -> Result<u32> {
        self.call("", "getblockcount", json!([])).await
    }

    /// Whether the network's own wallet has never received anything.
    pub async fn is_new_wallet(&self) -> Result<bool> {
        let info: Value = self.wallet("getwalletinfo", json!([])).await?;
        Ok(info["txcount"] == 0)
    }

    /// Mines blocks to the network's own wallet and returns the new height.
    pub async fn mine(&self, blocks: u32) -> Result<u32> {
        let address: String = self.wallet("getnewaddress", json!([])).await?;
        let _: Vec<String> = self
            .call("", "generatetoaddress", json!([blocks, address]))
            .await?;
        self.height().await
    }

    /// Whether an output, given as `txid:index`, exists and nothing spends it. Transactions that are
    /// not in a block yet count too.
    pub async fn is_unspent(&self, outpoint: &str) -> Result<bool> {
        let (txid, index) = outpoint
            .split_once(':')
            .and_then(|(txid, index)| Some((txid, index.parse::<u32>().ok()?)))
            .ok_or_else(|| Error::invalid(format!("`{outpoint}` is not an outpoint")))?;
        let output: Option<Value> = self
            .call("", "gettxout", json!([txid, index, true]))
            .await?;
        Ok(output.is_some())
    }

    pub async fn balance_sat(&self) -> Result<u64> {
        let btc: f64 = self.wallet("getbalance", json!([])).await?;
        Ok((btc * 1e8).round() as u64)
    }

    pub async fn send(&self, address: &str, amount_sat: u64) -> Result<String> {
        // Formatted by hand because a float cannot represent every satoshi amount exactly.
        let amount = format!(
            "{}.{:08}",
            amount_sat / 100_000_000,
            amount_sat % 100_000_000
        );
        self.wallet("sendtoaddress", json!([address, amount])).await
    }
}

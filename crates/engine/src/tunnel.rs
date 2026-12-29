//! Temporary public addresses for nodes, so that a phone can use them from anywhere.
//!
//! These are Cloudflare quick tunnels: they need no account, and end when their container does.
//! Cloudflare decrypts the traffic on the way, which is acceptable only because this is regtest.

use std::time::Duration;

use boltyard_core::{Credential, Error, Result};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const IMAGE: &str = "cloudflare/cloudflared:2026.12.2";
/// Where the tunnel reports its own state, inside its container.
pub const STATUS_PORT: u16 = 2000;

/// How to reach a node from outside this computer.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct Tunnel {
    /// The node's REST API.
    pub url: String,
    /// Address and secret in one, in the form that mobile wallets scan.
    pub link: String,
    pub secret: Credential,
}

pub fn http_command(node: &str, port: u16) -> Vec<String> {
    args(format!("http://{node}:{port}"), false)
}

pub fn command(node: &str, port: u16) -> Vec<String> {
    args(format!("https://{node}:{port}"), true)
}

fn args(url: String, self_signed: bool) -> Vec<String> {
    let mut command = vec!["tunnel".into()];
    if self_signed {
        command.push("--no-tls-verify".into());
    }
    command.extend([
        "--metrics".into(),
        format!("0.0.0.0:{STATUS_PORT}"),
        "--url".into(),
        url,
    ]);
    command
}

/// What Cloudflare answers for an address that leads nowhere yet.
const NOT_CONNECTED: u16 = 530;

fn client() -> reqwest::ClientBuilder {
    reqwest::Client::builder().timeout(Duration::from_secs(5))
}

/// Whether the public address works yet, which takes about half a minute.
///
/// This asks Cloudflare directly instead of looking the name up. A lookup that comes too early
/// would make this computer and its router remember for a while that the name does not exist.
pub async fn is_reachable(host: &str) -> bool {
    let Ok(mut edges) = tokio::net::lookup_host("trycloudflare.com:443").await else {
        return false;
    };
    let Some(http) = edges
        .next()
        .and_then(|edge| client().resolve(host, edge).build().ok())
    else {
        return false;
    };
    let reply = http.get(format!("https://{host}/")).send().await;
    // Any other answer, even an error, comes from the node.
    reply.is_ok_and(|r| r.status().as_u16() != NOT_CONNECTED)
}

/// The public host name, or `None` while the tunnel is still connecting.
pub async fn host(status_port: u16) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct QuickTunnel {
        hostname: String,
    }
    let http = client()
        .build()
        .map_err(|e| Error::Runtime(e.to_string()))?;
    let get = async |path| {
        let url = format!("http://127.0.0.1:{status_port}/{path}");
        http.get(url).send().await?.error_for_status()
    };
    // Both fail until the tunnel is up.
    let (Ok(_), Ok(reply)) = (get("ready").await, get("quicktunnel").await) else {
        return Ok(None);
    };
    let Ok(QuickTunnel { hostname }) = reply.json().await else {
        return Ok(None);
    };
    let host = hostname.trim_start_matches("https://").to_owned();
    Ok(Some(host).filter(|h| !h.is_empty()))
}

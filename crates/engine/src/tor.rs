//! Onion addresses for nodes, so that wallets and other nodes can reach them over Tor.
//!
//! Every node that uses Tor gets a Tor process of its own next to it. The node registers its own
//! address for peers there, as it would in production. The one for its API is set up here, because
//! nodes leave that to their operator.

use boltyard_core::{Credential, TorAccess};
use serde::Serialize;
use ts_rs::TS;

/// Built on first use from Alpine's own package. Change the tag together with the Dockerfile.
pub const IMAGE: &str = "boltyard/tor:1";
pub const DOCKERFILE: &str = "FROM alpine:3.23\nRUN apk add --no-cache tor\n";

pub const SOCKS_PORT: u16 = 9050;
const CONTROL_PORT: u16 = 9051;
/// Protects nothing: it is needed only because Tor refuses remote control without one, and the
/// port can be reached only from inside the network.
const PASSWORD: &str = "boltyard";

/// Where the node's volume is mounted. The keys are kept there, so the address of a node lasts as
/// long as its wallet does.
pub const NODE_DIR: &str = "/node";
/// Prints the address, or fails until there is one and the node can use Tor.
pub const ADDRESS: &[&str] = &[
    "sh",
    "-c",
    "nc -z 127.0.0.1 9051 && cat /node/boltyard-tor/hostname",
];

/// Nodes ask Tor to forward their traffic to its own loopback interface, because it normally runs
/// next to them. From there it is passed on by name, which also survives a new container address.
/// The part in the middle records which addresses Tor has published.
const SCRIPT: &str = r#"
for port in "$PEER_PORT" "$API_PORT"; do
    nc -lk -s 127.0.0.1 -p "$port" -e nc "$NODE" "$port" &
done
(
    until nc -z 127.0.0.1 "$CONTROL_PORT"; do sleep 0.1; done
    { printf 'AUTHENTICATE "%s"\r\nSETEVENTS HS_DESC\r\n' "$PASSWORD"; exec sleep 2147483647; } |
        nc 127.0.0.1 "$CONTROL_PORT" > /tmp/events
) &
mkdir -p -m 700 /node/boltyard-tor
touch /tmp/torrc
exec tor -f /tmp/torrc \
    --DataDirectory /tmp/tor \
    --SocksPort "0.0.0.0:$SOCKS_PORT" \
    --ControlPort "0.0.0.0:$CONTROL_PORT" \
    --HashedControlPassword "$(tor --quiet --hash-password "$PASSWORD" | tail -n 1)" \
    --HiddenServiceDir /node/boltyard-tor \
    --HiddenServicePort "$API_PORT 127.0.0.1:$API_PORT"
"#;

/// How to reach a node over Tor.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct Tor {
    /// The node's REST API.
    pub url: String,
    /// Address and secret in one, in the form that mobile wallets scan.
    pub link: String,
    pub secret: Credential,
    /// `pubkey@host:port`, for opening channels to it.
    pub peer: Option<String>,
    /// A proxy on this computer through which other software can use Tor.
    pub socks: String,
}

pub fn command() -> Vec<String> {
    ["sh", "-c", SCRIPT].map(String::from).into()
}

pub fn env(node: &str, peer_port: u16, api_port: u16) -> Vec<String> {
    vec![
        format!("NODE={node}"),
        format!("PEER_PORT={peer_port}"),
        format!("API_PORT={api_port}"),
        format!("SOCKS_PORT={SOCKS_PORT}"),
        format!("CONTROL_PORT={CONTROL_PORT}"),
        format!("PASSWORD={PASSWORD}"),
    ]
}

pub fn access(host: &str) -> TorAccess<'_> {
    TorAccess {
        host,
        socks_port: SOCKS_PORT,
        control_port: CONTROL_PORT,
        password: PASSWORD,
    }
}

/// A command that succeeds once Tor has published an address, given as `host:port`.
///
/// Trying the address instead would be a mistake: after a lookup that comes too early, Tor does not
/// look again for minutes.
pub fn is_published(address: &str) -> [String; 4] {
    let id = address.split('.').next().unwrap_or_default();
    let event = format!("HS_DESC UPLOADED {id} ");
    ["grep".into(), "-q".into(), event, "/tmp/events".into()]
}

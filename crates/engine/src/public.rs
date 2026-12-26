//! What differs on a public chain, where nobody here can mine blocks or give coins away.

use std::sync::atomic::{AtomicBool, Ordering};

use boltyard_core::{Channel, Error, NetworkSpec, Result};

use crate::{Engine, P2P_PORT, SETTLE_TIMEOUT, lightning_driver, lock, wait_for};

/// Splits `pubkey@host:port`, which is how nodes are given to others. The port can be left out.
fn parse_peer(text: &str) -> Result<(&str, String)> {
    let parsed = text.trim().split_once('@').filter(|(pubkey, host)| {
        let is_key = pubkey.len() == 66
            && pubkey.starts_with("0")
            && pubkey.bytes().all(|b| b.is_ascii_hexdigit());
        is_key && !host.is_empty() && !host.contains(char::is_whitespace)
    });
    let Some((pubkey, host)) = parsed else {
        return Err(Error::invalid(format!(
            "`{text}` is neither a node of this network nor an address like `02ab…@host:{P2P_PORT}`"
        )));
    };
    let port = host.rsplit_once(':').map(|(_, port)| port);
    Ok(match port.is_some_and(|p| p.parse::<u16>().is_ok()) {
        true => (pubkey, host.into()),
        false => (pubkey, format!("{host}:{P2P_PORT}")),
    })
}

impl Engine {
    /// An address of a node's own wallet, for coins from anywhere.
    pub async fn new_address(&self, network: &str, node: &str) -> Result<String> {
        let spec = self.store.load(network)?;
        self.node(&spec, node).await?.new_address().await
    }

    /// The words that restore a running node's on-chain wallet. They do not restore its channels.
    pub async fn seed_phrase(&self, network: &str, node: &str) -> Result<String> {
        let spec = self.store.load(network)?;
        let node = spec.node(node)?;
        let ports = self.ports(network, &node.name).await?;
        let access = self.access(&spec, &node.name, &ports);
        let words = lightning_driver(node)?.seed_phrase(&access).await?;
        words.ok_or_else(|| Error::invalid(format!("`{}` has no seed phrase", node.name)))
    }

    /// Opens a channel to a node of this network or to any other, and returns once its funding
    /// transaction exists. It is pending until the chain confirms that.
    pub(crate) async fn open_public_channel(
        &self,
        spec: &NetworkSpec,
        from: &str,
        to: &str,
        capacity_sat: u64,
    ) -> Result<Channel> {
        let source = self.node(spec, from).await?;
        let (pubkey, address) = match spec.node(to) {
            Ok(_) if from == to => {
                return Err(Error::invalid("a node cannot open a channel to itself"));
            }
            Ok(target) => {
                let info = self.node(spec, to).await?.info().await?;
                let address = self.peer_address(&spec.name, spec.node(from)?, &target.name);
                (info.pubkey, address.await?)
            }
            Err(_) => {
                let (pubkey, address) = parse_peer(to)?;
                (pubkey.to_lowercase(), address)
            }
        };
        let _turn = lock(&self.opening, &spec.name).await;
        let known: Vec<_> = source.channels().await?.into_iter().map(|c| c.id).collect();
        source
            .open_channel(&pubkey, &address, capacity_sat, 0)
            .await?;
        // The other node can still refuse, and then the channel disappears again.
        let seen = AtomicBool::new(false);
        wait_for("the funding transaction", SETTLE_TIMEOUT, || async {
            let mut channels = source.channels().await?.into_iter();
            match channels.find(|c| c.peer_pubkey == pubkey && !known.contains(&c.id)) {
                Some(channel) => {
                    seen.store(true, Ordering::Relaxed);
                    Ok(channel.funding_outpoint.is_some().then_some(channel))
                }
                None if seen.load(Ordering::Relaxed) => Err(Error::node(
                    from,
                    "the other node refused the channel. The log says why",
                )),
                None => Ok(None),
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peers_are_read_with_and_without_a_port() {
        let key = format!("02{}", "ab".repeat(32));
        for (host, address) in [
            ("45.79.52.207:9735", "45.79.52.207:9735"),
            ("node.example:19735", "node.example:19735"),
            ("node.example", "node.example:9735"),
            ("[::1]:9735", "[::1]:9735"),
            ("[::1]", "[::1]:9735"),
        ] {
            let text = format!(" {key}@{host}\n");
            assert_eq!(parse_peer(&text).unwrap(), (key.as_str(), address.into()));
        }
        for text in [
            "bob",
            "02ab@host:9735",
            &key,
            &format!("{key}@"),
            &format!("{key}@a b"),
        ] {
            assert!(parse_peer(text).is_err(), "{text}");
        }
    }
}

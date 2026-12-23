//! Finds out which way payments went.
//!
//! No node tells the whole story: some senders only remember their own channel, and nodes in the
//! middle never learn who paid whom. Together they do, because both ends of a channel use the same
//! number for a payment on it.

use std::cmp::Reverse;

use boltyard_core::{Channel, Forward, Hop, SentPayment};
use serde::Serialize;
use ts_rs::TS;

/// The most recent payments are enough for a list, and keep polling cheap.
const LIMIT: usize = 100;
/// The most hops a payment can have.
const MAX_HOPS: usize = 20;

/// A payment and the way it went through the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct Route {
    pub payment_hash: String,
    /// Names of nodes, here and below. A node that is not running is shown by its public key.
    pub from: String,
    pub to: String,
    /// In seconds since 1970.
    #[ts(type = "number")]
    pub created_at: u64,
    #[ts(type = "number")]
    pub amount_msat: u64,
    #[ts(type = "number")]
    pub fee_msat: u64,
    /// One path for each part the payment was split into.
    pub paths: Vec<Vec<RouteHop>>,
    /// Whether every path leads to the receiver. Nodes can take some seconds to report a payment
    /// they passed on, and stopped nodes report nothing.
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct RouteHop {
    pub from: String,
    pub to: String,
    /// The short ID of the channel.
    pub channel: String,
    #[ts(type = "number")]
    pub amount_msat: u64,
}

/// What one node remembers.
pub(crate) struct History {
    pub name: String,
    pub pubkey: String,
    pub channels: Vec<Channel>,
    pub sent: Vec<SentPayment>,
    pub forwards: Vec<Forward>,
}

/// The way of every payment that these nodes sent, latest first.
pub(crate) fn trace(nodes: &[History]) -> Vec<Route> {
    let mut sent: Vec<_> = nodes
        .iter()
        .flat_map(|n| n.sent.iter().map(move |p| (n, p)))
        .collect();
    sent.sort_by_key(|(_, p)| Reverse(p.created_at));
    sent.truncate(LIMIT);
    sent.into_iter().map(|(n, p)| route(nodes, n, p)).collect()
}

fn route(nodes: &[History], sender: &History, payment: &SentPayment) -> Route {
    let name = |pubkey: &str| {
        let node = nodes.iter().find(|n| n.pubkey == pubkey);
        node.map_or(pubkey, |n| &n.name).to_owned()
    };
    let mut complete = !payment.paths.is_empty();
    let paths = payment.paths.iter().map(|path| {
        let mut hops = Vec::new();
        let mut at = sender.pubkey.clone();
        let mut known = path.iter();
        let mut next = known.next();
        while let Some(hop) = next.filter(|_| hops.len() < MAX_HOPS) {
            let to = receiver(nodes, &at, hop).unwrap_or_else(|| payment.destination.clone());
            hops.push(RouteHop {
                from: name(&at),
                to: name(&to),
                channel: hop.channel.clone(),
                amount_msat: hop.amount_msat,
            });
            at = to;
            next = known.next().or_else(|| {
                let node = nodes.iter().find(|n| n.pubkey == at)?;
                forward(node, hop).map(|f| &f.outgoing)
            });
        }
        complete &= at == payment.destination;
        hops
    });
    let paths = paths.collect();
    Route {
        payment_hash: payment.payment_hash.clone(),
        from: sender.name.clone(),
        to: name(&payment.destination),
        created_at: payment.created_at,
        amount_msat: payment.amount_msat,
        fee_msat: payment.fee_msat,
        paths,
        complete,
    }
}

/// The node at the other end of a hop. Closed channels are only known from what was forwarded.
fn receiver(nodes: &[History], from: &str, hop: &Hop) -> Option<String> {
    let is_hop = |c: &&Channel| c.short_id.as_ref() == Some(&hop.channel);
    let sender = nodes.iter().find(|n| n.pubkey == from);
    let channel = sender.and_then(|n| n.channels.iter().find(is_hop));
    hop.to
        .clone()
        .or_else(|| channel.map(|c| c.peer_pubkey.clone()))
        .or_else(|| {
            let mut others = nodes.iter().filter(|n| n.pubkey != from);
            others
                .find(|n| forward(n, hop).is_some())
                .map(|n| n.pubkey.clone())
        })
}

/// What a node did with a payment that reached it through `hop`.
fn forward<'a>(node: &'a History, hop: &Hop) -> Option<&'a Forward> {
    node.forwards.iter().rev().find(|f| {
        f.incoming.channel == hop.channel
            && f.incoming.amount_msat == hop.amount_msat
            // Old versions of LND do not report the number.
            && (f.incoming.htlc.is_none() || hop.htlc.is_none() || f.incoming.htlc == hop.htlc)
    })
}

#[cfg(test)]
mod tests {
    use boltyard_core::ChannelState;

    use super::*;

    fn hop(channel: &str, htlc: u64, amount_msat: u64) -> Hop {
        Hop {
            channel: channel.into(),
            htlc: Some(htlc),
            amount_msat,
            to: None,
        }
    }

    fn node(name: &str, channels: &[(&str, &str)]) -> History {
        let channel = |(id, peer): &(&str, &str)| Channel {
            id: (*id).into(),
            funding_outpoint: None,
            short_id: Some((*id).into()),
            peer_pubkey: format!("pk-{peer}"),
            capacity_sat: 0,
            local_msat: 0,
            remote_msat: 0,
            state: ChannelState::Active,
            opened_by_us: true,
        };
        History {
            name: name.into(),
            pubkey: format!("pk-{name}"),
            channels: channels.iter().map(channel).collect(),
            sent: Vec::new(),
            forwards: Vec::new(),
        }
    }

    fn payment(to: &str, paths: Vec<Vec<Hop>>) -> SentPayment {
        SentPayment {
            payment_hash: "hash".into(),
            destination: format!("pk-{to}"),
            created_at: 1,
            amount_msat: 100,
            fee_msat: 2,
            paths,
        }
    }

    /// `a - b - c - d`, where `a` pays `d` twice and only remembers its own channel.
    fn network() -> Vec<History> {
        let mut a = node("a", &[("ab", "b")]);
        let mut b = node("b", &[("ab", "a"), ("bc", "c")]);
        let mut c = node("c", &[("bc", "b"), ("cd", "d")]);
        a.sent = vec![payment("d", vec![vec![hop("ab", 1, 102)]])];
        for (htlc, forwards) in [(7, 0), (9, 1)] {
            b.forwards.push(Forward {
                incoming: hop("ab", forwards, 102),
                outgoing: hop("bc", htlc, 101),
            });
            c.forwards.push(Forward {
                incoming: hop("bc", htlc, 101),
                outgoing: hop("cd", forwards, 100),
            });
        }
        vec![a, b, c, node("d", &[("cd", "c")])]
    }

    fn names(route: &Route) -> Vec<(&str, &str)> {
        let hops = route.paths.iter().flatten();
        hops.map(|h| (&*h.from, &*h.to)).collect()
    }

    #[test]
    fn follows_a_payment_through_other_nodes() {
        let routes = trace(&network());
        assert_eq!(names(&routes[0]), [("a", "b"), ("b", "c"), ("c", "d")]);
        assert_eq!(routes[0].paths[0][2].amount_msat, 100);
        assert!(routes[0].complete);
    }

    #[test]
    fn says_when_a_node_has_not_reported_yet() {
        let mut nodes = network();
        nodes[2].forwards.clear();
        let routes = trace(&nodes);
        assert_eq!(names(&routes[0]), [("a", "b"), ("b", "c")]);
        assert_eq!((&*routes[0].to, routes[0].complete), ("d", false));
    }

    #[test]
    fn closed_channels_do_not_hide_a_route() {
        let mut nodes = network();
        nodes.iter_mut().for_each(|n| n.channels.clear());
        let routes = trace(&nodes);
        assert_eq!(names(&routes[0]), [("a", "b"), ("b", "c"), ("c", "d")]);
        assert!(routes[0].complete);
    }

    #[test]
    fn keeps_the_parts_of_a_payment_apart() {
        let mut nodes = network();
        nodes[0].sent = vec![payment(
            "b",
            vec![vec![hop("ab", 2, 60)], vec![hop("ab", 3, 40)]],
        )];
        let routes = trace(&nodes);
        assert_eq!(routes[0].paths.len(), 2);
        assert_eq!(names(&routes[0]), [("a", "b"), ("a", "b")]);
        assert!(routes[0].complete);
    }
}

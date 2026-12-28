//! Finds out which way payments went.
//!
//! No node tells the whole story: some senders only remember their own channel, and nodes in the
//! middle never learn who paid whom. Together they do, because both ends of a channel use the same
//! number for a payment on it.
//!
//! The same goes for payments that failed: senders do not always know where, or why.

use std::{cmp::Reverse, collections::HashMap};

use boltyard_core::{
    Channel, FailedHop, Failure, FailureReason, Forward, Hop, Outcome, SentPayment,
};
use serde::Serialize;
use ts_rs::TS;

/// The most recent payments are enough for a list, and keep polling cheap.
pub(crate) const LIMIT: usize = 100;
/// The most hops a payment can have.
const MAX_HOPS: usize = 20;

/// A payment and the way it went through the network, or how far it got.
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
    /// they passed on, and stopped nodes report nothing. For a payment that failed, whether the
    /// path leads to where it failed.
    pub complete: bool,
    pub failure: Option<RouteFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct RouteFailure {
    /// A sentence for people.
    pub reason: String,
    /// The channel that did not carry the payment, if a node reports it.
    pub at: Option<FailedChannel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct FailedChannel {
    pub from: String,
    pub to: String,
    /// The short ID of the channel.
    pub channel: String,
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
    /// Hashes of payments, if the node reports them.
    pub received: Vec<String>,
    pub forwards: Vec<Forward>,
}

/// Fills in who was paid where the sender does not say it, but the receiver does.
pub(crate) fn find_receivers<'a>(nodes: impl Iterator<Item = &'a mut History>) {
    let mut nodes: Vec<_> = nodes.collect();
    let received: HashMap<_, _> = nodes
        .iter_mut()
        .flat_map(|n| {
            let hashes = std::mem::take(&mut n.received);
            hashes.into_iter().map(|hash| (hash, n.pubkey.clone()))
        })
        .collect();
    let sent = nodes.iter_mut().flat_map(|n| &mut n.sent);
    for payment in sent.filter(|p| p.destination.is_empty()) {
        if let Some(receiver) = received.get(&payment.payment_hash) {
            payment.destination.clone_from(receiver);
        }
    }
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
    let name = |pubkey: &str| name(nodes, pubkey);
    let mut failure = payment.failure.clone();
    let mut complete = !payment.paths.is_empty();
    let mut paths = Vec::new();
    for path in &payment.paths {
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
                let forward = forward(node, hop, failure.is_some())?;
                if let Outcome::Failed(reason) = &forward.outcome {
                    // The node that failed it knows best.
                    let to = receiver(nodes, &at, &forward.outgoing);
                    failure = Some(Failure {
                        reason: Some(reason.clone()),
                        at: to.map(|to| FailedHop {
                            channel: forward.outgoing.channel.clone(),
                            from: Some(at.clone()),
                            to,
                        }),
                    });
                    return None;
                }
                Some(&forward.outgoing)
            });
        }
        let end = match &failure {
            Some(Failure { at: Some(at), .. }) => at.from.as_ref().unwrap_or(&sender.pubkey),
            _ => &payment.destination,
        };
        complete &= at == *end;
        if let Some(failure) = &mut failure
            && failure.reason.is_none()
            && at == payment.destination
        {
            failure.reason = Some(FailureReason::Refused);
        }
        paths.push(hops);
    }
    Route {
        payment_hash: payment.payment_hash.clone(),
        from: sender.name.clone(),
        to: name(&payment.destination),
        created_at: payment.created_at,
        amount_msat: payment.amount_msat,
        fee_msat: payment.fee_msat,
        paths,
        complete,
        failure: failure.map(|f| explain(nodes, sender, payment, f)),
    }
}

/// A node that is not running is shown by its public key.
fn name(nodes: &[History], pubkey: &str) -> String {
    if pubkey.is_empty() {
        // LND does not say where a payment without an invoice was going, if it never left. LDK Server
        // never does, so this is a node that is not part of the network or does not report it.
        return "unknown receiver".into();
    }
    let node = nodes.iter().find(|n| n.pubkey == pubkey);
    node.map_or(pubkey, |n| &n.name).to_owned()
}

fn explain(
    nodes: &[History],
    sender: &History,
    payment: &SentPayment,
    failure: Failure,
) -> RouteFailure {
    let (from, to) = (&sender.name, name(nodes, &payment.destination));
    let at = failure.at.map(|at| FailedChannel {
        from: name(nodes, at.from.as_ref().unwrap_or(&sender.pubkey)),
        to: name(nodes, &at.to),
        channel: at.channel,
    });
    let passing = at.as_ref().filter(|at| at.from != *from);
    let reason = match (failure.reason, passing) {
        (Some(FailureReason::Balance), Some(at)) => {
            format!("{} did not have enough balance to pass this on", at.from)
        }
        (Some(FailureReason::Balance), None) => {
            format!("{from} did not have enough balance in active channels")
        }
        (Some(FailureReason::Offline), _) => match &at {
            Some(at) => format!("{} was not connected to {}", at.from, at.to),
            None => format!("{from} had no active channel"),
        },
        (Some(FailureReason::Refused), _) => {
            format!("{to} did not accept it. The invoice may be canceled, expired or already paid")
        }
        (Some(FailureReason::NoRoute), _) if payment.destination.is_empty() => {
            format!("{from} found no route for this amount")
        }
        (Some(FailureReason::NoRoute), _) => {
            format!("{from} found no route to {to} for this amount")
        }
        (Some(FailureReason::Timeout), _) => format!("{from} gave up after waiting too long"),
        (Some(FailureReason::Other(words)), Some(at)) => format!("{} reported: {words}", at.from),
        (Some(FailureReason::Other(words)), None) => format!("{from} reported: {words}"),
        (None, _) => format!("{from} does not remember why"),
    };
    RouteFailure { reason, at }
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
                .find(|n| forward(n, hop, false).is_some())
                .map(|n| n.pubkey.clone())
        })
}

/// What a node did with a payment that reached it through `hop`.
fn forward<'a>(node: &'a History, hop: &Hop, failed: bool) -> Option<&'a Forward> {
    node.forwards.iter().rev().find(|f| {
        (f.outcome != Outcome::Settled) == failed
            && f.incoming.channel == hop.channel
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
            received: Vec::new(),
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
            failure: None,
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
                outcome: Outcome::Settled,
            });
            c.forwards.push(Forward {
                incoming: hop("bc", htlc, 101),
                outgoing: hop("cd", forwards, 100),
                outcome: Outcome::Settled,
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
    fn receivers_say_who_was_paid() {
        let mut nodes = vec![node("a", &[]), node("b", &[])];
        for hash in ["to b", "to a stranger"] {
            let mut payment = payment("", vec![]);
            payment.payment_hash = hash.into();
            payment.destination.clear();
            nodes[0].sent.push(payment);
        }
        nodes[1].received = vec!["to b".into()];
        find_receivers(nodes.iter_mut());
        let routes = trace(&nodes);
        assert_eq!(
            routes.iter().map(|r| &*r.to).collect::<Vec<_>>(),
            ["b", "unknown receiver"]
        );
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

    /// The network above, where `c` cannot pass the payment on.
    fn failing(failure: Failure) -> Vec<History> {
        let mut nodes = network();
        nodes[0].sent[0].failure = Some(failure);
        nodes[1].forwards[1].outcome = Outcome::Returned;
        nodes[2].forwards[1].outcome = Outcome::Failed(FailureReason::Balance);
        nodes
    }

    #[test]
    fn the_node_that_failed_a_payment_explains_it() {
        let route = &trace(&failing(Failure::default()))[0];
        assert_eq!(names(route), [("a", "b"), ("b", "c")]);
        assert!(route.complete);
        let failure = route.failure.as_ref().unwrap();
        assert_eq!(
            failure.reason,
            "c did not have enough balance to pass this on"
        );
        let at = failure.at.as_ref().unwrap();
        assert_eq!((&*at.from, &*at.to, &*at.channel), ("c", "d", "cd"));
    }

    #[test]
    fn a_gap_before_the_failure_is_admitted() {
        // `b` keeps failed payments to itself, but the sender was told which channel failed.
        let mut nodes = failing(Failure {
            reason: Some(FailureReason::Balance),
            at: Some(FailedHop {
                channel: "cd".into(),
                from: Some("pk-c".into()),
                to: "pk-d".into(),
            }),
        });
        nodes[1].forwards.clear();
        let route = &trace(&nodes)[0];
        assert_eq!(names(route), [("a", "b")]);
        assert!(!route.complete);
        assert_eq!(route.failure.as_ref().unwrap().at.as_ref().unwrap().to, "d");
    }

    #[test]
    fn what_nobody_reports_is_not_made_up() {
        let mut nodes = failing(Failure::default());
        nodes[1].forwards.clear();
        let failure = trace(&nodes)[0].failure.clone().unwrap();
        assert_eq!(
            (&*failure.reason, failure.at),
            ("a does not remember why", None)
        );
    }

    #[test]
    fn a_payment_that_never_left_is_explained() {
        let mut nodes = network();
        nodes[0].sent[0].paths.clear();
        nodes[0].sent[0].failure = Some(Failure {
            reason: Some(FailureReason::Balance),
            at: None,
        });
        let route = &trace(&nodes)[0];
        assert_eq!((&*route.from, &*route.to), ("a", "d"));
        assert_eq!(
            route.failure.as_ref().unwrap().reason,
            "a did not have enough balance in active channels"
        );
    }

    #[test]
    fn a_receiver_can_be_unknown() {
        let mut nodes = network();
        let payment = &mut nodes[0].sent[0];
        payment.destination.clear();
        payment.paths.clear();
        payment.failure = Some(Failure {
            reason: Some(FailureReason::NoRoute),
            at: None,
        });
        let route = &trace(&nodes)[0];
        assert_eq!(route.to, "unknown receiver");
        let reason = &route.failure.as_ref().unwrap().reason;
        assert_eq!(reason, "a found no route for this amount");
    }
}

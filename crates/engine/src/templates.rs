//! Ready-made networks: nodes that have money and channels from the start.
//!
//! A template only describes a network. Every network is built from scratch, so it works with any
//! version of the nodes and has keys of its own.

use std::{collections::HashSet, sync::LazyLock};

use boltyard_adapters::Bitcoind;
use boltyard_core::{Chain, Channel, ChannelState, Error, NetworkSpec, NodeKind, NodeSpec, Result};
use futures_util::future::try_join_all;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{CONFIRMATIONS, Engine, SETTLE_TIMEOUT, is_synced, lock, wait_for};

/// What every node gets, enough to open more channels by hand.
const DEPOSIT_SAT: u64 = 10_000_000;

/// In the order in which they are offered. The file name is the ID.
const FILES: [(&str, &str); 7] = [
    (
        "first-payment",
        include_str!("../templates/first-payment.toml"),
    ),
    (
        "routed-payment",
        include_str!("../templates/routed-payment.toml"),
    ),
    ("mixed", include_str!("../templates/mixed.toml")),
    ("shop", include_str!("../templates/shop.toml")),
    (
        "split-payment",
        include_str!("../templates/split-payment.toml"),
    ),
    (
        "no-liquidity",
        include_str!("../templates/no-liquidity.toml"),
    ),
    ("large", include_str!("../templates/large.toml")),
];

static TEMPLATES: LazyLock<Vec<Template>> = LazyLock::new(|| {
    FILES
        .iter()
        .map(|(id, text)| Template {
            id: (*id).into(),
            ..toml::from_str(text).expect("built-in templates are tested")
        })
        .collect()
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct Template {
    #[serde(default)]
    pub id: String,
    pub title: String,
    pub description: String,
    #[serde(rename = "node")]
    pub nodes: Vec<TemplateNode>,
    #[serde(rename = "channel")]
    pub channels: Vec<PlannedChannel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TemplateNode {
    pub name: String,
    pub kind: NodeKind,
    /// Where to draw it: the column, and the row in steps of half a card.
    pub at: [u8; 2],
}

/// A channel to open once the nodes run. The first node pays for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlannedChannel {
    pub from: String,
    pub to: String,
    #[ts(type = "number")]
    pub capacity_sat: u64,
    /// How much of it belongs to the other node from the start.
    #[serde(default)]
    #[ts(type = "number")]
    pub push_sat: u64,
}

/// What [`Engine::set_up`] is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "step", rename_all = "lowercase")]
#[ts(export)]
pub enum SetupProgress {
    Starting,
    Funding,
    /// How many channels are open, out of how many.
    Opening {
        done: usize,
        total: usize,
    },
    /// Waiting until every node has heard of every channel, so that it can find routes.
    Announcing,
}

fn failed(step: &str) -> impl FnOnce(Error) -> Error {
    move |source| Error::Step {
        step: step.into(),
        source: source.into(),
    }
}

pub(crate) fn validate(spec: &NetworkSpec, channels: &[PlannedChannel]) -> Result<()> {
    for c in channels {
        for name in [&c.from, &c.to] {
            if !spec.node(name)?.kind.is_lightning() {
                return Err(Error::invalid(format!("`{name}` cannot have channels")));
            }
        }
        if c.from == c.to {
            return Err(Error::invalid("a node cannot open a channel to itself"));
        }
        if c.push_sat >= c.capacity_sat {
            return Err(Error::invalid(format!(
                "the channel from `{}` to `{}` gives away more than it has",
                c.from, c.to
            )));
        }
    }
    Ok(())
}

/// Groups channels that can be opened at the same time and confirmed by the same blocks. A node
/// opens one at a time, because its money is locked up until then, and so does each pair of nodes.
fn rounds(channels: &[PlannedChannel]) -> Vec<Vec<&PlannedChannel>> {
    let mut left: Vec<_> = channels.iter().collect();
    let mut rounds = Vec::new();
    while !left.is_empty() {
        let mut openers = HashSet::new();
        let mut pairs = HashSet::new();
        let (now, later) = left.into_iter().partition(|c| {
            let pair = ((&c.from).min(&c.to), (&c.from).max(&c.to));
            !openers.contains(&c.from) && pairs.insert(pair) && openers.insert(&c.from)
        });
        rounds.push(now);
        left = later;
    }
    rounds
}

impl Engine {
    pub fn templates(&self) -> &'static [Template] {
        &TEMPLATES
    }

    /// A network with the nodes of a template, in the versions from the settings.
    pub fn draft_template(
        &self,
        name: &str,
        id: &str,
    ) -> Result<(NetworkSpec, Vec<PlannedChannel>)> {
        let template = TEMPLATES
            .iter()
            .find(|t| t.id == id)
            .ok_or_else(|| Error::NotFound {
                what: "template",
                name: id.into(),
            })?;
        let mut spec = self.draft(name, Chain::Regtest, &[])?;
        let settings = self.settings.load()?;
        for node in &template.nodes {
            let mut node = NodeSpec::new(&node.name, node.kind);
            node.version = Some(settings.version(node.kind).into());
            spec.add(node)?;
        }
        Ok((spec, template.channels.clone()))
    }

    /// Starts a new network, gives every node money and opens the channels. If a step fails, the
    /// network stays as far as it got.
    pub async fn set_up(
        &self,
        network: &str,
        channels: &[PlannedChannel],
        on_progress: impl Fn(SetupProgress) + Send + Sync,
    ) -> Result<()> {
        let spec = self.store.load(network)?;
        validate(&spec, channels)?;
        on_progress(SetupProgress::Starting);
        self.up(network).await?;
        self.until_shutdown(async {
            on_progress(SetupProgress::Funding);
            let nodes: Vec<_> = spec.lightning_nodes().map(|n| n.name.as_str()).collect();
            self.fund_all(&spec, &nodes, DEPOSIT_SAT)
                .await
                .map_err(failed("giving the nodes money"))?;
            let total = channels.len();
            let mut done = 0;
            let mut opened = Vec::new();
            for round in rounds(channels) {
                on_progress(SetupProgress::Opening { done, total });
                opened.extend(self.open_channels(&spec, &round).await?);
                done += round.len();
            }
            on_progress(SetupProgress::Announcing);
            self.wait_until_known(&spec, &opened).await
        })
        .await
    }

    /// Sends the same amount to several nodes, and waits until they can spend it.
    pub(crate) async fn fund_all(
        &self,
        spec: &NetworkSpec,
        nodes: &[&str],
        amount_sat: u64,
    ) -> Result<()> {
        let chain = self.chain(spec).await?;
        let targets = try_join_all(nodes.iter().map(|name| async move {
            let node = self.node(spec, name).await?;
            let before = node.balance().await?.onchain_sat;
            Ok::<_, Error>((name, node, before))
        }))
        .await?;
        // One after the other, because each spends the change of the one before.
        for (_, node, _) in &targets {
            chain.send(&node.new_address().await?, amount_sat).await?;
        }
        let height = chain.mine(CONFIRMATIONS).await?;
        try_join_all(targets.iter().map(|(name, node, before)| async move {
            wait_for(
                &format!("{name} to see its deposit"),
                SETTLE_TIMEOUT,
                || async {
                    let (synced, balance) =
                        tokio::try_join!(is_synced(&**node, height), node.balance())?;
                    Ok(synced.filter(|()| balance.onchain_sat >= before + amount_sat))
                },
            )
            .await
        }))
        .await
        .map(drop)
    }

    /// Opens channels at the same time and waits until all of them can be used.
    pub(crate) async fn open_channels(
        &self,
        spec: &NetworkSpec,
        channels: &[&PlannedChannel],
    ) -> Result<Vec<Channel>> {
        // Two nodes that open a channel to each other at the same time both fail.
        let _turn = lock(&self.opening, &spec.name).await;
        let chain = self.chain(spec).await?;
        let height = chain.height().await?;
        let what = |c: &PlannedChannel| format!("the channel from {} to {}", c.from, c.to);
        let outpoints = try_join_all(channels.iter().map(|c| async {
            let opened = self.fund_channel(spec, &chain, height, c).await;
            opened.map_err(failed(&what(c)))
        }))
        .await?;
        chain.mine(CONFIRMATIONS).await?;
        try_join_all(channels.iter().zip(&outpoints).map(|(c, outpoint)| async {
            let active = self.wait_until_active(spec, c, outpoint).await;
            active.map_err(failed(&what(c)))
        }))
        .await
    }

    async fn wait_until_known(&self, spec: &NetworkSpec, channels: &[Channel]) -> Result<()> {
        let ids: Vec<_> = channels
            .iter()
            .filter_map(|c| c.short_id.as_deref())
            .collect();
        try_join_all(spec.lightning_nodes().map(|n| async {
            let node = self.node(spec, &n.name).await?;
            wait_for(
                &format!("{} to hear of every channel", n.name),
                SETTLE_TIMEOUT,
                || async {
                    let known = try_join_all(ids.iter().map(|id| node.knows_channel(id))).await?;
                    Ok(known.into_iter().all(|k| k).then_some(()))
                },
            )
            .await
        }))
        .await
        .map(drop)
    }

    /// Returns the outpoint of the funding transaction, which is broadcast but not confirmed yet.
    async fn fund_channel(
        &self,
        spec: &NetworkSpec,
        chain: &Bitcoind,
        height: u32,
        planned: &PlannedChannel,
    ) -> Result<String> {
        let PlannedChannel {
            from,
            to,
            capacity_sat,
            push_sat,
        } = planned;
        let (source, target) = tokio::try_join!(self.node(spec, from), self.node(spec, to))?;
        wait_for("both ends to sync", SETTLE_TIMEOUT, || async {
            let (ours, theirs) =
                tokio::try_join!(is_synced(&*source, height), is_synced(&*target, height))?;
            Ok(ours.and(theirs))
        })
        .await?;
        let pubkey = target.info().await?.pubkey;
        let known = source.channels().await?;
        let address = self.peer_address(&spec.name, spec.node(from)?, to).await?;
        source
            .open_channel(&pubkey, &address, *capacity_sat, *push_sat)
            .await?;

        // Mining before the funding transaction is broadcast would confirm nothing.
        wait_for("the funding transaction", SETTLE_TIMEOUT, || async {
            let opened = source.channels().await?.into_iter().find(|c| {
                c.funding_outpoint.is_some()
                    // Others may be opening one to this node right now.
                    && c.peer_pubkey == pubkey
                    && known
                        .iter()
                        .all(|k| k.funding_outpoint != c.funding_outpoint)
            });
            let Some(outpoint) = opened.and_then(|c| c.funding_outpoint) else {
                return Ok(None);
            };
            let broadcast = chain.is_unspent(&outpoint).await?;
            Ok(broadcast.then_some(outpoint))
        })
        .await
    }

    async fn wait_until_active(
        &self,
        spec: &NetworkSpec,
        planned: &PlannedChannel,
        outpoint: &str,
    ) -> Result<Channel> {
        let (source, target) =
            tokio::try_join!(self.node(spec, &planned.from), self.node(spec, &planned.to))?;
        wait_for(
            "both ends to activate the channel",
            SETTLE_TIMEOUT,
            || async {
                let active = |channels: Vec<Channel>| {
                    channels.into_iter().find(|c| {
                        c.funding_outpoint.as_deref() == Some(outpoint)
                            && c.state == ChannelState::Active
                    })
                };
                let (ours, theirs) = tokio::try_join!(source.channels(), target.channels())?;
                Ok(active(theirs).and(active(ours)))
            },
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(template: &Template) -> NetworkSpec {
        let mut spec = NetworkSpec::generate("demo", &[]);
        for node in &template.nodes {
            spec.add(NodeSpec::new(&node.name, node.kind)).unwrap();
        }
        spec
    }

    #[test]
    fn built_in_templates_can_be_built() {
        assert_eq!(TEMPLATES.len(), FILES.len());
        for template in TEMPLATES.iter() {
            assert!(!template.title.is_empty() && !template.description.is_empty());
            let places: HashSet<_> = template.nodes.iter().map(|n| n.at).collect();
            assert_eq!(places.len(), template.nodes.len(), "{}", template.id);
            validate(&spec(template), &template.channels).unwrap();
            for node in &template.nodes {
                let spent: u64 = template
                    .channels
                    .iter()
                    .filter(|c| c.from == node.name)
                    .map(|c| c.capacity_sat)
                    .sum();
                assert!(spent < DEPOSIT_SAT, "{} in {}", node.name, template.id);
            }
        }
    }

    #[test]
    fn impossible_channels_are_refused() {
        let channel = |from: &str, to: &str, push_sat| PlannedChannel {
            from: from.into(),
            to: to.into(),
            capacity_sat: 100_000,
            push_sat,
        };
        let spec = spec(&TEMPLATES[0]);
        let check = |c| validate(&spec, &[c]);
        assert!(check(channel("alice", "bob", 50_000)).is_ok());
        assert!(check(channel("alice", "bob", 100_000)).is_err());
        assert!(check(channel("alice", "alice", 0)).is_err());
        assert!(check(channel("alice", "nobody", 0)).is_err());
        assert!(check(channel("alice", "bitcoind", 0)).is_err());
    }

    #[test]
    fn a_node_opens_one_channel_per_round() {
        let large = TEMPLATES.last().unwrap();
        let rounds = rounds(&large.channels);
        assert_eq!(rounds.iter().map(Vec::len).sum::<usize>(), 12);
        assert_eq!(rounds.len(), 2);
        for round in rounds {
            let openers: HashSet<_> = round.iter().map(|c| &c.from).collect();
            assert_eq!(openers.len(), round.len());
        }
    }
}

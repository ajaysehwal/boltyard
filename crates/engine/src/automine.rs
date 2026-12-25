//! Mines a block at an interval for every running network that asks for it in its file.

use std::{
    collections::HashMap,
    sync::{MutexGuard, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use boltyard_core::Result;
use futures_util::future::join_all;
use tokio::time::{Instant, sleep_until};
use tracing::warn;

use crate::{Engine, NodeStatus, answer};

/// How long until network files are read again, because other clients can change them too.
const LOOK_INTERVAL: Duration = Duration::from_secs(5);
/// How soon to try again when a network is just being started, stopped or saved.
const BUSY_INTERVAL: Duration = Duration::from_secs(1);

/// When each network gets its next block, along with the interval that this is based on.
#[derive(Default)]
pub(crate) struct Schedule(HashMap<String, (Duration, Instant)>);

impl Schedule {
    /// A network that is new here, or has another interval now, waits a whole interval first.
    fn update(&mut self, wanted: &HashMap<String, Duration>, now: Instant) {
        self.0
            .retain(|network, (every, _)| wanted.get(network) == Some(every));
        for (network, every) in wanted {
            self.0
                .entry(network.clone())
                .or_insert((*every, now + *every));
        }
    }

    fn due(&self, now: Instant) -> Vec<String> {
        let due = self.0.iter().filter(|(_, (_, at))| *at <= now);
        due.map(|(network, _)| network.clone()).collect()
    }

    /// Blocks that were missed, such as while the computer was asleep, are not made up for.
    fn done(&mut self, network: &str, had_turn: bool, now: Instant) {
        if let Some((every, at)) = self.0.get_mut(network) {
            *at = now + if had_turn { *every } else { BUSY_INTERVAL };
        }
    }

    fn next(&self) -> Option<Instant> {
        self.0.values().map(|(_, at)| *at).min()
    }

    fn next_of(&self, network: &str) -> Option<Instant> {
        self.0.get(network).map(|(_, at)| *at)
    }
}

/// What happened when a network was due for a block.
enum Turn {
    /// By the bitcoind of this name.
    Mined(String),
    /// It is stopped, or the block failed.
    Skipped,
    /// It is in the middle of something and should be tried again soon.
    Busy,
}

impl Engine {
    /// Sets how many seconds pass between blocks, or stops mining them. It is saved with the network
    /// and only has an effect while a client runs [`Engine::auto_mine`].
    pub fn set_auto_mine(&self, network: &str, every: Option<u32>) -> Result<()> {
        self.store.update(network, |spec| {
            spec.mine_every = every;
            Ok(())
        })?;
        // Right away, so that a client that asks next already sees the new time.
        let wanted = self.auto_mined();
        self.schedule().update(&wanted, Instant::now());
        self.auto_mine_changed.notify_one();
        Ok(())
    }

    /// Mines for all networks until the engine shuts down.
    pub async fn auto_mine(&self) {
        let mut shutting_down = self.shutting_down.subscribe();
        let work = async {
            loop {
                let wanted = self.auto_mined();
                self.schedule().update(&wanted, Instant::now());
                let due = self.schedule().due(Instant::now());
                let turns = join_all(due.iter().map(|n| self.mine_due(n))).await;
                for (network, turn) in due.iter().zip(turns) {
                    let busy = matches!(turn, Turn::Busy);
                    self.schedule().done(network, !busy, Instant::now());
                    if let Turn::Mined(bitcoind) = turn {
                        // Afterwards, because clients then ask when the next block comes.
                        self.emit(network, &bitcoind, NodeStatus::Running);
                    }
                }
                let look = Instant::now() + LOOK_INTERVAL;
                let wake = self.schedule().next().map_or(look, |next| next.min(look));
                tokio::select! {
                    () = sleep_until(wake) => {}
                    () = self.auto_mine_changed.notified() => {}
                }
            }
        };
        tokio::select! {
            _ = shutting_down.wait_for(|down| *down) => {}
            () = work => {}
        }
    }

    fn schedule(&self) -> MutexGuard<'_, Schedule> {
        let schedule = self.auto_mine_schedule.lock();
        schedule.unwrap_or_else(PoisonError::into_inner)
    }

    /// When the next automatic block comes, in milliseconds since 1970.
    ///
    /// Rounded, so that it stays the same between two blocks although the clocks differ a little.
    pub(crate) fn next_block_at(&self, network: &str) -> Option<u64> {
        let left = self.schedule().next_of(network)? - Instant::now();
        let at = SystemTime::now().duration_since(UNIX_EPOCH).ok()? + left;
        u64::try_from((at.as_millis() + 50) / 100 * 100).ok()
    }

    /// Networks whose files cannot be read are reported elsewhere.
    fn auto_mined(&self) -> HashMap<String, Duration> {
        let networks = self.store.list().unwrap_or_default().into_iter();
        networks
            .filter_map(|network| {
                let every = self.store.load(&network).ok()?.mine_every?;
                Some((network, Duration::from_secs(every.into())))
            })
            .collect()
    }

    async fn mine_due(&self, network: &str) -> Turn {
        // A block while a node starts or its data is copied would get in the way.
        let Some(_guard) = self.try_change(network).await else {
            return Turn::Busy;
        };
        let mine = async {
            let spec = self.store.load(network)?;
            let bitcoind = &spec.bitcoind()?.name;
            let ports = self.runtime.running_ports(network, bitcoind).await?;
            if ports.is_none() {
                return Ok(Turn::Skipped);
            }
            self.chain(&spec).await?.mine(1).await?;
            Ok(Turn::Mined(bitcoind.clone()))
        };
        answer(network, mine).await.unwrap_or_else(|e| {
            warn!("cannot mine for {network}: {e}");
            Turn::Skipped
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn wanted(networks: &[(&str, u32)]) -> HashMap<String, Duration> {
        let networks = networks.iter();
        networks
            .map(|(name, every)| ((*name).into(), SECOND * *every))
            .collect()
    }

    #[test]
    fn blocks_come_one_interval_apart() {
        let start = Instant::now();
        let mut schedule = Schedule::default();
        schedule.update(&wanted(&[("a", 30), ("b", 60)]), start);
        assert!(schedule.due(start + SECOND * 29).is_empty());
        assert_eq!(schedule.next(), Some(start + SECOND * 30));

        // Much later than planned, and still only one block.
        let late = start + SECOND * 50;
        assert_eq!(schedule.due(late), ["a"]);
        schedule.done("a", true, late);
        assert!(schedule.due(late + SECOND * 9).is_empty());
        assert_eq!(schedule.due(late + SECOND * 10), ["b"]);

        // A busy network does not have to wait for a whole interval.
        schedule.done("b", false, late + SECOND * 10);
        assert_eq!(schedule.due(late + SECOND * 11), ["b"]);
    }

    #[test]
    fn only_a_changed_interval_starts_over() {
        let start = Instant::now();
        let mut schedule = Schedule::default();
        schedule.update(&wanted(&[("a", 30), ("b", 30)]), start);
        let later = start + SECOND * 20;
        schedule.update(&wanted(&[("a", 30), ("b", 60)]), later);
        assert_eq!(schedule.due(start + SECOND * 30), ["a"]);
        assert_eq!(schedule.due(later + SECOND * 60).len(), 2);
        schedule.update(&wanted(&[]), later);
        assert_eq!(schedule.next(), None);
    }
}

//! Snapshots: the state of a whole network, saved under a name and brought back as often as needed.
//!
//! They always cover every node. If only one side of a channel went back to an older state, the
//! other could treat it as cheating and take the funds.
//!
//! The data of nodes is copied from volume to volume, so it never leaves Docker. A file per
//! snapshot holds the rest.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use boltyard_adapters::{Bitcoind, image};
use boltyard_core::{Error, NetworkSpec, NodeSpec, Result, validate_name};
use boltyard_runtime::{Data, Helper};
use futures_util::future::{join_all, try_join_all};
use serde::{Deserialize, Serialize};
use tracing::warn;
use ts_rs::TS;

use crate::{Engine, lightning_container, memory::Nodes};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct Snapshot {
    pub name: String,
    /// In seconds since 1970.
    #[ts(type = "number")]
    pub created_at: u64,
    /// What the data of its nodes takes on disk.
    #[ts(type = "number")]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    /// Names its volumes, so that renaming a snapshot does not have to touch them.
    id: String,
    created_at: u64,
    size_bytes: u64,
    /// How the app draws the network. Only the app knows what it means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layout: Option<String>,
    network: NetworkSpec,
    #[serde(default)]
    seen: Nodes,
}

/// One folder per network, with one file per snapshot. A file exists only once all data is copied.
pub(crate) struct SnapshotStore {
    dir: PathBuf,
}

fn io_err(path: &Path) -> impl Fn(io::Error) -> Error {
    let context = path.display().to_string();
    move |source| Error::Io {
        context: context.clone(),
        source,
    }
}

impl SnapshotStore {
    pub fn new(home: &Path) -> Self {
        Self {
            dir: home.join("snapshots"),
        }
    }

    fn path(&self, network: &str, name: &str) -> Result<PathBuf> {
        validate_name(network)?;
        validate_name(name)?;
        Ok(self.dir.join(network).join(format!("{name}.toml")))
    }

    /// Fails unless a snapshot can be saved under this name.
    fn free_path(&self, network: &str, name: &str) -> Result<PathBuf> {
        let path = self.path(network, name)?;
        if path.exists() {
            return Err(Error::invalid(format!("snapshot `{name}` already exists")));
        }
        Ok(path)
    }

    /// The newest first.
    fn list(&self, network: &str) -> Result<Vec<Snapshot>> {
        validate_name(network)?;
        let dir = self.dir.join(network);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err(&dir)(e)),
        };
        let mut snapshots = Vec::new();
        for entry in entries {
            let path = entry.map_err(io_err(&dir))?.path();
            let name = path.file_stem().and_then(|s| s.to_str());
            let Some(name) = name.filter(|_| path.extension().is_some_and(|e| e == "toml")) else {
                continue;
            };
            match self.load(network, name) {
                Ok(saved) => snapshots.push(saved.summary(name)),
                Err(e) => warn!("ignoring a snapshot: {e}"),
            }
        }
        snapshots.sort_by(|a, b| (b.created_at, &a.name).cmp(&(a.created_at, &b.name)));
        Ok(snapshots)
    }

    fn load(&self, network: &str, name: &str) -> Result<Saved> {
        let path = self.path(network, name)?;
        let unusable = |problem: String| Error::invalid(format!("{}: {problem}", path.display()));
        let text = fs::read_to_string(&path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => Error::NotFound {
                what: "snapshot",
                name: name.into(),
            },
            _ => io_err(&path)(e),
        })?;
        let saved: Saved = toml::from_str(&text).map_err(|e| unusable(e.to_string()))?;
        saved
            .network
            .validate()
            .map_err(|e| unusable(e.to_string()))?;
        if saved.network.name != network {
            return Err(unusable("it belongs to another network".into()));
        }
        Ok(saved)
    }

    fn save(&self, name: &str, saved: &Saved) -> Result<()> {
        let path = self.free_path(&saved.network.name, name)?;
        let dir = self.dir.join(&saved.network.name);
        fs::create_dir_all(&dir).map_err(io_err(&dir))?;
        let text = toml::to_string(saved).map_err(|e| Error::invalid(e.to_string()))?;
        // In one step, so that a crash never leaves half a file behind.
        let temp = path.with_extension("tmp");
        fs::write(&temp, text).map_err(io_err(&temp))?;
        fs::rename(&temp, &path).map_err(io_err(&path))
    }

    fn rename(&self, network: &str, from: &str, to: &str) -> Result<()> {
        self.load(network, from)?;
        let to = self.free_path(network, to)?;
        fs::rename(self.path(network, from)?, &to).map_err(io_err(&to))
    }

    fn delete(&self, network: &str, name: &str) -> Result<()> {
        let path = self.path(network, name)?;
        fs::remove_file(&path).map_err(io_err(&path))
    }

    pub fn delete_all(&self, network: &str) -> Result<()> {
        validate_name(network)?;
        let dir = self.dir.join(network);
        match fs::remove_dir_all(&dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io_err(&dir)(e)),
            _ => Ok(()),
        }
    }
}

impl Saved {
    fn summary(&self, name: &str) -> Snapshot {
        Snapshot {
            name: name.into(),
            created_at: self.created_at,
            size_bytes: self.size_bytes,
        }
    }

    fn data(&self, node: &NodeSpec) -> Data {
        Data::Snapshot {
            id: self.id.clone(),
            volume: node.volume().into(),
        }
    }
}

pub(crate) fn live(node: &NodeSpec) -> Data {
    Data::Live(node.volume().into())
}

/// The saved network with a new, unused volume for every node.
fn with_new_volumes(saved: &NetworkSpec, current: &NetworkSpec) -> NetworkSpec {
    let used: HashSet<_> = current.nodes.iter().map(NodeSpec::volume).collect();
    let mut free = (1..)
        .map(|n| format!("data-{n}"))
        .filter(|v| !used.contains(v.as_str()));
    let mut restored = saved.clone();
    for node in &mut restored.nodes {
        node.volume = free.next();
    }
    restored
}

impl Engine {
    /// The snapshots of a network, the newest first.
    pub fn snapshots(&self, network: &str) -> Result<Vec<Snapshot>> {
        self.store.load(network)?;
        self.snapshots.list(network)
    }

    /// Saves the state of a whole network. Nodes that are running stop for a moment, because their
    /// data only fits together while nothing changes it.
    ///
    /// A client can add its own `layout`, which [`Engine::restore_snapshot`] gives back.
    pub async fn save_snapshot(
        &self,
        network: &str,
        name: &str,
        layout: Option<String>,
    ) -> Result<Snapshot> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        self.snapshots.free_path(network, name)?;
        // Before anything stops, because this can take a while the first time.
        let copier = image(spec.bitcoind()?);
        self.runtime.ensure_image(&copier).await?;
        // Learns the latest balances and channels.
        self.state(network).await?;

        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.unwrap_or_default();
        let mut saved = Saved {
            id: now.as_micros().to_string(),
            created_at: now.as_secs(),
            size_bytes: 0,
            layout,
            seen: self.memory.recall(network),
            network: spec.clone(),
        };
        let running = self.running_nodes(network).await?;
        let result = async {
            self.pause(&spec).await?;
            for node in &spec.nodes {
                self.runtime.ensure_data(network, node.volume()).await?;
            }
            let copies = spec.nodes.iter().map(|n| (live(n), saved.data(n)));
            saved.size_bytes = self.copy_all(network, &copier, copies.collect()).await?;
            self.snapshots.save(name, &saved)
        }
        .await;
        if result.is_err() {
            let cleaned = self.runtime.remove_snapshots(network, Some(&saved.id));
            log_failure("clean up a snapshot", cleaned.await);
        }
        let resumed = self.resume(&spec, &running).await;
        result?;
        resumed?;
        Ok(saved.summary(name))
    }

    /// Puts a network back to how it was when the snapshot was saved. What happened since is lost.
    ///
    /// The data is copied to new volumes while the network goes on as before. Only then does the
    /// network switch to them, in one step, so a failure never leaves a mix of old and new.
    ///
    /// Returns the layout that it was saved with, if any.
    pub async fn restore_snapshot(&self, network: &str, name: &str) -> Result<Option<String>> {
        let _guard = self.change(network).await;
        let current = self.store.load(network)?;
        let saved = self.snapshots.load(network, name)?;
        let restored = with_new_volumes(&saved.network, &current);
        let copier = image(current.bitcoind()?);
        self.runtime.ensure_image(&copier).await?;

        let pairs = saved.network.nodes.iter().zip(&restored.nodes);
        let copies = pairs.map(|(from, to)| (saved.data(from), live(to)));
        let copied = self.copy_all(network, &copier, copies.collect()).await;
        if let Err(e) = copied {
            self.discard(&restored).await;
            return Err(e);
        }

        let running = self.running_nodes(network).await?;
        let switched = async {
            // Of the nodes that go away. The others keep their files, which may be in use.
            for node in &current.nodes {
                if restored.node(&node.name).is_err() {
                    self.saved_keys.delete(network, Some(&node.name))?;
                }
            }
            self.pause(&current).await?;
            self.store.update(network, |spec| {
                *spec = restored.clone();
                Ok(())
            })
        }
        .await;
        if let Err(e) = switched {
            self.discard(&restored).await;
            let resumed = self.resume(&current, &running).await;
            log_failure("start the network again", resumed);
            return Err(e);
        }

        self.memory.replace(network, saved.seen);
        self.watched().reset(network);
        self.leave_behind(&current, &restored).await?;
        if !running.is_empty() {
            let nodes: Vec<_> = restored.lightning_nodes().collect();
            self.until_shutdown(self.start(&restored, &nodes)).await?;
        }
        Ok(saved.layout)
    }

    pub async fn rename_snapshot(&self, network: &str, from: &str, to: &str) -> Result<()> {
        let _guard = self.change(network).await;
        self.snapshots.rename(network, from, to)
    }

    pub async fn remove_snapshot(&self, network: &str, name: &str) -> Result<()> {
        let _guard = self.change(network).await;
        let saved = self.snapshots.load(network, name)?;
        // The file goes first, so that a snapshot without its data is never offered.
        self.snapshots.delete(network, name)?;
        self.runtime
            .remove_snapshots(network, Some(&saved.id))
            .await
    }

    pub(crate) async fn running_nodes(&self, network: &str) -> Result<Vec<String>> {
        let mut running: HashMap<_, _> = self.runtime.running().await?;
        Ok(running.remove(network).unwrap_or_default())
    }

    /// Stops everything that writes to the data of nodes. Tunnels stay open and keep their address.
    pub(crate) async fn pause(&self, spec: &NetworkSpec) -> Result<()> {
        let network = &spec.name;
        try_join_all(spec.lightning_nodes().map(|n| async {
            self.halt(network, &n.name).await?;
            self.runtime
                .stop_helper(network, &n.name, Helper::Tor)
                .await?;
            self.runtime
                .stop_helper(network, &n.name, Helper::Lnc)
                .await
        }))
        .await?;
        self.halt(network, &spec.bitcoind()?.name).await
    }

    /// Starts the nodes that were running before [`Engine::pause`].
    pub(crate) async fn resume(&self, spec: &NetworkSpec, running: &[String]) -> Result<()> {
        if running.is_empty() {
            return Ok(());
        }
        let nodes = spec.lightning_nodes().filter(|n| running.contains(&n.name));
        let nodes: Vec<_> = nodes.collect();
        self.until_shutdown(self.start(spec, &nodes)).await
    }

    /// Copies at the same time and returns the total size. Waits for all of them, even if one
    /// fails, so that nothing is still being written afterwards.
    pub(crate) async fn copy_all(
        &self,
        network: &str,
        image: &str,
        copies: Vec<(Data, Data)>,
    ) -> Result<u64> {
        let copy = async |(from, to): &(Data, Data)| {
            self.runtime.copy_data(network, image, from, to).await
        };
        join_all(copies.iter().map(copy)).await.into_iter().sum()
    }

    /// Deletes data that was copied for a network but never used.
    pub(crate) async fn discard(&self, unused: &NetworkSpec) {
        for node in &unused.nodes {
            let removed = self.runtime.remove_volume(&unused.name, node.volume());
            log_failure("clean up after a failure", removed.await);
        }
    }

    /// Moves the containers of a paused network to its restored data, and deletes the old data.
    async fn leave_behind(&self, old: &NetworkSpec, restored: &NetworkSpec) -> Result<()> {
        let network = &old.name;
        try_join_all(old.nodes.iter().map(|node| async move {
            // They hold on to the old data. The next start creates them again.
            for helper in [Helper::Tor, Helper::Lnc] {
                self.runtime
                    .remove_helper(network, &node.name, helper)
                    .await?;
            }
            let Ok(new) = restored.node(&node.name) else {
                self.remove_helpers(network, &node.name).await?;
                return self
                    .runtime
                    .remove_node(network, &node.name, node.volume())
                    .await;
            };
            let container = match new.kind.is_lightning() {
                true => lightning_container(new, &restored.bitcoind()?.name)?,
                false => Bitcoind::container(new)?,
            };
            self.runtime
                .replace_data(network, &new.name, new.volume(), &container)
                .await?;
            self.move_services(network, new).await?;
            // Only costs space, and the network is fine without it.
            let removed = self.runtime.remove_volume(network, node.volume()).await;
            log_failure("delete old data", removed);
            Ok(())
        }))
        .await?;
        Ok(())
    }
}

/// For problems on the way out of another one, which is what the user should hear about.
pub(crate) fn log_failure(what: &str, result: Result<()>) {
    if let Err(e) = result {
        warn!("cannot {what}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use boltyard_core::NodeKind;

    use super::*;

    fn saved(created_at: u64) -> Saved {
        Saved {
            id: created_at.to_string(),
            created_at,
            size_bytes: 2048,
            layout: Some("{}".into()),
            network: NetworkSpec::generate("demo", &[(NodeKind::Lnd, 2)]),
            seen: Nodes::new(),
        }
    }

    #[test]
    fn snapshots_can_be_saved_listed_renamed_and_deleted() {
        let home = std::env::temp_dir().join(format!("boltyard-snapshots-{}", std::process::id()));
        let store = SnapshotStore::new(&home);
        let names = || {
            let all = store.list("demo").unwrap().into_iter();
            all.map(|s| s.name).collect::<Vec<_>>()
        };
        assert!(names().is_empty());
        store.save("first", &saved(1)).unwrap();
        store.save("second", &saved(2)).unwrap();
        assert!(store.save("first", &saved(3)).is_err(), "the name is taken");
        assert_eq!(names(), ["second", "first"]);
        assert_eq!(store.load("demo", "first").unwrap(), saved(1));

        assert!(store.rename("demo", "first", "second").is_err());
        assert!(store.rename("demo", "first", "../first").is_err());
        store.rename("demo", "first", "third").unwrap();
        store.delete("demo", "second").unwrap();
        // One that cannot be read does not hide the others.
        fs::write(home.join("snapshots/demo/broken.toml"), "id = ").unwrap();
        assert_eq!(names(), ["third"]);

        store.delete_all("demo").unwrap();
        store.delete_all("demo").unwrap();
        assert!(names().is_empty());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn restored_nodes_never_share_a_volume_with_the_current_ones() {
        let old = NetworkSpec::generate("demo", &[(NodeKind::Lnd, 2)]);
        let once = with_new_volumes(&old, &old);
        let twice = with_new_volumes(&old, &once);
        for (new, before) in [(&once, &old), (&twice, &once)] {
            new.validate().unwrap();
            for node in &new.nodes {
                assert!(before.nodes.iter().all(|n| n.volume() != node.volume()));
            }
        }
    }
}

//! Turns network specs into running networks and exposes everything a client can do with them.
//!
//! The CLI and the desktop app are both thin layers over [`Engine`].

mod automine;
mod autopay;
mod cashu;
mod connect;
mod export;
mod files;
mod hold;
mod import;
mod lnc;
mod lndhub;
mod memory;
mod offers;
mod polar;
mod routes;
mod services;
mod settings;
mod snapshots;
mod state;
mod statistics;
mod store;
mod templates;
mod tor;
mod tunnel;
mod updates;
mod versions;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use boltyard_adapters::{
    Bitcoind, LIT_DIR, P2P_PORT, check_bitcoind, check_lnd, cli, default_version, driver,
    eclair_dockerfile, image, litcli, startup,
};
use boltyard_core::{
    Channel, ChannelState, ContainerSpec, Driver, Error, Invoice, LightningNode, NetworkSpec,
    NodeAccess, NodeContext, NodeKind, NodeSpec, Payment, Result, WebInterface, next_name,
    validate_tag,
};
use boltyard_runtime::{Helper, HelperSpec, Ports, Running, Runtime, Started};
pub use boltyard_runtime::{Terminal, TerminalInput};
use futures_util::{
    Stream, StreamExt,
    future::{join_all, try_join_all},
};
use tokio::{
    sync::{Mutex, Notify, OwnedMutexGuard, broadcast, watch},
    time::{Instant, sleep, timeout, timeout_at},
};

pub use autopay::{AutoPayOutcome, AutoPayTally, AutoPayment};
pub use boltyard_adapters::docs;
pub use cashu::CashuMint;
use connect::SavedKeys;
pub use export::Exported;
pub use files::OpenApp;
pub use import::{ImportNote, ImportPlan, ImportSource, Imported, ImportedNode, NoteKind};
pub use lnc::{LncAccess, LncSession, LncStatus, MAILBOX as LNC_MAILBOX, NewLncSession};
pub use lndhub::{HubAccount, LndHub};
use memory::Memory;
use routes::History;
pub use routes::{FailedChannel, Route, RouteFailure, RouteHop};
pub use settings::ImageSettings;
use settings::SettingsFile;
pub use snapshots::Snapshot;
use snapshots::SnapshotStore;
pub use state::{Event, MovedPort, NetworkState, NetworkSummary, NodeState, NodeStatus};
pub use statistics::{NodeStatistics, PaymentCount, Statistics};
use store::Store;
pub use templates::{PlannedChannel, SetupProgress, Template, TemplateNode};
pub use tor::Tor;
pub use tunnel::Tunnel;
pub use updates::{DOWNLOADS, newer_version};
pub use versions::{VersionChange, version_changes};

/// Coinbase outputs mature after 100 blocks, so this leaves one spendable reward.
const MATURE_HEIGHT: u32 = 101;
/// Enough for every implementation to treat a channel or deposit as final.
const CONFIRMATIONS: u32 = 6;
const START_TIMEOUT: Duration = Duration::from_secs(120);
const TUNNEL_TIMEOUT: Duration = Duration::from_secs(120);
const TOR_TIMEOUT: Duration = Duration::from_secs(180);
const SETTLE_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a start waits for channels that are connected but not usable yet.
const PENDING_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a view of a network waits for a node that accepts connections but never answers.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
const RETRY_INTERVAL: Duration = Duration::from_millis(150);

type NodeKey = (String, String);
/// The container is kept to notice a node that was recreated, also by another program.
type Connection = (Running, Arc<dyn LightningNode>);

pub struct Engine {
    runtime: Runtime,
    store: Store,
    memory: Memory,
    settings: SettingsFile,
    snapshots: SnapshotStore,
    saved_keys: SavedKeys,
    events: broadcast::Sender<Event>,
    connections: Mutex<HashMap<NodeKey, Connection>>,
    /// Public addresses that are known to work.
    reachable: Mutex<HashSet<String>>,
    /// Held while containers of a network are created or removed, one entry per network.
    changing: Turns,
    /// Held while channels of a network are opened, one entry per network.
    opening: Turns,
    auto_mine_schedule: std::sync::Mutex<automine::Schedule>,
    /// Wakes [`Engine::auto_mine`] up when an interval was changed.
    auto_mine_changed: Notify,
    auto_payments: std::sync::Mutex<autopay::Payments>,
    /// Wakes [`Engine::auto_pay`] up when the settings of a network were changed.
    auto_pay_changed: Notify,
    watched: std::sync::Mutex<statistics::Watched>,
    /// Wakes [`Engine::watch_statistics`] up when there is something new to watch.
    watched_changed: Notify,
    shutting_down: watch::Sender<bool>,
}

#[derive(Clone)]
struct Access {
    runtime: Runtime,
    network: String,
    node: String,
    ports: Ports,
}

impl Access {
    /// A node that crashed can keep its container running and a command in it waiting forever.
    async fn limit<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        timeout(ANSWER_TIMEOUT, work)
            .await
            .unwrap_or_else(|_| Err(Error::Timeout(format!("{} to answer", self.node))))
    }
}

#[async_trait]
impl NodeAccess for Access {
    async fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        self.limit(self.runtime.read_file(&self.network, &self.node, path))
            .await
    }

    fn host_port(&self, container_port: u16) -> Result<u16> {
        self.ports.get(&container_port).copied().ok_or_else(|| {
            Error::node(
                &self.node,
                format!("port {container_port} is not published"),
            )
        })
    }

    async fn exec(&self, command: &[&str]) -> Result<String> {
        self.limit(self.runtime.exec(&self.network, &self.node, command))
            .await
    }

    fn share(&self) -> Arc<dyn NodeAccess> {
        Arc::new(self.clone())
    }
}

fn lightning_driver(spec: &NodeSpec) -> Result<&'static dyn Driver> {
    driver(spec.kind)
        .ok_or_else(|| Error::invalid(format!("`{}` is not a Lightning node", spec.name)))
}

/// Fails if a node has a startup command that cannot work.
fn check_command(node: &NodeSpec, bitcoind_host: &str) -> Result<()> {
    match node.kind.is_lightning() {
        true => lightning_container(node, bitcoind_host),
        false => Bitcoind::container(node),
    }
    .map(drop)
}

fn lightning_container(node: &NodeSpec, bitcoind_host: &str) -> Result<ContainerSpec> {
    let tor_host = Helper::Tor.host(&node.name);
    lightning_driver(node)?.container(&NodeContext {
        spec: node,
        bitcoind_host,
        tor: node.tor.then(|| tor::access(&tor_host)),
    })
}

/// Fails if a node would not work with Bitcoin Core, or if its image cannot be made.
fn check_nodes(bitcoind: &NodeSpec, nodes: &[&NodeSpec]) -> Result<()> {
    for node in nodes {
        check_lnd(node, bitcoind)?;
    }
    for node in nodes.iter().filter(|n| n.kind == NodeKind::Eclair) {
        check_bitcoind(bitcoind)?;
        eclair_image(node)?;
    }
    Ok(())
}

/// The image of an Eclair node and what builds it. `None` if the node brings its own image.
///
/// Boltyard's image is never downloaded: it is not published, and somebody else could take its name.
fn eclair_image(node: &NodeSpec) -> Result<Option<(String, &'static str)>> {
    if node.image.is_some() {
        return Ok(None);
    }
    let version = node.version.as_deref();
    let version = version.unwrap_or_else(|| default_version(NodeKind::Eclair));
    let dockerfile = eclair_dockerfile(version).ok_or_else(|| {
        Error::invalid(format!(
            "Boltyard has no image of Eclair {version}. Use {}, or set `image` of `{}` to an image \
             that you have",
            default_version(NodeKind::Eclair),
            node.name
        ))
    })?;
    Ok(Some((image(node), dockerfile)))
}

/// The port of the API that can be used from outside this computer.
fn remote_port(spec: &NodeSpec) -> Result<u16> {
    lightning_driver(spec)?
        .capabilities(spec)
        .remote_port
        .ok_or_else(|| Error::invalid(format!("`{}` cannot be reached from outside", spec.name)))
}

/// Where Boltyard keeps its files: `$BOLTYARD_HOME`, or `~/.boltyard`.
pub fn default_home() -> Result<PathBuf> {
    std::env::var_os("BOLTYARD_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(std::env::home_dir()?.join(".boltyard")))
        .ok_or_else(|| Error::invalid("no home directory, set BOLTYARD_HOME"))
}

/// Polls until `check` returns a value. Unreachable nodes are retried, other errors are final.
///
/// Takes a plain closure because futures from async closures cannot be proven `Send`, which the
/// desktop app needs.
async fn wait_for<T, F, Fut>(what: &str, timeout: Duration, mut check: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Option<T>>>,
{
    let deadline = Instant::now() + timeout;
    let mut last_error = None;
    // A check that hangs must not outlast the deadline.
    while let Ok(checked) = timeout_at(deadline, check()).await {
        match checked {
            Ok(Some(value)) => return Ok(value),
            Ok(None) => last_error = None,
            Err(e @ Error::Unreachable { .. }) => last_error = Some(e),
            Err(e) => return Err(e),
        }
        sleep(RETRY_INTERVAL).await;
    }
    Err(Error::Timeout(
        last_error.map_or_else(|| what.into(), |e| format!("{what} ({e})")),
    ))
}

/// Gives up on a node that takes too long, so that it never holds up a view of the others.
async fn answer<T>(node: &str, work: impl Future<Output = Result<T>>) -> Result<T> {
    timeout(ANSWER_TIMEOUT, work)
        .await
        .unwrap_or_else(|_| Err(Error::unreachable(node, "it does not answer")))
}

async fn is_synced(node: &dyn LightningNode, height: u32) -> Result<Option<()>> {
    let info = node.info().await?;
    Ok((info.synced && info.block_height >= height).then_some(()))
}

fn not_running(node: &str) -> Error {
    Error::invalid(format!("`{node}` is not running"))
}

fn quitting() -> Error {
    Error::invalid("Boltyard is quitting")
}

/// Whose turn it is on each network, and how many turns there were.
type Turns = Mutex<HashMap<String, Arc<Mutex<u64>>>>;

async fn turn(turns: &Turns, network: &str) -> Arc<Mutex<u64>> {
    let mut turns = turns.lock().await;
    turns.entry(network.into()).or_default().clone()
}

/// Waits for its turn on a network.
async fn lock(turns: &Turns, network: &str) -> OwnedMutexGuard<u64> {
    let mut guard = turn(turns, network).await.lock_owned().await;
    *guard += 1;
    guard
}

impl Engine {
    pub async fn new(home: &Path) -> Result<Self> {
        Ok(Self {
            runtime: Runtime::connect().await?,
            store: Store::open(home)?,
            memory: Memory::new(home),
            settings: SettingsFile::new(home),
            snapshots: SnapshotStore::new(home),
            saved_keys: SavedKeys::new(home),
            events: broadcast::channel(256).0,
            connections: Mutex::default(),
            reachable: Mutex::default(),
            changing: Mutex::default(),
            opening: Mutex::default(),
            auto_mine_schedule: std::sync::Mutex::default(),
            auto_mine_changed: Notify::new(),
            auto_payments: std::sync::Mutex::default(),
            auto_pay_changed: Notify::new(),
            watched: std::sync::Mutex::default(),
            watched_changed: Notify::new(),
            shutting_down: watch::Sender::new(false),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Waits for other changes to the network's containers to finish, so that adding several nodes
    /// in a row never creates the same container twice.
    async fn change(&self, network: &str) -> OwnedMutexGuard<u64> {
        lock(&self.changing, network).await
    }

    /// Like [`Engine::change`], but gives up when a change is being made right now.
    async fn try_change(&self, network: &str) -> Option<OwnedMutexGuard<u64>> {
        turn(&self.changing, network).await.try_lock_owned().ok()
    }

    /// How many changes were made so far, to notice one that began and ended meanwhile. `None`
    /// while one is being made.
    async fn changes(&self, network: &str) -> Option<u64> {
        self.try_change(network).await.map(|count| *count)
    }

    fn emit(&self, network: &str, node: &str, status: NodeStatus) {
        // Sending fails only when nobody listens, which is normal for the CLI.
        let _ = self.events.send(Event {
            network: network.into(),
            node: node.into(),
            status,
            moved_ports: Vec::new(),
        });
    }

    /// Says which ports a node had to give up, so that clients can warn about saved addresses.
    fn emit_moved(&self, network: &str, node: &str, started: &Started) {
        if !started.moved.is_empty() {
            let _ = self.events.send(Event {
                network: network.into(),
                node: node.into(),
                status: NodeStatus::Starting,
                moved_ports: started.moved.iter().map(MovedPort::from).collect(),
            });
        }
    }

    pub fn create(&self, spec: &NetworkSpec) -> Result<()> {
        let mut spec = spec.clone();
        for node in &mut spec.nodes {
            // Only says where a renamed node keeps its data, and a new network has none yet. In a
            // copy of another network, it could clash with a new node.
            node.volume = None;
        }
        // Versions that somebody chose stay, and are refused below if they do not work.
        let mut changes = version_changes(&spec.nodes);
        changes.retain(|c| spec.node(&c.name).is_ok_and(|n| n.version.is_none()));
        versions::apply(&changes, &mut spec.nodes);
        check_nodes(
            spec.bitcoind()?,
            &spec.lightning_nodes().collect::<Vec<_>>(),
        )?;
        self.store.create(&spec)?;
        self.memory.forget_network(&spec.name);
        Ok(())
    }

    /// Plans a network from node counts without creating it, using the versions chosen in
    /// the settings.
    ///
    /// The versions are written into the network, so changing a setting later never upgrades a
    /// network behind the user's back.
    pub fn draft(&self, name: &str, counts: &[(NodeKind, usize)]) -> Result<NetworkSpec> {
        let settings = self.settings.load()?;
        let mut spec = NetworkSpec::generate(name, counts);
        for node in &mut spec.nodes {
            node.version = Some(settings.version(node.kind).into());
        }
        versions::apply(&version_changes(&spec.nodes), &mut spec.nodes);
        Ok(spec)
    }

    /// Plans one more node for a network that already uses the `taken` names.
    pub fn draft_node(&self, kind: NodeKind, taken: &[String]) -> Result<NodeSpec> {
        let settings = self.settings.load()?;
        let mut node = NodeSpec::new(next_name(taken), kind);
        node.version = Some(settings.version(kind).into());
        Ok(node)
    }

    /// Adds a node to a network. It starts the next time the network is brought up.
    pub fn add_node(&self, network: &str, node: NodeSpec) -> Result<()> {
        let name = node.name.clone();
        self.store.update(network, |spec| {
            check_nodes(spec.bitcoind()?, &[&node])?;
            spec.add(node)?;
            self.memory.forget(network, &name);
            Ok(())
        })
    }

    /// Adds a node, and moves others to versions that work with it, as [`version_changes`] says.
    /// Changes nothing if that is not enough.
    pub fn add_node_and_update(&self, network: &str, node: NodeSpec) -> Result<()> {
        let name = node.name.clone();
        self.store.update(network, |spec| {
            spec.add(node)?;
            versions::apply(&version_changes(&spec.nodes), &mut spec.nodes);
            check_nodes(
                spec.bitcoind()?,
                &spec.lightning_nodes().collect::<Vec<_>>(),
            )?;
            self.memory.forget(network, &name);
            Ok(())
        })
    }

    /// Replaces a node's settings. They take effect the next time the network is brought up.
    pub fn configure_node(&self, network: &str, mut node: NodeSpec) -> Result<()> {
        self.store.update(network, |spec| {
            let current = spec.node(&node.name)?;
            // Not a setting: pointing it elsewhere would lose the node's wallet.
            node.volume = current.volume.clone();
            // These have switches of their own, which others may have used since this was read.
            node.tor = current.tor;
            node.lnc = current.lnc;
            node.cashu = current.cashu;
            node.lndhub = current.lndhub;
            // One that is not changed gets better with new versions of Boltyard.
            node.command = node.command.take().filter(|command| {
                let command = command.trim();
                !command.is_empty() && command != startup(node.kind).text().trim()
            });
            if current.kind != node.kind {
                return Err(Error::invalid(format!(
                    "`{}` cannot become another implementation, because its data would not fit",
                    node.name
                )));
            }
            check_command(&node, &spec.bitcoind()?.name)?;
            match node.kind {
                NodeKind::Bitcoind => {
                    check_nodes(&node, &spec.lightning_nodes().collect::<Vec<_>>())?;
                }
                _ => check_nodes(spec.bitcoind()?, &[&node])?,
            }
            for existing in spec.nodes.iter_mut().filter(|n| n.name == node.name) {
                *existing = node.clone();
            }
            Ok(())
        })
    }

    /// The command that nodes of this kind start with, unless they have their own.
    pub fn default_command(&self, kind: NodeKind) -> String {
        startup(kind).text()
    }

    pub fn set_node_version(&self, network: &str, node: &str, version: &str) -> Result<()> {
        let mut node = self.store.load(network)?.node(node)?.clone();
        if let Some(image) = &node.image {
            return Err(Error::invalid(format!(
                "{} runs a custom image, {image}, so it has no version to change",
                node.name
            )));
        }
        node.version = Some(version.into());
        self.configure_node(network, node)
    }

    /// Permanently deletes one node and its data. Its channels are lost to their other side too.
    pub async fn remove_node(&self, network: &str, node: &str) -> Result<()> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        let target = spec.node(node)?;
        if target.cashu {
            return Err(Error::invalid(format!(
                "The Cashu mint needs {node}. Turn it off before deleting the node and its mint data."
            )));
        }
        if !target.kind.is_lightning() {
            return Err(Error::invalid(format!(
                "the network cannot work without `{node}`"
            )));
        }
        // First, so that nothing else has changed if it fails.
        self.saved_keys.delete(network, Some(node))?;
        self.remove_helpers(network, node).await?;
        self.runtime
            .remove_node(network, node, target.volume())
            .await?;
        self.connections
            .lock()
            .await
            .remove(&(network.into(), node.into()));
        self.store.update(network, |spec| {
            spec.remove(node);
            Ok(())
        })?;
        self.memory.forget(network, node);
        self.emit(network, node, NodeStatus::Stopped);
        Ok(())
    }

    /// Stops a node and renames it. It keeps its wallet, channels and host ports.
    pub async fn rename_node(&self, network: &str, node: &str, name: &str) -> Result<()> {
        let _guard = self.change(network).await;
        // Tried on a copy first, so that nothing stops for a name that cannot be used.
        self.store.load(network)?.rename(node, name)?;
        if node == name {
            return Ok(());
        }
        // Also first, so that a node never ends up with half of its new name.
        self.saved_keys.delete(network, Some(node))?;
        self.connections
            .lock()
            .await
            .remove(&(network.into(), node.into()));
        self.stop_services(network, node).await?;
        self.runtime.rename_node(network, node, name).await?;
        self.rename_services(network, node, name).await?;
        // They lead to the old name. The onion address is kept with the node's data.
        self.remove_helpers(network, node).await?;
        // First, so that the new name is never shown without its channels.
        self.memory.rename(network, node, name);
        {
            let mut watched = self.watched();
            self.store.update(network, |spec| spec.rename(node, name))?;
            watched.rename(network, node, name);
        }
        self.emit(network, name, NodeStatus::Stopped);
        Ok(())
    }

    pub fn images(&self) -> Result<Vec<ImageSettings>> {
        Ok(self.settings.load()?.images())
    }

    /// Sets the version new networks use. `None` goes back to the default.
    pub fn set_default_version(&self, kind: NodeKind, version: Option<String>) -> Result<()> {
        self.settings.set_version(kind, version)
    }

    pub async fn available_versions(&self, kind: NodeKind) -> Result<Vec<String>> {
        settings::available_versions(kind).await
    }

    /// Downloads a version now, or refreshes it when its tag has moved.
    pub async fn pull(&self, kind: NodeKind, version: &str) -> Result<()> {
        validate_tag(version)?;
        let spec = NodeSpec {
            version: Some(version.into()),
            ..NodeSpec::new("node", kind)
        };
        if kind == NodeKind::Eclair {
            return self.build_eclair(&spec).await;
        }
        self.runtime.pull(&image(&spec)).await
    }

    /// Makes the image of an Eclair node, unless it exists.
    async fn build_eclair(&self, node: &NodeSpec) -> Result<()> {
        match eclair_image(node)? {
            Some((image, dockerfile)) => self.runtime.ensure_built(&image, dockerfile).await,
            None => Ok(()),
        }
    }

    /// Opens a shell in a node's container where its command-line client just works.
    pub async fn terminal(&self, network: &str, node: &str) -> Result<Terminal> {
        let spec = self.store.load(network)?;
        let node = spec.node(node)?;
        let programs = cli(node.kind);
        let alias = |(program, options): &_| format!("alias {program}='{program} {options}'\n");
        let aliases: String = programs.iter().map(alias).collect();
        let names: Vec<_> = programs.iter().map(|(program, _)| *program).collect();
        let ready = match names.split_last() {
            Some((last, others)) if !others.is_empty() => {
                format!("{} and {last} are", others.join(", "))
            }
            _ => format!("{} is", names[0]),
        };
        let setup = format!(
            "{aliases}PS1='{} $ '\n\
             printf '\\033[2m{ready} set up for this node. Try: {} {}\\033[0m\\n'\n",
            node.name,
            names[0],
            match node.kind {
                NodeKind::Bitcoind => "getblockchaininfo",
                NodeKind::LdkServer => "get-node-info",
                NodeKind::Lnd | NodeKind::Cln | NodeKind::Eclair | NodeKind::Litd => "getinfo",
            },
        );
        self.runtime.terminal(network, &node.name, &setup).await
    }

    pub fn spec(&self, network: &str) -> Result<NetworkSpec> {
        self.store.load(network)
    }

    pub async fn list(&self) -> Result<Vec<NetworkSummary>> {
        let running = self.runtime.running().await?;
        let summarize = |name: String| {
            let running = running.get(&name).map_or(0, Vec::len);
            // One file that cannot be used must not hide the other networks.
            let (nodes, error) = match self.store.load(&name) {
                Ok(spec) => (spec.nodes.len(), None),
                Err(e) => (running, Some(e.to_string())),
            };
            NetworkSummary {
                name,
                nodes,
                running,
                error,
            }
        };
        Ok(self.store.list()?.into_iter().map(summarize).collect())
    }

    /// Starts every node and returns once all of them are usable.
    pub async fn up(&self, network: &str) -> Result<()> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        let nodes: Vec<_> = spec.lightning_nodes().collect();
        self.until_shutdown(self.start(&spec, &nodes)).await
    }

    /// Starts one node, and bitcoind if needed. Other stopped nodes stay stopped.
    pub async fn start_node(&self, network: &str, node: &str) -> Result<()> {
        let _guard = self.change(network).await;
        self.start_one(network, node).await
    }

    /// Stops one node cleanly.
    pub async fn stop_node(&self, network: &str, node: &str) -> Result<()> {
        let _guard = self.change(network).await;
        self.store.load(network)?.node(node)?;
        self.halt(network, node).await?;
        self.stop_helpers(network, node).await
    }

    /// Restarts one node. Its tunnel stays open and keeps its address.
    pub async fn restart_node(&self, network: &str, node: &str) -> Result<()> {
        let _guard = self.change(network).await;
        self.store.load(network)?.node(node)?;
        self.halt(network, node).await?;
        self.start_one(network, node).await
    }

    async fn start_one(&self, network: &str, node: &str) -> Result<()> {
        let spec = self.store.load(network)?;
        spec.node(node)?;
        // The running nodes are included because they have to reconnect to this one.
        let running = self.runtime.running().await?;
        let running = running.get(network).map_or(&[][..], Vec::as_slice);
        let nodes: Vec<_> = spec
            .lightning_nodes()
            .filter(|n| n.name == node || running.contains(&n.name))
            .collect();
        self.until_shutdown(self.start(&spec, &nodes)).await
    }

    /// Starts bitcoind and the given Lightning nodes, and waits until they and their channels work.
    async fn start(&self, spec: &NetworkSpec, nodes: &[&NodeSpec]) -> Result<()> {
        let network = &spec.name;
        for node in [spec.bitcoind()?].iter().chain(nodes) {
            // Before anything stops.
            check_command(node, &spec.bitcoind()?.name)?;
        }
        check_nodes(spec.bitcoind()?, nodes)?;
        self.check_copies(network).await?;
        self.runtime.ensure_network(network).await?;
        if nodes.iter().any(|n| n.tor) {
            self.runtime
                .ensure_built(tor::IMAGE, tor::DOCKERFILE)
                .await?;
        }
        for node in nodes.iter().filter(|n| n.kind == NodeKind::Eclair) {
            self.build_eclair(node).await?;
        }
        for image in services::images(nodes) {
            // The nodes work without it, so a failure is left for when the service starts.
            let _ = self.runtime.ensure_image(image).await;
        }
        if nodes.iter().any(|n| n.lnc) {
            // Before anything stops, because the first download takes a while.
            self.runtime.ensure_image(lnc::IMAGE).await?;
        }

        let bitcoind = spec.bitcoind()?;
        self.emit(network, &bitcoind.name, NodeStatus::Starting);
        let container = Bitcoind::container(bitcoind)?;
        let started = self
            .runtime
            .start_node(network, &bitcoind.name, bitcoind.volume(), &container)
            .await?;
        self.emit_moved(network, &bitcoind.name, &started);
        let chain = wait_for("bitcoind to start", START_TIMEOUT, || async {
            self.ensure_running(network, &bitcoind.name).await?;
            self.chain(spec).await.map(Some)
        })
        .await?;
        if !started.kept {
            // LND misses blocks after losing bitcoind and then never catches up by itself.
            try_join_all(nodes.iter().map(|n| self.halt(network, &n.name))).await?;
        }
        // LND reports itself unsynced while the tip is old, so always add a fresh block.
        let missing = match chain.is_new_wallet().await? {
            // An imported chain can be long and still have paid nothing to this wallet.
            true => MATURE_HEIGHT,
            false => MATURE_HEIGHT.saturating_sub(chain.height().await?),
        };
        let height = chain.mine(missing.max(1)).await?;
        self.emit(network, &bitcoind.name, NodeStatus::Running);

        let mut container_ports = Vec::new();
        for node in nodes {
            let container = lightning_container(node, &bitcoind.name)?;
            container_ports.push((node.name.as_str(), container.ports));
        }
        self.runtime.claim_ports(network, &container_ports).await?;
        try_join_all(
            nodes
                .iter()
                .map(|n| self.start_lightning(network, n, &bitcoind.name, height)),
        )
        .await?;
        self.reconnect(network, nodes).await?;
        self.start_services(network, nodes).await
    }

    /// Fails while a copy of this network runs, or the network that this one is a copy of.
    ///
    /// Nodes remember the addresses of their peers, which Docker lets them reach in other networks
    /// too. Because the keys are the same, a node would take its peer's double for its peer, and
    /// close their channels over the difference.
    async fn check_copies(&self, network: &str) -> Result<()> {
        let keys = self.memory.pubkeys(network);
        for other in self.runtime.running().await?.into_keys() {
            if other != network && !keys.is_disjoint(&self.memory.pubkeys(&other)) {
                return Err(Error::invalid(format!(
                    "`{network}` and `{other}` have nodes with the same keys, so only one of them \
                     can run at a time. Stop `{other}` first"
                )));
            }
        }
        Ok(())
    }

    /// Reconnects channel peers and waits until their channels work again.
    ///
    /// Nodes do this on their own too, but with a backoff that can take minutes when all of them
    /// restart at once.
    async fn reconnect(&self, network: &str, started: &[&NodeSpec]) -> Result<()> {
        let mut nodes = HashMap::new();
        for node in started {
            let connection = self.connect(network, node).await?;
            let pubkey = connection.info().await?.pubkey;
            nodes.insert(pubkey, (*node, connection));
        }
        let nodes = &nodes;
        // New channels may still need blocks, which must not hold up the start for long.
        let patience = Instant::now() + PENDING_TIMEOUT;
        // A connection can break while others are still being made, so this goes on until all work
        // at the same time. One that never stops breaking must not hold up the start forever.
        for _ in 0..5 {
            let all = nodes.iter().map(|(pubkey, (spec, _))| async move {
                let check = || self.reconnect_node(network, pubkey, nodes, patience);
                if let Ok(Ok(Some(()))) = timeout(ANSWER_TIMEOUT, check()).await {
                    return Ok(true);
                }
                let what = format!("{} to reconnect its channels", spec.name);
                wait_for(&what, SETTLE_TIMEOUT, check).await.map(|()| false)
            });
            if try_join_all(all).await?.into_iter().all(|worked| worked) {
                break;
            }
        }
        Ok(())
    }

    /// Finishes when the channels of a node work, and connects it to the peers of those that don't.
    async fn reconnect_node(
        &self,
        network: &str,
        pubkey: &str,
        nodes: &HashMap<String, (&NodeSpec, Arc<dyn LightningNode>)>,
        patience: Instant,
    ) -> Result<Option<()>> {
        let (spec, node) = &nodes[pubkey];
        let mut settled = true;
        for channel in node.channels().await? {
            // Peers that are stopped or outside this network cannot be helped.
            let Some((peer, _)) = nodes.get(&channel.peer_pubkey) else {
                continue;
            };
            match channel.state {
                ChannelState::Inactive => {
                    settled = false;
                    if channel.opened_by_us {
                        // The peer may be mid-handshake from its own attempt; the next round tells.
                        let address = self.peer_address(network, spec, &peer.name).await?;
                        let _ = node.connect_peer(&channel.peer_pubkey, &address).await;
                    }
                }
                // Connected, but LND cannot route through it before it hears the peer's fees.
                ChannelState::Pending if channel.short_id.is_some() => {
                    settled &= Instant::now() >= patience;
                }
                ChannelState::Pending | ChannelState::Active | ChannelState::Closing => {}
            }
        }
        Ok(settled.then_some(()))
    }

    /// Where one node finds another inside their network.
    async fn peer_address(&self, network: &str, from: &NodeSpec, to: &str) -> Result<String> {
        // With Tor, LND looks names up there, where this one does not exist.
        let host = match from.tor {
            true => self.runtime.ip(network, to).await?,
            false => None,
        };
        Ok(format!("{}:{P2P_PORT}", host.as_deref().unwrap_or(to)))
    }

    async fn start_lightning(
        &self,
        network: &str,
        node: &NodeSpec,
        bitcoind_host: &str,
        height: u32,
    ) -> Result<()> {
        self.emit(network, &node.name, NodeStatus::Starting);
        // Nodes give up when they cannot register with Tor, so it has to be there first.
        if node.tor && !self.start_tor(network, node).await? {
            self.halt(network, &node.name).await?;
        }
        let container = lightning_container(node, bitcoind_host)?;
        let started = self
            .runtime
            .start_node(network, &node.name, node.volume(), &container)
            .await?;
        self.emit_moved(network, &node.name, &started);
        if !started.kept {
            // A connection made before says misleading things while the node is starting.
            self.connections
                .lock()
                .await
                .remove(&(network.into(), node.name.clone()));
        }
        if !node.tor {
            self.runtime
                .remove_helper(network, &node.name, Helper::Tor)
                .await?;
        }
        wait_for(
            &format!("{} to start", node.name),
            START_TIMEOUT,
            || async {
                self.ensure_running(network, &node.name).await?;
                is_synced(&*self.connect(network, node).await?, height).await
            },
        )
        .await?;
        // It stops working when its node restarts, and does not recover.
        let works = node.lnc && started.kept && self.is_lnc_ready(network, node).await;
        if !works {
            self.runtime
                .remove_helper(network, &node.name, Helper::Lnc)
                .await?;
        }
        if node.lnc && !works {
            self.start_lnc(network, node).await?;
        }
        self.emit(network, &node.name, NodeStatus::Running);
        Ok(())
    }

    /// Fails fast, with the node's own last words, when a container exits during startup.
    async fn ensure_running(&self, network: &str, node: &str) -> Result<()> {
        if self.runtime.running_ports(network, node).await?.is_some() {
            return Ok(());
        }
        let logs: Vec<_> = self.runtime.logs(network, node, 10, false).collect().await;
        let logs: String = logs.into_iter().flatten().collect();
        Err(Error::node(
            node,
            format!("exited during startup\n{}", logs.trim_end()),
        ))
    }

    /// Stops every node cleanly. Data and ports are kept for the next [`Engine::up`].
    pub async fn down(&self, network: &str) -> Result<()> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        // Lightning nodes go first, because some hang on shutdown without their chain source.
        try_join_all(spec.lightning_nodes().map(|n| async {
            self.halt(network, &n.name).await?;
            self.stop_helpers(network, &n.name).await
        }))
        .await?;
        self.halt(network, &spec.bitcoind()?.name).await
    }

    /// Stops every network, including those that are still starting. Nothing can be started
    /// afterwards.
    ///
    /// A network that fails to stop does not keep the others running.
    pub async fn shutdown(&self) -> Result<()> {
        self.shutting_down.send_replace(true);
        let networks = self.store.list()?;
        let stop = async |network: &String| match self.store.load(network) {
            Ok(_) => self.down(network).await,
            Err(_) => self.down_without_file(network).await,
        };
        // Those that are being imported have no file yet. They clean up by themselves, and only have
        // to be given the time for it.
        let mut changing: Vec<_> = self.changing.lock().await.keys().cloned().collect();
        changing.retain(|name| !networks.contains(name));
        join_all(changing.iter().map(|name| self.change(name))).await;
        join_all(networks.iter().map(stop))
            .await
            .into_iter()
            .collect()
    }

    /// Stops what runs of a network whose file cannot be used.
    async fn down_without_file(&self, network: &str) -> Result<()> {
        let _guard = self.change(network).await;
        let running = self.runtime.running().await?;
        let nodes = running.get(network).map_or(&[][..], Vec::as_slice);
        // Goes last, as in `down`. Without the file, only its usual name tells which one it is.
        let (chain, lightning): (Vec<_>, Vec<_>) = nodes.iter().partition(|n| *n == "bitcoind");
        for group in [lightning, chain] {
            try_join_all(group.into_iter().map(|n| async move {
                self.halt(network, n).await?;
                self.stop_helpers(network, n).await
            }))
            .await?;
        }
        Ok(())
    }

    /// Gives up on `work` when the engine shuts down, because it can take minutes.
    async fn until_shutdown<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        let mut shutting_down = self.shutting_down.subscribe();
        tokio::select! {
            biased;
            _ = shutting_down.wait_for(|down| *down) => Err(quitting()),
            result = work => result,
        }
    }

    /// Fails once the engine shuts down.
    fn check_running(&self) -> Result<()> {
        match *self.shutting_down.borrow() {
            true => Err(quitting()),
            false => Ok(()),
        }
    }

    /// Closes a stopped node's tunnel, and stops its other helpers, which then keep their ports.
    async fn stop_helpers(&self, network: &str, node: &str) -> Result<()> {
        tokio::try_join!(
            self.runtime.remove_helper(network, node, Helper::Tunnel),
            self.close_service_tunnels(network, node),
            self.runtime.stop_helper(network, node, Helper::Tor),
            self.runtime.stop_helper(network, node, Helper::Lnc),
        )?;
        Ok(())
    }

    async fn remove_helpers(&self, network: &str, node: &str) -> Result<()> {
        tokio::try_join!(
            self.remove_services(network, node),
            self.runtime.remove_helper(network, node, Helper::Tunnel),
            self.runtime.remove_helper(network, node, Helper::Tor),
            self.runtime.remove_helper(network, node, Helper::Lnc),
        )?;
        Ok(())
    }

    /// Fails with a helper's own last words when it is not running.
    async fn ensure_helper(&self, network: &str, node: &str, helper: Helper) -> Result<()> {
        if self
            .runtime
            .is_helper_running(network, node, helper)
            .await?
        {
            return Ok(());
        }
        let logs = self.runtime.helper_logs(network, node, helper, 5);
        let logs: String = logs
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .flatten()
            .collect();
        Err(Error::node(helper.host(node), logs.trim_end()))
    }

    /// Starts a node's Tor process and waits until the node can use it. Returns whether it was
    /// running before.
    async fn start_tor(&self, network: &str, node: &NodeSpec) -> Result<bool> {
        let api_port = remote_port(node)?;
        let helper = HelperSpec {
            image: tor::IMAGE,
            entrypoint: None,
            cmd: tor::command(),
            env: tor::env(&node.name, P2P_PORT, api_port),
            port: Some(tor::SOCKS_PORT),
            volume: Some((node.volume(), tor::NODE_DIR)),
        };
        let kept = self
            .runtime
            .start_helper(network, &node.name, Helper::Tor, helper)
            .await?;
        wait_for("Tor to start", START_TIMEOUT, || async {
            self.ensure_helper(network, &node.name, Helper::Tor).await?;
            Ok(self.onion_host(network, &node.name).await)
        })
        .await?;
        Ok(kept)
    }

    /// The onion address of a node's API, or `None` while Tor is not running or still starting.
    async fn onion_host(&self, network: &str, node: &str) -> Option<String> {
        let output = self
            .runtime
            .helper_exec(network, node, Helper::Tor, tor::ADDRESS)
            .await;
        output.ok().map(|host| host.trim().to_owned())
    }

    /// Turns Tor on or off for a node. A running node is restarted, a stopped one stays stopped.
    pub async fn set_tor(&self, network: &str, node: &str, on: bool) -> Result<()> {
        self.change_node(network, node, |spec| spec.tor = on).await
    }

    /// Changes a node's settings, and restarts it if it is running and they make a difference.
    async fn change_node(
        &self,
        network: &str,
        node: &str,
        change: impl Fn(&mut NodeSpec),
    ) -> Result<()> {
        let _guard = self.change(network).await;
        self.store.update(network, |spec| {
            spec.node(node)?;
            for existing in spec.nodes.iter_mut().filter(|n| n.name == node) {
                change(existing);
            }
            Ok(())
        })?;
        if self.runtime.running_ports(network, node).await?.is_some() {
            self.start_one(network, node).await?;
        }
        Ok(())
    }

    /// How to reach a running node over Tor. `None` without Tor, and until its address works.
    pub async fn tor(&self, network: &str, node: &str) -> Result<Option<Tor>> {
        let spec = self.store.load(network)?;
        let node = spec.node(node)?;
        let name = &node.name;
        let Some(proxy) = self.runtime.helper_port(network, name, Helper::Tor).await? else {
            return Ok(None);
        };
        let Some(host) = self.onion_host(network, name).await else {
            return Ok(None);
        };
        let port = remote_port(node)?;
        let info = self.connect(network, node).await?.info().await?;
        let ports = self.ports(network, name).await?;
        let access = self.access(network, name, &ports);
        let address = format!("{host}:{port}");
        for address in [Some(&address), info.onion.as_ref()].into_iter().flatten() {
            let command = tor::is_published(address);
            let command = command.each_ref().map(String::as_str);
            let published = self
                .runtime
                .helper_exec(network, name, Helper::Tor, &command)
                .await;
            if published.is_err() {
                return Ok(None);
            }
        }
        let (link, secret) = lightning_driver(node)?
            .wallet_link(&access, &address)
            .await?;
        Ok(Some(Tor {
            url: format!("https://{address}"),
            link,
            secret,
            peer: info.onion.map(|onion| format!("{}@{onion}", info.pubkey)),
            socks: format!("127.0.0.1:{proxy}"),
        }))
    }

    /// Waits until a running node can be reached over Tor.
    pub async fn wait_for_tor(&self, network: &str, node: &str) -> Result<Tor> {
        if !self.store.load(network)?.node(node)?.tor {
            return Err(Error::invalid(format!("`{node}` does not use Tor")));
        }
        self.ports(network, node).await?;
        wait_for("the onion address to work", TOR_TIMEOUT, || async {
            self.ensure_helper(network, node, Helper::Tor).await?;
            self.tor(network, node).await
        })
        .await
    }

    /// Starts a node's Lightning Terminal and waits until it can serve apps.
    async fn start_lnc(&self, network: &str, node: &NodeSpec) -> Result<()> {
        let helper = HelperSpec {
            image: lnc::IMAGE,
            entrypoint: Some(lnc::entrypoint()),
            cmd: Vec::new(),
            env: lnc::env(&node.name),
            port: None,
            volume: Some((node.volume(), lnc::NODE_DIR)),
        };
        self.runtime
            .start_helper(network, &node.name, Helper::Lnc, helper)
            .await?;
        wait_for("Lightning Terminal to start", START_TIMEOUT, || async {
            self.ensure_helper(network, &node.name, Helper::Lnc).await?;
            // The command fails until there is something that answers.
            let Ok(status) = self.lnc_exec(network, node, lnc::status()).await else {
                return Ok(None);
            };
            Ok(lnc::is_ready(&status)?.then_some(()))
        })
        .await
    }

    async fn is_lnc_ready(&self, network: &str, node: &NodeSpec) -> bool {
        let status = self.lnc_exec(network, node, lnc::status()).await;
        status.is_ok_and(|s| lnc::is_ready(&s).unwrap_or(false))
    }

    /// Runs `litcli` in the Lightning Terminal next to a node, or in the node if it is one itself.
    async fn lnc_exec(&self, network: &str, node: &NodeSpec, args: Vec<String>) -> Result<String> {
        let command = litcli(if node.lnc { lnc::LIT_DIR } else { LIT_DIR }, args);
        let command: Vec<_> = command.iter().map(String::as_str).collect();
        match node.lnc {
            true => {
                self.runtime
                    .helper_exec(network, &node.name, Helper::Lnc, &command)
                    .await
            }
            false => self.runtime.exec(network, &node.name, &command).await,
        }
    }

    /// Turns Lightning Node Connect on or off for a node. A running node is restarted, a stopped
    /// one stays stopped. Sessions are kept, and work again when it is turned back on.
    pub async fn set_lnc(&self, network: &str, node: &str, on: bool) -> Result<()> {
        self.change_node(network, node, |spec| spec.lnc = on).await
    }

    /// Fails unless a node can manage sessions right now.
    async fn lnc_node(&self, network: &str, node: &str) -> Result<NodeSpec> {
        let node = self.store.load(network)?.node(node)?.clone();
        if !node.has_lnc() {
            return Err(Error::invalid(format!(
                "`{}` does not use Lightning Node Connect",
                node.name
            )));
        }
        self.ports(network, &node.name).await?;
        if node.lnc {
            self.ensure_helper(network, &node.name, Helper::Lnc).await?;
        }
        Ok(node)
    }

    /// Every session, also those that have ended, newest first.
    pub async fn lnc_sessions(&self, network: &str, node: &str) -> Result<Vec<LncSession>> {
        let node = self.lnc_node(network, node).await?;
        lnc::sessions(&self.lnc_exec(network, &node, lnc::list()).await?)
    }

    /// Lets one app use a node. Its phrase has to be used within ten minutes.
    pub async fn add_lnc_session(
        &self,
        network: &str,
        node: &str,
        session: &NewLncSession,
    ) -> Result<LncSession> {
        let command = lnc::add(session)?;
        let node = self.lnc_node(network, node).await?;
        lnc::added(&self.lnc_exec(network, &node, command).await?)
    }

    /// Disconnects an app for good.
    pub async fn revoke_lnc_session(&self, network: &str, node: &str, id: &str) -> Result<()> {
        let sessions = self.lnc_sessions(network, node).await?;
        let session = sessions.iter().find(|s| s.id == id && s.ended_at.is_none());
        let session = session.ok_or_else(|| Error::NotFound {
            what: "open session",
            name: id.into(),
        })?;
        let node = self.lnc_node(network, node).await?;
        self.lnc_exec(network, &node, lnc::revoke(session)).await?;
        Ok(())
    }

    /// Where a browser can use a running node.
    pub async fn web(&self, network: &str, node: &str) -> Result<WebInterface> {
        let spec = self.store.load(network)?;
        let node = spec.node(node)?;
        let ports = self.ports(network, &node.name).await?;
        self.web_of(network, node, &ports)
            .ok_or_else(|| Error::invalid(format!("`{}` has no web interface", node.name)))
    }

    fn web_of(&self, network: &str, node: &NodeSpec, ports: &Ports) -> Option<WebInterface> {
        driver(node.kind)?.web(&self.access(network, &node.name, ports))
    }

    /// Gives a running node a public address. It lasts until the node or the network is stopped.
    pub async fn open_tunnel(&self, network: &str, node: &str) -> Result<Tunnel> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        let port = remote_port(spec.node(node)?)?;
        self.ports(network, node).await?;
        if let Some(tunnel) = self.tunnel(network, node).await? {
            return Ok(tunnel);
        }
        // One that is still running never became reachable, for instance after an interruption.
        self.runtime
            .remove_helper(network, node, Helper::Tunnel)
            .await?;
        let helper = HelperSpec {
            image: tunnel::IMAGE,
            entrypoint: None,
            cmd: tunnel::command(node, port),
            env: Vec::new(),
            port: Some(tunnel::STATUS_PORT),
            volume: None,
        };
        let open = async {
            self.runtime
                .start_helper(network, node, Helper::Tunnel, helper)
                .await?;
            wait_for("the tunnel to become reachable", TUNNEL_TIMEOUT, || async {
                self.ensure_helper(network, node, Helper::Tunnel).await?;
                self.tunnel(network, node).await
            })
            .await
        };
        let opened = self.until_shutdown(open).await;
        if opened.is_err() {
            self.runtime
                .remove_helper(network, node, Helper::Tunnel)
                .await?;
        }
        opened
    }

    pub async fn close_tunnel(&self, network: &str, node: &str) -> Result<()> {
        let _guard = self.change(network).await;
        self.store.load(network)?.node(node)?;
        self.runtime
            .remove_helper(network, node, Helper::Tunnel)
            .await
    }

    /// The public host name of a tunnel, or `None` until it works.
    async fn reachable_host(&self, status_port: u16) -> Result<Option<String>> {
        let Some(host) = tunnel::host(status_port).await? else {
            return Ok(None);
        };
        if !self.reachable.lock().await.contains(&host) {
            if !tunnel::is_reachable(&host).await {
                return Ok(None);
            }
            self.reachable.lock().await.insert(host.clone());
        }
        Ok(Some(host))
    }

    /// A node's open tunnel, with what is needed to use it. `None` until its address works.
    pub async fn tunnel(&self, network: &str, node: &str) -> Result<Option<Tunnel>> {
        let spec = self.store.load(network)?;
        let node = spec.node(node)?;
        let Some(port) = self
            .runtime
            .helper_port(network, &node.name, Helper::Tunnel)
            .await?
        else {
            return Ok(None);
        };
        let Some(host) = self.reachable_host(port).await? else {
            return Ok(None);
        };
        let ports = self.ports(network, &node.name).await?;
        let access = self.access(network, &node.name, &ports);
        let (link, secret) = lightning_driver(node)?
            .wallet_link(&access, &format!("{host}:443"))
            .await?;
        Ok(Some(Tunnel {
            url: format!("https://{host}"),
            link,
            secret,
        }))
    }

    async fn halt(&self, network: &str, node: &str) -> Result<()> {
        self.connections
            .lock()
            .await
            .remove(&(network.into(), node.into()));
        self.stop_services(network, node).await?;
        self.runtime.stop_node(network, node).await?;
        self.emit(network, node, NodeStatus::Stopped);
        Ok(())
    }

    /// Permanently deletes a network, its containers, all of their data and its snapshots.
    pub async fn remove(&self, network: &str) -> Result<()> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        self.saved_keys.delete(network, None)?;
        try_join_all(
            spec.lightning_nodes()
                .map(|n| self.remove_helpers(network, &n.name)),
        )
        .await?;
        try_join_all(
            spec.nodes
                .iter()
                .map(|n| self.runtime.remove_node(network, &n.name, n.volume())),
        )
        .await?;
        self.runtime.remove_snapshots(network, None).await?;
        self.snapshots.delete_all(network)?;
        self.runtime.remove_network(network).await?;
        self.connections
            .lock()
            .await
            .retain(|(n, _), _| n != network);
        self.store.delete(network)?;
        self.memory.forget_network(network);
        self.watched().forget(network);
        Ok(())
    }

    async fn ports(&self, network: &str, node: &str) -> Result<Ports> {
        let ports = self.runtime.running_ports(network, node).await?;
        ports.ok_or_else(|| not_running(node))
    }

    fn access(&self, network: &str, node: &str, ports: &Ports) -> Access {
        Access {
            runtime: self.runtime.clone(),
            network: network.into(),
            node: node.into(),
            ports: ports.clone(),
        }
    }

    async fn chain(&self, spec: &NetworkSpec) -> Result<Bitcoind> {
        let node = &spec.bitcoind()?.name;
        let ports = self.ports(&spec.name, node).await?;
        let access = self.access(&spec.name, node, &ports);
        Bitcoind::connect(node, &access).await
    }

    async fn connect(&self, network: &str, spec: &NodeSpec) -> Result<Arc<dyn LightningNode>> {
        let running = self.runtime.running_node(network, &spec.name).await?;
        let running = running.ok_or_else(|| not_running(&spec.name))?;
        let key = (network.to_owned(), spec.name.clone());
        if let Some((known, node)) = self.connections.lock().await.get(&key)
            && *known == running
        {
            return Ok(node.clone());
        }
        // The lock is not held here, so one slow node never blocks calls to the others.
        let access = self.access(network, &spec.name, &running.ports);
        let node = lightning_driver(spec)?.connect(&spec.name, &access).await?;
        self.connections
            .lock()
            .await
            .insert(key, (running, node.clone()));
        Ok(node)
    }

    async fn node(&self, spec: &NetworkSpec, name: &str) -> Result<Arc<dyn LightningNode>> {
        self.connect(&spec.name, spec.node(name)?).await
    }

    /// A view of a network. A node that does not answer is reported, not treated as an error, and
    /// shown with what it last said about itself.
    pub async fn state(&self, network: &str) -> Result<NetworkState> {
        let spec = self.store.load(network)?;
        let (mut nodes, tunnels, tor, lnc, mints, hubs) = tokio::try_join!(
            try_join_all(spec.nodes.iter().map(|n| self.node_state(&spec, n))),
            self.runtime.helped(network, Helper::Tunnel),
            self.runtime.helped(network, Helper::Tor),
            self.runtime.helped(network, Helper::Lnc),
            self.runtime.helped(network, Helper::Mint),
            self.runtime.helped(network, Helper::LndHub),
        )?;
        for node in &mut nodes {
            node.tunnel = tunnels.contains(&node.name);
            node.tor = tor.contains(&node.name);
            node.cashu_running = mints.contains(&node.name);
            node.lndhub_running = hubs.contains(&node.name);
            let built_in = node.capabilities.is_some_and(|c| c.lnc_built_in);
            node.lnc = lnc.contains(&node.name) || built_in && node.status == NodeStatus::Running;
        }
        self.memory.complete(network, &mut nodes);
        Ok(NetworkState {
            name: spec.name,
            mine_every: spec.mine_every,
            next_block_at: self.next_block_at(network),
            payments: spec.payments,
            payment_tally: self.auto_pay_tally(network),
            nodes,
        })
    }

    async fn node_state(&self, spec: &NetworkSpec, node: &NodeSpec) -> Result<NodeState> {
        let mut state = NodeState::stopped(node, driver(node.kind).map(|d| d.capabilities(node)));
        let Some(ports) = self.runtime.running_ports(&spec.name, &node.name).await? else {
            return Ok(state);
        };
        state.web = self.web_of(&spec.name, node, &ports);
        state.ports = ports;
        state.status = NodeStatus::Running;
        let filled = answer(&node.name, async {
            match driver(node.kind) {
                None => self.fill_chain(spec, &mut state).await,
                Some(_) => self.fill_lightning(spec, node, &mut state).await,
            }
        });
        if let Err(e) = filled.await {
            state.status = NodeStatus::Starting;
            state.error = Some(e.to_string());
        }
        Ok(state)
    }

    async fn fill_chain(&self, spec: &NetworkSpec, state: &mut NodeState) -> Result<()> {
        let chain = self.chain(spec).await?;
        state.block_height = Some(chain.height().await?);
        state.balance.onchain_sat = chain.balance_sat().await?;
        state.balance.onchain_spendable_sat = state.balance.onchain_sat;
        Ok(())
    }

    async fn fill_lightning(
        &self,
        spec: &NetworkSpec,
        node: &NodeSpec,
        state: &mut NodeState,
    ) -> Result<()> {
        let node = self.connect(&spec.name, node).await?;
        let (info, balance, channels) =
            tokio::try_join!(node.info(), node.balance(), node.channels())?;
        state.block_height = Some(info.block_height);
        state.info = Some(info);
        state.balance = balance;
        state.channels = channels;
        Ok(())
    }

    pub async fn mine(&self, network: &str, blocks: u32) -> Result<u32> {
        if !(1..=1000).contains(&blocks) {
            return Err(Error::invalid("mine between 1 and 1000 blocks at a time"));
        }
        self.chain(&self.store.load(network)?)
            .await?
            .mine(blocks)
            .await
    }

    /// Sends coins to a node, confirms them, and waits until the node can see them.
    pub async fn fund(&self, network: &str, node: &str, amount_sat: u64) -> Result<()> {
        let spec = self.store.load(network)?;
        self.fund_all(&spec, &[node], amount_sat).await
    }

    /// Opens a channel, confirms it, and waits until both ends can use it.
    pub async fn open_channel(
        &self,
        network: &str,
        from: &str,
        to: &str,
        capacity_sat: u64,
    ) -> Result<Channel> {
        let spec = self.store.load(network)?;
        let channel = PlannedChannel {
            from: from.into(),
            to: to.into(),
            capacity_sat,
            push_sat: 0,
        };
        templates::validate(&spec, std::slice::from_ref(&channel))?;
        let mut opened = self.open_channels(&spec, &[&channel]).await?;
        Ok(opened.remove(0))
    }

    /// Closes a channel by its funding outpoint and confirms the closing transaction.
    pub async fn close_channel(
        &self,
        network: &str,
        node: &str,
        outpoint: &str,
        force: bool,
    ) -> Result<()> {
        let spec = self.store.load(network)?;
        let (chain, node) = tokio::try_join!(self.chain(&spec), self.node(&spec, node))?;
        let channel = node
            .channels()
            .await?
            .into_iter()
            .find(|c| c.funding_outpoint.as_deref() == Some(outpoint))
            .ok_or_else(|| Error::NotFound {
                what: "channel",
                name: outpoint.into(),
            })?;
        node.close_channel(&channel, force).await?;
        // Looks at the channel's own money, because somebody else can mine a block at any time.
        wait_for("the closing transaction", SETTLE_TIMEOUT, || async {
            Ok((!chain.is_unspent(outpoint).await?).then_some(()))
        })
        .await?;
        chain.mine(CONFIRMATIONS).await?;
        Ok(())
    }

    pub async fn create_invoice(
        &self,
        network: &str,
        node: &str,
        amount_msat: u64,
        memo: &str,
    ) -> Result<Invoice> {
        let spec = self.store.load(network)?;
        self.node(&spec, node)
            .await?
            .create_invoice(amount_msat, memo)
            .await
    }

    pub async fn pay_invoice(&self, network: &str, node: &str, bolt11: &str) -> Result<Payment> {
        let spec = self.store.load(network)?;
        let payer = self.node(&spec, node).await?;
        // A payment that is on hold can take forever, so it counts as done once it has arrived.
        let Some((receiver, invoice)) = self.find_hold_invoice(&spec, bolt11).await else {
            return payer.pay_invoice(bolt11).await;
        };
        tokio::select! {
            // Nodes go on with a payment when nobody waits for it any more.
            result = payer.pay_invoice(bolt11) => result,
            payment = hold::arrival(&*receiver, invoice) => payment,
        }
    }

    /// The latest payments between the network's running nodes, and the way they went.
    pub async fn payments(&self, network: &str) -> Result<Vec<Route>> {
        let spec = self.store.load(network)?;
        let nodes = try_join_all(
            spec.lightning_nodes()
                .map(|n| self.history(network, n, routes::LIMIT)),
        )
        .await?;
        Ok(routes::trace(
            &nodes.into_iter().flatten().collect::<Vec<_>>(),
        ))
    }

    /// What a node remembers, with at least its `latest` payments. `None` for a node that is not
    /// running yet or any more.
    async fn history(
        &self,
        network: &str,
        node: &NodeSpec,
        latest: usize,
    ) -> Result<Option<History>> {
        if self
            .runtime
            .running_ports(network, &node.name)
            .await?
            .is_none()
        {
            return Ok(None);
        }
        let read = async {
            let connection = self.connect(network, node).await?;
            let hides = driver(node.kind).is_some_and(|d| d.capabilities(node).create_offers);
            let paid_offers = async {
                match hides {
                    true => connection.paid_offers().await,
                    false => Ok(Vec::new()),
                }
            };
            let (info, channels, sent, forwards, paid_offers) = tokio::try_join!(
                connection.info(),
                connection.channels(),
                connection.sent_payments(latest),
                connection.forwards(),
                paid_offers,
            )?;
            Ok(History {
                name: node.name.clone(),
                pubkey: info.pubkey,
                channels,
                sent,
                forwards,
                paid_offers,
            })
        };
        match answer(&node.name, read).await {
            Err(Error::Unreachable { .. }) => Ok(None),
            history => history.map(Some),
        }
    }

    pub fn logs(
        &self,
        network: &str,
        node: &str,
        tail: u32,
        follow: bool,
    ) -> Result<impl Stream<Item = Result<String>> + Send + 'static> {
        self.store.load(network)?.node(node)?;
        Ok(self.runtime.logs(network, node, tail, follow))
    }
}

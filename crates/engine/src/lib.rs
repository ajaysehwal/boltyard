//! Turns network specs into running networks and exposes everything a client can do with them.
//!
//! The CLI and the desktop app are both thin layers over [`Engine`].

mod settings;
mod state;
mod store;
mod tunnel;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use boltyard_adapters::{Bitcoind, P2P_PORT, cli, driver, image};
use boltyard_core::{
    Channel, ChannelState, Credential, Driver, Error, Invoice, LightningNode, NetworkSpec,
    NodeAccess, NodeContext, NodeKind, NodeSpec, Payment, Result, next_name, validate_tag,
};
use boltyard_runtime::{Ports, Runtime};
pub use boltyard_runtime::{Terminal, TerminalInput};
use futures_util::{Stream, StreamExt, future::try_join_all};
use tokio::{
    sync::{Mutex, OwnedMutexGuard, broadcast},
    time::{Instant, sleep},
};

pub use settings::ImageSettings;
use settings::SettingsFile;
pub use state::{Event, NetworkState, NetworkSummary, NodeState, NodeStatus};
use store::Store;
pub use tunnel::Tunnel;

/// Coinbase outputs mature after 100 blocks, so this leaves one spendable reward.
const MATURE_HEIGHT: u32 = 101;
/// Enough for every implementation to treat a channel or deposit as final.
const CONFIRMATIONS: u32 = 6;
const START_TIMEOUT: Duration = Duration::from_secs(120);
const TUNNEL_TIMEOUT: Duration = Duration::from_secs(120);
const SETTLE_TIMEOUT: Duration = Duration::from_secs(60);
const RETRY_INTERVAL: Duration = Duration::from_millis(150);

type NodeKey = (String, String);
/// The ports are kept to notice a node that was recreated elsewhere.
type Connection = (Ports, Arc<dyn LightningNode>);

pub struct Engine {
    runtime: Runtime,
    store: Store,
    settings: SettingsFile,
    events: broadcast::Sender<Event>,
    connections: Mutex<HashMap<NodeKey, Connection>>,
    /// Public addresses that are known to work.
    reachable: Mutex<HashSet<String>>,
    /// Held while containers of a network are created or removed, one entry per network.
    changing: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

struct Access<'a> {
    runtime: &'a Runtime,
    network: &'a str,
    node: &'a str,
    ports: &'a Ports,
}

#[async_trait]
impl NodeAccess for Access<'_> {
    async fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        self.runtime.read_file(self.network, self.node, path).await
    }

    fn host_port(&self, container_port: u16) -> Result<u16> {
        self.ports.get(&container_port).copied().ok_or_else(|| {
            Error::node(self.node, format!("port {container_port} is not published"))
        })
    }

    async fn exec(&self, command: &[&str]) -> Result<String> {
        self.runtime.exec(self.network, self.node, command).await
    }
}

fn lightning_driver(spec: &NodeSpec) -> Result<&'static dyn Driver> {
    driver(spec.kind)
        .ok_or_else(|| Error::invalid(format!("`{}` is not a Lightning node", spec.name)))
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
    while Instant::now() < deadline {
        match check().await {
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

async fn is_synced(node: &dyn LightningNode, height: u32) -> Result<Option<()>> {
    let info = node.info().await?;
    Ok((info.synced && info.block_height >= height).then_some(()))
}

impl Engine {
    pub async fn new(home: &Path) -> Result<Self> {
        Ok(Self {
            runtime: Runtime::connect().await?,
            store: Store::open(home)?,
            settings: SettingsFile::new(home),
            events: broadcast::channel(256).0,
            connections: Mutex::default(),
            reachable: Mutex::default(),
            changing: Mutex::default(),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Waits for other changes to the network's containers to finish, so that adding several nodes
    /// in a row never creates the same container twice.
    async fn change(&self, network: &str) -> OwnedMutexGuard<()> {
        let lock = self
            .changing
            .lock()
            .await
            .entry(network.into())
            .or_default()
            .clone();
        lock.lock_owned().await
    }

    fn emit(&self, network: &str, node: &str, status: NodeStatus) {
        // Sending fails only when nobody listens, which is normal for the CLI.
        let _ = self.events.send(Event {
            network: network.into(),
            node: node.into(),
            status,
        });
    }

    pub fn create(&self, spec: &NetworkSpec) -> Result<()> {
        self.store.create(spec)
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
        let mut spec = self.store.load(network)?;
        spec.add(node)?;
        self.store.save(&spec)
    }

    /// Replaces a node's settings. They take effect the next time the network is brought up.
    pub fn configure_node(&self, network: &str, mut node: NodeSpec) -> Result<()> {
        let mut spec = self.store.load(network)?;
        let current = spec.node(&node.name)?;
        // Not a setting: pointing it elsewhere would lose the node's wallet.
        node.volume = current.volume.clone();
        if current.kind != node.kind {
            return Err(Error::invalid(format!(
                "`{}` cannot become another implementation, because its data would not fit",
                node.name
            )));
        }
        for existing in spec.nodes.iter_mut().filter(|n| n.name == node.name) {
            *existing = node.clone();
        }
        self.store.save(&spec)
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
        let mut spec = self.store.load(network)?;
        let target = spec.node(node)?;
        if !target.kind.is_lightning() {
            return Err(Error::invalid(format!(
                "the network cannot work without `{node}`"
            )));
        }
        self.runtime.remove_tunnel(network, node).await?;
        self.runtime
            .remove_node(network, node, target.volume())
            .await?;
        self.connections
            .lock()
            .await
            .remove(&(network.into(), node.into()));
        spec.nodes.retain(|n| n.name != node);
        self.store.save(&spec)?;
        self.emit(network, node, NodeStatus::Stopped);
        Ok(())
    }

    /// Stops a node and renames it. It keeps its wallet, channels and host ports.
    pub async fn rename_node(&self, network: &str, node: &str, name: &str) -> Result<()> {
        let _guard = self.change(network).await;
        let mut spec = self.store.load(network)?;
        spec.rename(node, name)?;
        if node == name {
            return Ok(());
        }
        self.connections
            .lock()
            .await
            .remove(&(network.into(), node.into()));
        // It leads to the old name.
        self.runtime.remove_tunnel(network, node).await?;
        self.runtime.rename_node(network, node, name).await?;
        self.store.save(&spec)?;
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
        self.runtime.pull(&image(&spec)).await
    }

    /// What a developer needs to use a node from their own code or shell.
    pub async fn credentials(&self, network: &str, node: &str) -> Result<Vec<Credential>> {
        let spec = self.store.load(network)?;
        let node = spec.node(node)?;
        let ports = self.ports(network, &node.name).await?;
        let access = Access {
            runtime: &self.runtime,
            network,
            node: &node.name,
            ports: &ports,
        };
        let mut credentials = match driver(node.kind) {
            Some(driver) => driver.credentials(&access).await?,
            None => Bitcoind::credentials(),
        };
        let (program, options) = cli(node.kind);
        let container = Runtime::container_name(network, &node.name);
        let command = format!("docker exec -it {container} {program} {options}");
        credentials.push(Credential::new("Shell command", command));
        Ok(credentials)
    }

    /// Opens a shell in a node's container where its command-line client just works.
    pub async fn terminal(&self, network: &str, node: &str) -> Result<Terminal> {
        let spec = self.store.load(network)?;
        let node = spec.node(node)?;
        let (program, options) = cli(node.kind);
        let setup = format!(
            "alias {program}='{program} {options}'\nPS1='{} $ '\n\
             printf '\\033[2m{program} is set up for this node. Try: {program} {}\\033[0m\\n'\n",
            node.name,
            match node.kind {
                NodeKind::Bitcoind => "getblockchaininfo",
                NodeKind::LdkServer => "get-node-info",
                NodeKind::Lnd | NodeKind::Cln => "getinfo",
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
            Ok(NetworkSummary {
                running: running.get(&name).map_or(0, Vec::len),
                nodes: self.store.load(&name)?.nodes.len(),
                name,
            })
        };
        self.store.list()?.into_iter().map(summarize).collect()
    }

    /// Starts every node and returns once all of them are usable.
    pub async fn up(&self, network: &str) -> Result<()> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        self.start(&spec, &spec.lightning_nodes().collect::<Vec<_>>())
            .await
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
        self.runtime.remove_tunnel(network, node).await?;
        self.halt(network, node).await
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
        self.start(&spec, &nodes).await
    }

    /// Starts bitcoind and the given Lightning nodes, and waits until they and their channels work.
    async fn start(&self, spec: &NetworkSpec, nodes: &[&NodeSpec]) -> Result<()> {
        let network = &spec.name;
        self.runtime.ensure_network(network).await?;

        let bitcoind = spec.bitcoind()?;
        self.emit(network, &bitcoind.name, NodeStatus::Starting);
        let container = Bitcoind::container(bitcoind);
        let kept = self
            .runtime
            .start_node(network, &bitcoind.name, bitcoind.volume(), &container)
            .await?;
        let chain = wait_for("bitcoind to start", START_TIMEOUT, || async {
            self.ensure_running(network, &bitcoind.name).await?;
            self.chain(spec).await.map(Some)
        })
        .await?;
        if !kept {
            // LND misses blocks after losing bitcoind and then never catches up by itself.
            try_join_all(nodes.iter().map(|n| self.halt(network, &n.name))).await?;
        }
        // LND reports itself unsynced while the tip is old, so always add a fresh block.
        let missing = MATURE_HEIGHT.saturating_sub(chain.height().await?);
        let height = chain.mine(missing.max(1)).await?;
        self.emit(network, &bitcoind.name, NodeStatus::Running);

        try_join_all(
            nodes
                .iter()
                .map(|n| self.start_lightning(network, n, &bitcoind.name, height)),
        )
        .await?;
        self.reconnect(network, nodes).await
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
            nodes.insert(pubkey, (&node.name, connection));
        }
        let nodes = &nodes;
        try_join_all(nodes.values().map(|(name, node)| async move {
            let what = format!("{name} to reconnect its channels");
            wait_for(&what, SETTLE_TIMEOUT, || async {
                let mut settled = true;
                for channel in node.channels().await? {
                    // Peers that are stopped or outside this network cannot be helped.
                    let Some((peer, _)) = nodes.get(&channel.peer_pubkey) else {
                        continue;
                    };
                    if channel.state != ChannelState::Inactive {
                        continue;
                    }
                    settled = false;
                    if channel.opened_by_us {
                        // The peer may be mid-handshake from its own attempt; the next round tells.
                        let address = format!("{peer}:{P2P_PORT}");
                        let _ = node.connect_peer(&channel.peer_pubkey, &address).await;
                    }
                }
                Ok(settled.then_some(()))
            })
            .await
        }))
        .await?;
        Ok(())
    }

    async fn start_lightning(
        &self,
        network: &str,
        node: &NodeSpec,
        bitcoind_host: &str,
        height: u32,
    ) -> Result<()> {
        self.emit(network, &node.name, NodeStatus::Starting);
        let context = NodeContext {
            spec: node,
            bitcoind_host,
        };
        let container = lightning_driver(node)?.container(&context);
        let kept = self
            .runtime
            .start_node(network, &node.name, node.volume(), &container)
            .await?;
        if !kept {
            // A connection made before says misleading things while the node is starting.
            self.connections
                .lock()
                .await
                .remove(&(network.into(), node.name.clone()));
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
        self.remove_tunnels(&spec).await?;
        // Lightning nodes go first, because some hang on shutdown without their chain source.
        try_join_all(spec.lightning_nodes().map(|n| self.halt(network, &n.name))).await?;
        self.halt(network, &spec.bitcoind()?.name).await
    }

    async fn remove_tunnels(&self, spec: &NetworkSpec) -> Result<()> {
        let nodes = spec.lightning_nodes();
        try_join_all(nodes.map(|n| self.runtime.remove_tunnel(&spec.name, &n.name))).await?;
        Ok(())
    }

    /// Gives a running node a public address. It lasts until the node or the network is stopped.
    pub async fn open_tunnel(&self, network: &str, node: &str) -> Result<Tunnel> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        let port = driver(spec.node(node)?.kind)
            .and_then(|d| d.capabilities().tunnel_port)
            .ok_or_else(|| Error::invalid(format!("`{node}` cannot be used through a tunnel")))?;
        self.ports(network, node).await?;
        if let Some(tunnel) = self.tunnel(network, node).await? {
            return Ok(tunnel);
        }
        let command = tunnel::command(node, port);
        self.runtime
            .start_tunnel(network, node, tunnel::IMAGE, command, tunnel::STATUS_PORT)
            .await?;
        let opened = wait_for("the tunnel to become reachable", TUNNEL_TIMEOUT, || async {
            if self.runtime.tunnel_port(network, node).await?.is_none() {
                let logs: Vec<_> = self.runtime.tunnel_logs(network, node, 5).collect().await;
                let logs: String = logs.into_iter().flatten().collect();
                return Err(Error::node("tunnel", logs.trim_end()));
            }
            self.tunnel(network, node).await
        })
        .await;
        if opened.is_err() {
            self.runtime.remove_tunnel(network, node).await?;
        }
        opened
    }

    pub async fn close_tunnel(&self, network: &str, node: &str) -> Result<()> {
        let _guard = self.change(network).await;
        self.store.load(network)?.node(node)?;
        self.runtime.remove_tunnel(network, node).await
    }

    /// A node's open tunnel, with what is needed to use it. `None` until its address works.
    pub async fn tunnel(&self, network: &str, node: &str) -> Result<Option<Tunnel>> {
        let spec = self.store.load(network)?;
        let node = spec.node(node)?;
        let Some(port) = self.runtime.tunnel_port(network, &node.name).await? else {
            return Ok(None);
        };
        let Some(host) = tunnel::host(port).await? else {
            return Ok(None);
        };
        if !self.reachable.lock().await.contains(&host) {
            if !tunnel::is_reachable(&host).await {
                return Ok(None);
            }
            self.reachable.lock().await.insert(host.clone());
        }
        let ports = self.ports(network, &node.name).await?;
        let access = Access {
            runtime: &self.runtime,
            network,
            node: &node.name,
            ports: &ports,
        };
        let (link, secret) = lightning_driver(node)?.wallet_link(&access, &host).await?;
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
        self.runtime.stop_node(network, node).await?;
        self.emit(network, node, NodeStatus::Stopped);
        Ok(())
    }

    /// Permanently deletes a network, its containers and all of their data.
    pub async fn remove(&self, network: &str) -> Result<()> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        self.remove_tunnels(&spec).await?;
        try_join_all(
            spec.nodes
                .iter()
                .map(|n| self.runtime.remove_node(network, &n.name, n.volume())),
        )
        .await?;
        self.runtime.remove_network(network).await?;
        self.connections
            .lock()
            .await
            .retain(|(n, _), _| n != network);
        self.store.delete(network)
    }

    async fn ports(&self, network: &str, node: &str) -> Result<Ports> {
        let ports = self.runtime.running_ports(network, node).await?;
        ports.ok_or_else(|| Error::invalid(format!("`{node}` is not running")))
    }

    async fn chain(&self, spec: &NetworkSpec) -> Result<Bitcoind> {
        let node = &spec.bitcoind()?.name;
        let ports = self.ports(&spec.name, node).await?;
        let access = Access {
            runtime: &self.runtime,
            network: &spec.name,
            node,
            ports: &ports,
        };
        Bitcoind::connect(node, &access).await
    }

    async fn connect(&self, network: &str, spec: &NodeSpec) -> Result<Arc<dyn LightningNode>> {
        let ports = self.ports(network, &spec.name).await?;
        let key = (network.to_owned(), spec.name.clone());
        if let Some((known, node)) = self.connections.lock().await.get(&key)
            && *known == ports
        {
            return Ok(node.clone());
        }
        // The lock is not held here, so one slow node never blocks calls to the others.
        let access = Access {
            runtime: &self.runtime,
            network,
            node: &spec.name,
            ports: &ports,
        };
        let node = lightning_driver(spec)?.connect(&spec.name, &access).await?;
        self.connections
            .lock()
            .await
            .insert(key, (ports, node.clone()));
        Ok(node)
    }

    async fn node(&self, spec: &NetworkSpec, name: &str) -> Result<Arc<dyn LightningNode>> {
        self.connect(&spec.name, spec.node(name)?).await
    }

    /// A live view of a network. A node that does not answer is reported, not treated as an error.
    pub async fn state(&self, network: &str) -> Result<NetworkState> {
        let spec = self.store.load(network)?;
        let (mut nodes, tunnels) = tokio::try_join!(
            try_join_all(spec.nodes.iter().map(|n| self.node_state(&spec, n))),
            self.runtime.tunnels(network),
        )?;
        for node in &mut nodes {
            node.tunnel = tunnels.contains(&node.name);
        }
        Ok(NetworkState {
            name: spec.name,
            nodes,
        })
    }

    async fn node_state(&self, spec: &NetworkSpec, node: &NodeSpec) -> Result<NodeState> {
        let mut state = NodeState::stopped(node, driver(node.kind).map(|d| d.capabilities()));
        let Some(ports) = self.runtime.running_ports(&spec.name, &node.name).await? else {
            return Ok(state);
        };
        state.ports = ports;
        state.status = NodeStatus::Running;
        let filled = match driver(node.kind) {
            None => self.fill_chain(spec, &mut state).await,
            Some(_) => self.fill_lightning(spec, node, &mut state).await,
        };
        if let Err(e) = filled {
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
        let (chain, target) = tokio::try_join!(self.chain(&spec), self.node(&spec, node))?;
        let before = target.balance().await?.onchain_sat;
        chain.send(&target.new_address().await?, amount_sat).await?;
        let height = chain.mine(CONFIRMATIONS).await?;
        wait_for(
            &format!("{node} to see its deposit"),
            SETTLE_TIMEOUT,
            || async {
                let (synced, balance) =
                    tokio::try_join!(is_synced(&*target, height), target.balance())?;
                Ok(synced.filter(|()| balance.onchain_sat >= before + amount_sat))
            },
        )
        .await
    }

    /// Opens a channel, confirms it, and waits until both ends can use it.
    pub async fn open_channel(
        &self,
        network: &str,
        from: &str,
        to: &str,
        capacity_sat: u64,
    ) -> Result<Channel> {
        if from == to {
            return Err(Error::invalid("a node cannot open a channel to itself"));
        }
        let spec = self.store.load(network)?;
        let (chain, source, target) = tokio::try_join!(
            self.chain(&spec),
            self.node(&spec, from),
            self.node(&spec, to)
        )?;
        let height = chain.height().await?;
        wait_for("both ends to sync", SETTLE_TIMEOUT, || async {
            let (ours, theirs) =
                tokio::try_join!(is_synced(&*source, height), is_synced(&*target, height))?;
            Ok(ours.and(theirs))
        })
        .await?;
        let pubkey = target.info().await?.pubkey;
        let known = source.channels().await?;
        source
            .open_channel(&pubkey, &format!("{to}:{P2P_PORT}"), capacity_sat)
            .await?;

        // Mining before the funding transaction is broadcast would confirm nothing.
        let outpoint = wait_for("the funding transaction", SETTLE_TIMEOUT, || async {
            let opened = source.channels().await?.into_iter().find(|c| {
                c.funding_outpoint.is_some()
                    && known
                        .iter()
                        .all(|k| k.funding_outpoint != c.funding_outpoint)
            });
            let Some(outpoint) = opened.and_then(|c| c.funding_outpoint) else {
                return Ok(None);
            };
            let txid = outpoint.split(':').next().unwrap_or_default();
            let broadcast = chain.mempool().await?.iter().any(|t| t == txid);
            Ok(broadcast.then_some(outpoint))
        })
        .await?;
        chain.mine(CONFIRMATIONS).await?;

        wait_for(
            "both ends to activate the channel",
            SETTLE_TIMEOUT,
            || async {
                let active = |channels: Vec<Channel>| {
                    channels.into_iter().find(|c| {
                        c.funding_outpoint.as_ref() == Some(&outpoint)
                            && c.state == ChannelState::Active
                    })
                };
                let (ours, theirs) = tokio::try_join!(source.channels(), target.channels())?;
                Ok(active(theirs).and(active(ours)))
            },
        )
        .await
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
        let before = chain.mempool().await?;
        node.close_channel(&channel, force).await?;
        wait_for("the closing transaction", SETTLE_TIMEOUT, || async {
            Ok(chain
                .mempool()
                .await?
                .iter()
                .any(|t| !before.contains(t))
                .then_some(()))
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
        self.node(&spec, node).await?.pay_invoice(bolt11).await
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

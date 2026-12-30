//! Runs networks on Docker.
//!
//! Docker is the only record of actual state. Ownership, the network and the node are stored as
//! labels, so there is no database that can disagree with what is really running.

mod ports;
mod volumes;

use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    io::{ErrorKind, Read},
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use bollard::{
    Docker,
    container::LogOutput,
    errors::Error as DockerError,
    exec::{StartExecOptions, StartExecResults},
    models::{
        ContainerCreateBody, ContainerInspectResponse, ContainerSummaryStateEnum, EndpointSettings,
        ExecConfig, HostConfig, Mount, MountType, NetworkCreateRequest, NetworkingConfig,
        PortBinding, VolumeCreateRequest,
    },
    query_parameters::{
        BuildImageOptionsBuilder, CreateContainerOptionsBuilder, CreateImageOptionsBuilder,
        DownloadFromContainerOptionsBuilder, InspectContainerOptions, InspectImageOptions,
        ListContainersOptionsBuilder, LogsOptionsBuilder, RemoveContainerOptionsBuilder,
        RenameContainerOptionsBuilder, ResizeExecOptionsBuilder, StartContainerOptions,
        StatsOptionsBuilder, StopContainerOptionsBuilder,
    },
};
use boltyard_core::{ContainerSpec, Error, Result};
use futures_util::{Stream, StreamExt, TryStreamExt, future::try_join_all, stream::BoxStream};
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    sync::Mutex,
    time::{Instant, sleep},
};

pub use ports::Ports;
use ports::{Claims, choose, is_free, mentioned};
pub use volumes::Data;

const LABEL_NETWORK: &str = "dev.boltyard.network";
const LABEL_NODE: &str = "dev.boltyard.node";
const LABEL_SPEC: &str = "dev.boltyard.spec";

/// Nodes flush their databases on SIGTERM. Killing one early can corrupt a channel.
const STOP_TIMEOUT_SECS: i32 = 60;

/// Credentials are tiny; anything bigger is a mistake worth stopping.
const MAX_FILE_BYTES: usize = 1024 * 1024;

/// How long a stopped container can take to let go of its ports.
const PORT_GRACE: Duration = Duration::from_secs(2);
/// How often to try other ports when Docker refuses some.
const PORT_ATTEMPTS: usize = 5;

#[derive(Clone)]
pub struct Runtime {
    docker: Docker,
    /// Held while ports are chosen, so that nodes starting together never get the same ones.
    claims: Arc<Mutex<Claims>>,
}

/// What a node's container uses. Processor time only means something compared to an earlier reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub memory_bytes: u64,
    cpu_ns: u64,
    /// Of all containers and cores together, and also while they were idle.
    system_ns: u64,
    cores: u32,
}

impl Usage {
    /// 100 is one core. `None` if there was no time in between, or if the container is a new one.
    pub fn cpu_percent_since(&self, earlier: &Self) -> Option<f64> {
        let used = self.cpu_ns.checked_sub(earlier.cpu_ns)?;
        let passed = self.system_ns.checked_sub(earlier.system_ns)?;
        #[allow(clippy::cast_precision_loss)]
        (passed > 0).then(|| used as f64 / passed as f64 * f64::from(self.cores) * 100.0)
    }
}

/// What happened when a node was started.
pub struct Started {
    /// It was running already and could be left alone.
    pub kept: bool,
    /// Its earlier host ports that something else uses now, with their replacements.
    pub moved: Vec<MovedPort>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovedPort {
    pub container: u16,
    pub from: u16,
    pub to: u16,
}

fn docker_err(e: DockerError) -> Error {
    Error::Runtime(e.to_string())
}

/// Explains why Docker does not answer at all.
fn unreachable(e: DockerError) -> Error {
    let mut cause: Option<&dyn std::error::Error> = Some(&e);
    while let Some(current) = cause {
        let io = current.downcast_ref::<std::io::Error>();
        if io.is_some_and(|io| io.kind() == ErrorKind::PermissionDenied) {
            // Usual on Linux, where only root and one group may use Docker at first.
            return Error::Runtime(
                "your user is not allowed to use Docker. On Linux, run `sudo usermod -aG docker \
                 $USER`, then log out and in again. Members of that group can do everything that \
                 root can"
                    .into(),
            );
        }
        cause = current.source();
    }
    Error::Runtime(format!("cannot reach Docker, is it running? ({e})"))
}

fn has_status(e: &DockerError, status: u16) -> bool {
    matches!(e, DockerError::DockerResponseServerError { status_code, .. } if *status_code == status)
}

/// Treats a missing object as `None` instead of an error.
fn optional<T>(result: Result<T, DockerError>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if has_status(&e, 404) => Ok(None),
        Err(e) => Err(docker_err(e)),
    }
}

fn network_name(network: &str) -> String {
    format!("boltyard-{network}")
}

/// Names never contain `--`, so `a` + `b-c` never collides with `a-b` + `c`.
fn object_name(network: &str, node: &str) -> String {
    format!("boltyard-{network}--{node}")
}

/// A container that belongs to a node and gives it something extra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Helper {
    /// A public address through Cloudflare.
    Tunnel,
    Tor,
    /// Lightning Terminal, for Lightning Node Connect.
    Lnc,
    /// A Cashu mint.
    Mint,
    /// A public address for the mint alone.
    MintTunnel,
    /// Accounts on top of a node, for wallets that use the LNDhub API.
    LndHub,
    /// A public address for the LNDhub alone.
    LndHubTunnel,
}

impl Helper {
    fn role(self) -> &'static str {
        match self {
            Self::Tunnel => "tunnel",
            Self::Tor => "tor",
            Self::Lnc => "lnc",
            Self::Mint => "mint",
            Self::MintTunnel => "mint-tunnel",
            Self::LndHub => "lndhub",
            Self::LndHubTunnel => "lndhub-tunnel",
        }
    }

    /// Set instead of [`LABEL_NODE`], because a helper is not a node.
    fn label(self) -> String {
        format!("dev.boltyard.{}", self.role())
    }

    /// Its host name inside the network. Never a node's, because those do not contain `--`.
    pub fn host(self, node: &str) -> String {
        format!("{node}--{}", self.role())
    }

    fn container(self, network: &str, node: &str) -> String {
        object_name(network, &self.host(node))
    }
}

/// What a helper runs.
pub struct HelperSpec<'a> {
    pub image: &'a str,
    /// Runs instead of the image's own entry point.
    pub entrypoint: Option<Vec<String>>,
    pub cmd: Vec<String>,
    pub env: Vec<String>,
    /// Container port to publish on the host's loopback interface, if any.
    pub port: Option<u16>,
    /// The node's volume and where to mount it, for helpers that keep something.
    pub volume: Option<(&'a str, &'a str)>,
}

/// Published on loopback only: these nodes use well-known credentials and must not be reachable
/// from the local network.
fn port_bindings(ports: &Ports) -> HashMap<String, Option<Vec<PortBinding>>> {
    ports
        .iter()
        .map(|(container, host)| {
            let binding = PortBinding {
                host_ip: Some("127.0.0.1".into()),
                host_port: Some(host.to_string()),
            };
            (format!("{container}/tcp"), Some(vec![binding]))
        })
        .collect()
}

/// Attaches a container to its network under a name that the others can use.
fn endpoint(network: &str, alias: String) -> NetworkingConfig {
    let settings = EndpointSettings {
        aliases: Some(vec![alias]),
        ..Default::default()
    };
    NetworkingConfig {
        endpoints_config: Some(HashMap::from([(network_name(network), settings)])),
    }
}

fn spec_hash(spec: &ContainerSpec) -> String {
    let mut hasher = DefaultHasher::new();
    spec.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Everything about a node's container except its host ports.
fn node_body(
    network: &str,
    node: &str,
    volume: &str,
    spec: &ContainerSpec,
    hash: String,
) -> ContainerCreateBody {
    let mut labels = labels(network);
    labels.insert(LABEL_NODE.into(), node.into());
    labels.insert(LABEL_SPEC.into(), hash);
    ContainerCreateBody {
        image: Some(spec.image.clone()),
        hostname: Some(node.into()),
        entrypoint: spec.entrypoint.clone(),
        cmd: Some(spec.cmd.clone()),
        env: Some(spec.env.iter().map(|(k, v)| format!("{k}={v}")).collect()),
        labels: Some(labels),
        host_config: Some(HostConfig {
            mounts: Some(vec![Mount {
                typ: Some(MountType::VOLUME),
                source: Some(volume.into()),
                target: Some(spec.data_dir.clone()),
                ..Default::default()
            }]),
            ..Default::default()
        }),
        networking_config: Some(endpoint(network, node.into())),
        ..Default::default()
    }
}

fn labels(network: &str) -> HashMap<String, String> {
    HashMap::from([(LABEL_NETWORK.into(), network.into())])
}

/// A node's container. A node that was recreated has another one, even with the same ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub container: String,
    pub ports: Ports,
}

/// Docker downloads every tag of an image without one, but looks for `latest` when it runs it.
fn with_tag(image: &str) -> Cow<'_, str> {
    // A port of the registry comes before the last slash.
    let name = image.rsplit('/').next().unwrap_or(image);
    match name.contains([':', '@']) {
        true => image.into(),
        false => format!("{image}:latest").into(),
    }
}

fn is_running(info: &ContainerInspectResponse) -> bool {
    info.state.as_ref().and_then(|s| s.running).unwrap_or(false)
}

fn published_ports(info: &ContainerInspectResponse) -> Ports {
    let bindings = info
        .host_config
        .as_ref()
        .and_then(|h| h.port_bindings.as_ref());
    bindings
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let container = key.split('/').next()?.parse().ok()?;
            let host = value.as_ref()?.first()?.host_port.as_ref()?.parse().ok()?;
            Some((container, host))
        })
        .collect()
}

struct Attached {
    id: String,
    output: Pin<Box<dyn Stream<Item = Result<LogOutput, DockerError>> + Send>>,
    input: Pin<Box<dyn AsyncWrite + Send>>,
}

/// An interactive shell inside a container.
pub struct Terminal {
    pub output: BoxStream<'static, Result<Vec<u8>>>,
    pub input: TerminalInput,
}

pub struct TerminalInput {
    docker: Docker,
    exec: String,
    stdin: Pin<Box<dyn AsyncWrite + Send>>,
}

impl TerminalInput {
    pub async fn write(&mut self, data: &[u8]) -> Result<()> {
        let io = |source| Error::Io {
            context: "writing to the terminal".into(),
            source,
        };
        self.stdin.write_all(data).await.map_err(io)?;
        self.stdin.flush().await.map_err(io)
    }

    pub async fn resize(&mut self, columns: u16, rows: u16) -> Result<()> {
        let options = ResizeExecOptionsBuilder::new()
            .w(columns.into())
            .h(rows.into())
            .build();
        self.docker
            .resize_exec(&self.exec, options)
            .await
            .map_err(docker_err)
    }

    /// Ends the shell. Docker leaves it running when the connection merely drops.
    pub async fn close(mut self) {
        // Interrupt whatever is running, then send end-of-input.
        let _ = self.write(b"\x03").await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = self.write(b"\x04").await;
    }
}

impl Runtime {
    pub async fn connect() -> Result<Self> {
        let docker = Docker::connect_with_defaults().map_err(unreachable)?;
        docker.ping().await.map_err(unreachable)?;
        Ok(Self {
            docker,
            claims: Arc::default(),
        })
    }

    /// The name of a node's container, for use with the `docker` command.
    pub fn container_name(network: &str, node: &str) -> String {
        object_name(network, node)
    }

    /// Creates the network if needed, then creates and starts the node's container.
    ///
    /// An existing container is kept unless its spec changed. Recreating one keeps its volume and
    /// its host ports, so a user's saved connection details stay valid. Only a port that something
    /// else uses by now is replaced.
    pub async fn start_node(
        &self,
        network: &str,
        node: &str,
        volume: &str,
        spec: &ContainerSpec,
    ) -> Result<Started> {
        let name = object_name(network, node);
        let volume = object_name(network, volume);
        let hash = spec_hash(spec);
        let mut before = Ports::new();
        let mut reuse = false;

        let image = self.ensure_image(&spec.image).await?;
        if let Some(info) = self.inspect(&name).await? {
            before = published_ports(&info);
            let labels = info.config.as_ref().and_then(|c| c.labels.as_ref());
            let label = |key| labels.and_then(|l| l.get(key)).map(String::as_str);
            // After a rename, the container still has its old hostname.
            let same_node = label(LABEL_NODE) == Some(node);
            let same_data = info
                .mounts
                .iter()
                .flatten()
                .any(|m| m.name.as_ref() == Some(&volume));
            let same_spec = label(LABEL_SPEC) == Some(&hash) && info.image == image;
            // The image is compared by content too, because a tag like `latest` can move.
            reuse = same_spec && same_node && same_data;
            if reuse && is_running(&info) {
                return Ok(Started {
                    kept: true,
                    moved: Vec::new(),
                });
            }
            // A mint loses its connection to the node, and does not make a new one. An LNDhub reads
            // the certificate of the node only when it starts.
            for helper in [Helper::Mint, Helper::LndHub] {
                self.stop_helper(network, node, helper).await?;
            }
            if !reuse {
                self.stop_container(&name).await?;
            }
        }

        self.ensure_volume(network, &volume).await?;
        let body = node_body(network, node, &volume, spec, hash);
        let ports = self
            .launch(&name, body, &spec.ports, &before, reuse)
            .await?;
        let moved = before.iter().filter_map(|(container, from)| {
            let to = *ports.get(container)?;
            (to != *from).then_some(MovedPort {
                container: *container,
                from: *from,
                to,
            })
        });
        Ok(Started {
            kept: false,
            moved: moved.collect(),
        })
    }

    /// Starts a stopped container, on other host ports if it has to. Returns the ones it got.
    ///
    /// Unless `reuse` is set, a container that exists is replaced.
    async fn launch(
        &self,
        name: &str,
        mut body: ContainerCreateBody,
        container_ports: &[u16],
        before: &Ports,
        mut reuse: bool,
    ) -> Result<Ports> {
        let mut refused = HashSet::new();
        loop {
            let ports = self.claim(name, container_ports, before, &refused).await?;
            if !reuse || ports != *before {
                self.remove_container(name).await?;
                self.create_container(name, &mut body, &ports).await?;
            }
            let Err(error) = self.start(name).await else {
                return Ok(ports);
            };
            // Another program can be quicker, and some systems reserve ports without using them.
            let busy = mentioned(&error.to_string(), &ports);
            if busy.is_empty() || refused.len() >= PORT_ATTEMPTS {
                return Err(error);
            }
            refused.extend(busy);
            reuse = false;
        }
    }

    async fn create_container(
        &self,
        name: &str,
        body: &mut ContainerCreateBody,
        ports: &Ports,
    ) -> Result<()> {
        let bindings = port_bindings(ports);
        body.exposed_ports = Some(bindings.keys().cloned().collect());
        body.host_config.get_or_insert_default().port_bindings = Some(bindings);
        let options = CreateContainerOptionsBuilder::new().name(name).build();
        self.docker
            .create_container(Some(options), body.clone())
            .await
            .map_err(docker_err)?;
        Ok(())
    }

    /// Gives a stopped node other data, without starting it. It keeps its host ports.
    pub async fn replace_data(
        &self,
        network: &str,
        node: &str,
        volume: &str,
        spec: &ContainerSpec,
    ) -> Result<()> {
        let name = object_name(network, node);
        let Some(info) = self.inspect(&name).await? else {
            return Ok(());
        };
        let ports = published_ports(&info);
        // Without the image there is nothing to create, and only the host ports can change.
        let image = self.ensure_image(&spec.image).await;
        self.remove_container(&name).await?;
        if image.is_ok() && ports.keys().eq(spec.ports.iter().collect::<BTreeSet<_>>()) {
            let volume = object_name(network, volume);
            let mut body = node_body(network, node, &volume, spec, spec_hash(spec));
            self.create_container(&name, &mut body, &ports).await?;
        }
        Ok(())
    }

    /// Chooses host ports for nodes that have none yet, in this order.
    ///
    /// Not needed before starting nodes, but when several start together, it gives the first ones
    /// the most familiar ports.
    pub async fn claim_ports(&self, network: &str, nodes: &[(&str, Vec<u16>)]) -> Result<()> {
        for (node, container_ports) in nodes {
            let name = object_name(network, node);
            if self.inspect(&name).await?.is_none() {
                self.claim(&name, container_ports, &Ports::new(), &HashSet::new())
                    .await?;
            }
        }
        Ok(())
    }

    async fn claim(
        &self,
        name: &str,
        container_ports: &[u16],
        before: &Ports,
        refused: &HashSet<u16>,
    ) -> Result<Ports> {
        // The container may have stopped just now.
        let deadline = Instant::now() + PORT_GRACE;
        for port in before.values().filter(|p| !refused.contains(p)) {
            while !is_free(*port) && Instant::now() < deadline {
                sleep(Duration::from_millis(50)).await;
            }
        }
        let mut claims = self.claims.lock().await;
        let mut taken = self.assigned_ports(name).await?;
        let others = claims.iter().filter(|(other, _)| *other != name);
        taken.extend(others.flat_map(|(_, ports)| ports.values()));
        let current = match before.is_empty() {
            true => claims.get(name).cloned().unwrap_or_default(),
            false => before.clone(),
        };
        let is_usable = |port| !refused.contains(&port) && is_free(port);
        let ports = choose(container_ports, &current, &taken, is_usable)
            .ok_or_else(|| Error::Runtime("no free port is left on this computer".into()))?;
        claims.insert(name.into(), ports.clone());
        Ok(ports)
    }

    /// Host ports of every other container of Boltyard, including those that are stopped.
    async fn assigned_ports(&self, except: &str) -> Result<HashSet<u16>> {
        let filters = HashMap::from([("label", vec![LABEL_NETWORK])]);
        let options = ListContainersOptionsBuilder::new()
            .all(true)
            .filters(&filters)
            .build();
        let containers = self
            .docker
            .list_containers(Some(options))
            .await
            .map_err(docker_err)?;
        let names = containers.into_iter().filter_map(|c| c.names?.pop());
        let names: Vec<_> = names
            .map(|n| n.trim_start_matches('/').to_owned())
            .filter(|n| n != except)
            .collect();
        // The list leaves out the ports of stopped containers.
        let found = try_join_all(names.iter().map(|n| self.inspect(n))).await?;
        let ports = found.iter().flatten().flat_map(published_ports);
        Ok(ports.map(|(_, host)| host).collect())
    }

    async fn ensure_volume(&self, network: &str, volume: &str) -> Result<()> {
        let request = VolumeCreateRequest {
            name: Some(volume.into()),
            labels: Some(labels(network)),
            ..Default::default()
        };
        self.docker
            .create_volume(request)
            .await
            .map_err(docker_err)?;
        Ok(())
    }

    pub async fn ensure_network(&self, network: &str) -> Result<()> {
        let request = NetworkCreateRequest {
            name: network_name(network),
            labels: Some(labels(network)),
            ..Default::default()
        };
        match self.docker.create_network(request).await {
            Ok(_) => Ok(()),
            Err(e) if has_status(&e, 409) => Ok(()),
            Err(e) => Err(docker_err(e)),
        }
    }

    /// Makes sure an image is available locally and returns its id.
    pub async fn ensure_image(&self, image: &str) -> Result<Option<String>> {
        if let Some(id) = self.image_id(image).await? {
            return Ok(Some(id));
        }
        self.pull(image).await?;
        self.image_id(image).await
    }

    async fn image_id(&self, image: &str) -> Result<Option<String>> {
        let found = self
            .docker
            .inspect_image(image, None::<InspectImageOptions>)
            .await;
        Ok(optional(found)?.and_then(|i| i.id))
    }

    /// Downloads an image, or the newest build of it when it is already here.
    pub async fn pull(&self, image: &str) -> Result<()> {
        tracing::info!(image, "pulling image");
        let options = CreateImageOptionsBuilder::new()
            .from_image(&with_tag(image))
            .build();
        let pull = self.docker.create_image(Some(options), None, None);
        pull.try_for_each(|_| async { Ok(()) })
            .await
            .map_err(|e| Error::Runtime(format!("cannot get image `{image}`: {e}")))
    }

    /// Builds an image that needs nothing but a Dockerfile, unless it is already here.
    pub async fn ensure_built(&self, image: &str, dockerfile: &str) -> Result<()> {
        if self.image_id(image).await?.is_some() {
            return Ok(());
        }
        tracing::info!(image, "building image");
        let archive = || -> std::io::Result<Vec<u8>> {
            let mut header = tar::Header::new_gnu();
            header.set_size(dockerfile.len() as u64);
            header.set_mode(0o644);
            let mut archive = tar::Builder::new(Vec::new());
            archive.append_data(&mut header, "Dockerfile", dockerfile.as_bytes())?;
            archive.into_inner()
        };
        let archive = archive().map_err(|source| Error::Io {
            context: format!("preparing {image}"),
            source,
        })?;
        let options = BuildImageOptionsBuilder::new().t(image).rm(true).build();
        self.docker
            .build_image(options, None, Some(bollard::body_full(archive.into())))
            .try_for_each(|_| async { Ok(()) })
            .await
            .map_err(|e| Error::Runtime(format!("cannot build image `{image}`: {e}")))
    }

    async fn create_exec(&self, name: &str, config: ExecConfig) -> Result<Attached> {
        let id = self
            .docker
            .create_exec(name, config)
            .await
            .map_err(docker_err)?
            .id;
        let options = StartExecOptions {
            detach: false,
            tty: true,
            output_capacity: None,
        };
        match self
            .docker
            .start_exec(&id, Some(options))
            .await
            .map_err(docker_err)?
        {
            StartExecResults::Attached { output, input } => Ok(Attached { id, output, input }),
            StartExecResults::Detached => Err(Error::Runtime("exec did not attach".into())),
        }
    }

    /// Runs a command in a node's container and returns its output, or fails if the command does.
    pub async fn exec(&self, network: &str, node: &str, command: &[&str]) -> Result<String> {
        let config = ExecConfig {
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            cmd: Some(command.iter().map(|s| s.to_string()).collect()),
            ..Default::default()
        };
        let name = object_name(network, node);
        let id = self
            .docker
            .create_exec(&name, config)
            .await
            .map_err(docker_err)?
            .id;
        let started = self
            .docker
            .start_exec(&id, None)
            .await
            .map_err(docker_err)?;
        let mut output = String::new();
        if let StartExecResults::Attached {
            output: mut chunks, ..
        } = started
        {
            while let Some(chunk) = chunks.next().await {
                output.push_str(&chunk.map_err(docker_err)?.to_string());
            }
        }
        match self
            .docker
            .inspect_exec(&id)
            .await
            .map_err(docker_err)?
            .exit_code
        {
            Some(0) => Ok(output),
            _ => Err(Error::node(node, output.trim())),
        }
    }

    /// Opens an interactive shell in a node's container.
    ///
    /// `setup` is shell code that runs first, for defining aliases and printing a greeting.
    pub async fn terminal(&self, network: &str, node: &str, setup: &str) -> Result<Terminal> {
        // Images differ in which shell they carry. Both of these read a file on startup.
        const LAUNCH: &str = r#"
            rc=$(mktemp) && printf '%s' "$BOLTYARD_SETUP" > "$rc" && unset BOLTYARD_SETUP
            if command -v bash > /dev/null; then exec bash --rcfile "$rc" -i; fi
            ENV=$rc exec sh -i
        "#;
        let config = ExecConfig {
            attach_stdin: Some(true),
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            tty: Some(true),
            env: Some(vec![
                "TERM=xterm-256color".into(),
                format!("BOLTYARD_SETUP={setup}"),
            ]),
            cmd: Some(["sh", "-c", LAUNCH].map(String::from).into()),
            ..Default::default()
        };
        let Attached { id, output, input } = self
            .create_exec(&object_name(network, node), config)
            .await?;
        let output = output
            .map(|chunk| chunk.map(|c| c.into_bytes().to_vec()).map_err(docker_err))
            .boxed();
        let input = TerminalInput {
            docker: self.docker.clone(),
            exec: id,
            stdin: input,
        };
        Ok(Terminal { output, input })
    }

    async fn inspect(&self, name: &str) -> Result<Option<ContainerInspectResponse>> {
        optional(
            self.docker
                .inspect_container(name, None::<InspectContainerOptions>)
                .await,
        )
    }

    async fn start(&self, name: &str) -> Result<()> {
        self.docker
            .start_container(name, None::<StartContainerOptions>)
            .await
            .map_err(docker_err)?;
        Ok(())
    }

    async fn stop_container(&self, name: &str) -> Result<()> {
        let options = StopContainerOptionsBuilder::new()
            .t(STOP_TIMEOUT_SECS)
            .build();
        optional(self.docker.stop_container(name, Some(options)).await)?;
        // Docker answers just before it updates its list of containers, which can take a while on
        // a slow disk. Inspecting waits for that, so that `running` never shows a stopped node.
        self.inspect(name).await?;
        Ok(())
    }

    async fn remove_container(&self, name: &str) -> Result<()> {
        let options = RemoveContainerOptionsBuilder::new().force(true).build();
        optional(self.docker.remove_container(name, Some(options)).await)?;
        Ok(())
    }

    /// Lets others use the ports that were chosen for a container.
    async fn release_ports(&self, name: &str) {
        self.claims.lock().await.remove(name);
    }

    /// Stops a node, letting it shut down cleanly. A missing container is not an error.
    pub async fn stop_node(&self, network: &str, node: &str) -> Result<()> {
        self.stop_container(&object_name(network, node)).await
    }

    /// Stops a node and gives its container a new name, which keeps its host ports.
    ///
    /// The next [`Runtime::start_node`] recreates it under that name on the inside too.
    pub async fn rename_node(&self, network: &str, from: &str, to: &str) -> Result<()> {
        let (from, to) = (object_name(network, from), object_name(network, to));
        self.stop_container(&from).await?;
        // No node has this name, so a container that does is left over from an interrupted rename.
        self.remove_container(&to).await?;
        let options = RenameContainerOptionsBuilder::new().name(&to).build();
        optional(self.docker.rename_container(&from, options).await)?;
        self.release_ports(&from).await;
        Ok(())
    }

    /// The container of a running node, or `None` if it is not running.
    pub async fn running_node(&self, network: &str, node: &str) -> Result<Option<Running>> {
        let info = self.inspect(&object_name(network, node)).await?;
        Ok(info.filter(is_running).map(|info| Running {
            ports: published_ports(&info),
            container: info.id.unwrap_or_default(),
        }))
    }

    /// Published ports of a running node, or `None` if it is not running.
    pub async fn running_ports(&self, network: &str, node: &str) -> Result<Option<Ports>> {
        let running = self.running_node(network, node).await?;
        Ok(running.map(|r| r.ports))
    }

    /// What a node uses right now, or `None` if it is not running.
    pub async fn usage(&self, network: &str, node: &str) -> Result<Option<Usage>> {
        let options = StatsOptionsBuilder::new()
            .stream(false)
            .one_shot(true)
            .build();
        let name = object_name(network, node);
        let stats = self.docker.stats(&name, Some(options)).next().await;
        let Some(stats) = optional(stats.transpose())?.flatten() else {
            return Ok(None);
        };
        Ok((|| {
            let (cpu, memory) = (stats.cpu_stats?, stats.memory_stats?);
            // Files that are only cached do not count, just as in `docker stats`.
            let cached = memory.stats.as_ref().and_then(|s| {
                let v1 = s.get("total_inactive_file");
                v1.or_else(|| s.get("inactive_file")).copied()
            });
            Some(Usage {
                memory_bytes: memory.usage?.saturating_sub(cached.unwrap_or_default()),
                cpu_ns: cpu.cpu_usage?.total_usage?,
                system_ns: cpu.system_cpu_usage?,
                cores: cpu.online_cpus.unwrap_or(1),
            })
        })())
    }

    /// Names of the running nodes of every network, keyed by network.
    pub async fn running(&self) -> Result<HashMap<String, Vec<String>>> {
        let filters = HashMap::from([("label", vec![LABEL_NODE])]);
        let options = ListContainersOptionsBuilder::new()
            .filters(&filters)
            .build();
        let containers = self
            .docker
            .list_containers(Some(options))
            .await
            .map_err(docker_err)?;
        let mut running: HashMap<String, Vec<String>> = HashMap::new();
        for container in containers {
            if container.state != Some(ContainerSummaryStateEnum::RUNNING) {
                continue;
            }
            let labels = container.labels.unwrap_or_default();
            if let (Some(network), Some(node)) = (labels.get(LABEL_NETWORK), labels.get(LABEL_NODE))
            {
                running
                    .entry(network.clone())
                    .or_default()
                    .push(node.clone());
            }
        }
        Ok(running)
    }

    /// Permanently deletes a node's container and all of its data.
    pub async fn remove_node(&self, network: &str, node: &str, volume: &str) -> Result<()> {
        let name = object_name(network, node);
        self.remove_container(&name).await?;
        self.release_ports(&name).await;
        self.remove_volume(network, volume).await
    }

    /// Starts a node's helper, unless it is running already. Restarting one keeps its host port.
    ///
    /// Returns whether it was already running.
    pub async fn start_helper(
        &self,
        network: &str,
        node: &str,
        helper: Helper,
        spec: HelperSpec<'_>,
    ) -> Result<bool> {
        let name = helper.container(network, node);
        let mut before = Ports::new();
        if let Some(info) = self.inspect(&name).await? {
            if is_running(&info) {
                return Ok(true);
            }
            before = published_ports(&info);
        }
        self.ensure_image(spec.image).await?;
        let port = spec.port;
        let body = self.helper_body(network, node, helper, spec).await?;
        self.launch(&name, body, port.as_slice(), &before, false)
            .await?;
        Ok(false)
    }

    async fn helper_body(
        &self,
        network: &str,
        node: &str,
        helper: Helper,
        spec: HelperSpec<'_>,
    ) -> Result<ContainerCreateBody> {
        let mut labels = labels(network);
        labels.insert(helper.label(), node.into());
        let mut mounts = Vec::new();
        if let Some((volume, target)) = spec.volume {
            // The helper may start before the node ever did.
            let volume = object_name(network, volume);
            self.ensure_volume(network, &volume).await?;
            mounts.push(Mount {
                typ: Some(MountType::VOLUME),
                source: Some(volume),
                target: Some(target.into()),
                ..Default::default()
            });
        }
        Ok(ContainerCreateBody {
            // CDK handles Ctrl-C for a graceful shutdown. SIGTERM otherwise
            // leaves Docker waiting for the full stop timeout on each snapshot.
            stop_signal: (helper == Helper::Mint).then(|| "SIGINT".into()),
            image: Some(spec.image.into()),
            entrypoint: spec.entrypoint,
            cmd: Some(spec.cmd),
            env: Some(spec.env),
            labels: Some(labels),
            host_config: Some(HostConfig {
                mounts: Some(mounts),
                ..Default::default()
            }),
            networking_config: Some(endpoint(network, helper.host(node))),
            ..Default::default()
        })
    }

    /// Gives a stopped helper other data, without starting it. It keeps its host port.
    pub async fn replace_helper_data(
        &self,
        network: &str,
        node: &str,
        helper: Helper,
        spec: HelperSpec<'_>,
    ) -> Result<()> {
        let name = helper.container(network, node);
        let Some(info) = self.inspect(&name).await? else {
            return Ok(());
        };
        let ports = published_ports(&info);
        // Without the image there is nothing to create, and only the host port can change.
        let image = self.ensure_image(spec.image).await;
        self.remove_container(&name).await?;
        if image.is_ok() {
            let mut body = self.helper_body(network, node, helper, spec).await?;
            self.create_container(&name, &mut body, &ports).await?;
        }
        Ok(())
    }

    /// Stops a helper and gives it to the node's new name, which keeps its host port. The next
    /// [`Runtime::start_helper`] recreates it under that name on the inside too.
    pub async fn rename_helper(
        &self,
        network: &str,
        from: &str,
        to: &str,
        helper: Helper,
    ) -> Result<()> {
        self.rename_node(network, &helper.host(from), &helper.host(to))
            .await
    }

    /// The host port of a node's helper, or `None` if it is not running.
    pub async fn helper_port(
        &self,
        network: &str,
        node: &str,
        helper: Helper,
    ) -> Result<Option<u16>> {
        let info = self.inspect(&helper.container(network, node)).await?;
        let port = |i| published_ports(&i).into_values().next();
        Ok(info.filter(is_running).and_then(port))
    }

    pub async fn is_helper_running(
        &self,
        network: &str,
        node: &str,
        helper: Helper,
    ) -> Result<bool> {
        let info = self.inspect(&helper.container(network, node)).await?;
        Ok(info.as_ref().is_some_and(is_running))
    }

    pub async fn stop_helper(&self, network: &str, node: &str, helper: Helper) -> Result<()> {
        self.stop_container(&helper.container(network, node)).await
    }

    pub async fn remove_helper(&self, network: &str, node: &str, helper: Helper) -> Result<()> {
        let name = helper.container(network, node);
        self.release_ports(&name).await;
        self.remove_container(&name).await
    }

    pub async fn helper_exec(
        &self,
        network: &str,
        node: &str,
        helper: Helper,
        command: &[&str],
    ) -> Result<String> {
        self.exec(network, &helper.host(node), command).await
    }

    pub fn helper_logs(
        &self,
        network: &str,
        node: &str,
        helper: Helper,
        tail: u32,
    ) -> impl Stream<Item = Result<String>> + Send + 'static {
        self.container_logs(helper.container(network, node), tail, false)
    }

    /// Names of a network's nodes for which this helper is running.
    pub async fn helped(&self, network: &str, helper: Helper) -> Result<Vec<String>> {
        let label = helper.label();
        let filter = format!("{LABEL_NETWORK}={network}");
        let filters = HashMap::from([("label", vec![label.as_str(), &filter])]);
        let options = ListContainersOptionsBuilder::new()
            .filters(&filters)
            .build();
        let containers = self
            .docker
            .list_containers(Some(options))
            .await
            .map_err(docker_err)?;
        Ok(containers
            .into_iter()
            .filter_map(|c| c.labels?.remove(&label))
            .collect())
    }

    /// A running node's address inside its network, or `None` if it is not running.
    pub async fn ip(&self, network: &str, node: &str) -> Result<Option<String>> {
        let info = self.inspect(&object_name(network, node)).await?;
        let ip = |i: ContainerInspectResponse| {
            let endpoint = i
                .network_settings?
                .networks?
                .remove(&network_name(network))?;
            endpoint.ip_address.map(|ip| ip.to_string())
        };
        Ok(info.and_then(ip).filter(|ip| !ip.is_empty()))
    }

    pub async fn remove_network(&self, network: &str) -> Result<()> {
        optional(self.docker.remove_network(&network_name(network)).await)?;
        Ok(())
    }

    pub async fn read_file(&self, network: &str, node: &str, path: &str) -> Result<Vec<u8>> {
        let options = DownloadFromContainerOptionsBuilder::new()
            .path(path)
            .build();
        let mut stream = self
            .docker
            .download_from_container(&object_name(network, node), Some(options))
            .boxed();
        let mut archive = Vec::new();
        while let Some(chunk) = stream.next().await {
            archive.extend_from_slice(&chunk.map_err(docker_err)?);
            if archive.len() > MAX_FILE_BYTES {
                return Err(Error::Runtime(format!("{path} is unexpectedly large")));
            }
        }
        let read = || -> std::io::Result<Vec<u8>> {
            let mut archive = tar::Archive::new(archive.as_slice());
            let mut entry = archive
                .entries()?
                .next()
                .ok_or(std::io::ErrorKind::NotFound)??;
            let mut contents = Vec::new();
            entry.read_to_end(&mut contents)?;
            Ok(contents)
        };
        read().map_err(|source| Error::Io {
            context: format!("reading {path}"),
            source,
        })
    }

    /// Streams a node's log lines, starting with the last `tail` of them.
    pub fn logs(
        &self,
        network: &str,
        node: &str,
        tail: u32,
        follow: bool,
    ) -> impl Stream<Item = Result<String>> + Send + 'static {
        self.container_logs(object_name(network, node), tail, follow)
    }

    fn container_logs(
        &self,
        name: String,
        tail: u32,
        follow: bool,
    ) -> impl Stream<Item = Result<String>> + Send + 'static {
        let options = LogsOptionsBuilder::new()
            .stdout(true)
            .stderr(true)
            .follow(follow)
            .tail(&tail.to_string())
            .build();
        let docker = self.docker.clone();
        docker
            .logs(&name, Some(options))
            .map(|line| line.map(|l| l.to_string()).map_err(docker_err))
            .boxed()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn an_image_without_a_tag_means_the_latest() {
        for (image, whole) in [
            ("lnd", "lnd:latest"),
            ("localhost:5000/lnd", "localhost:5000/lnd:latest"),
            ("localhost:5000/lnd:v1", "localhost:5000/lnd:v1"),
            ("me/lnd:v1", "me/lnd:v1"),
            ("me/lnd@sha256:12", "me/lnd@sha256:12"),
        ] {
            assert_eq!(with_tag(image), whole);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_user_without_access_to_docker_is_told_what_to_do() {
        use std::{fs, os::unix};

        let path = std::env::temp_dir().join(format!("boltyard-{}.sock", std::process::id()));
        let socket = unix::net::UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        let ping = async || {
            let address = path.to_str().unwrap();
            let docker = Docker::connect_with_unix(address, 5, bollard::API_DEFAULT_VERSION);
            unreachable(docker.unwrap().ping().await.unwrap_err()).to_string()
        };
        let refused = ping().await;
        assert!(refused.contains("usermod -aG docker"), "{refused}");

        fs::set_permissions(&path, unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        drop(socket);
        let stopped = ping().await;
        assert!(stopped.contains("is it running?"), "{stopped}");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn object_names_do_not_collide_across_networks() {
        assert_ne!(object_name("a", "b-c"), object_name("a-b", "c"));
    }

    #[test]
    fn spec_hash_tracks_every_field() {
        let base = ContainerSpec {
            image: "a".into(),
            entrypoint: None,
            cmd: vec![],
            env: BTreeMap::new(),
            ports: vec![1],
            data_dir: "/d".into(),
        };
        let changed = ContainerSpec {
            cmd: vec!["--x".into()],
            ..base.clone()
        };
        let script = ContainerSpec {
            entrypoint: Some(vec!["sh".into()]),
            ..base.clone()
        };
        assert_ne!(spec_hash(&base), spec_hash(&script));
        assert_eq!(spec_hash(&base), spec_hash(&base.clone()));
        assert_ne!(spec_hash(&base), spec_hash(&changed));
    }
}

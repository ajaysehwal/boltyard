//! Exports: a whole network in one file, with the data of its nodes, to use on another computer or
//! as a copy.
//!
//! The file is a ZIP archive with a description of the network and a folder of data per node.

use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use boltyard_adapters::{default_version, image};
use boltyard_core::{Error, NetworkSpec, Result, validate_name};
use boltyard_runtime::Data;
use serde::{Deserialize, Serialize};
use tokio::{sync::mpsc, task::spawn_blocking};
use ts_rs::TS;
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::{
    Engine,
    memory::Nodes,
    snapshots::{live, log_failure},
};

/// Goes up when older versions of Boltyard would misunderstand the file.
pub(crate) const FORMAT: u32 = 1;
/// Describes the network inside the archive.
pub(crate) const MANIFEST: &str = "boltyard.toml";
/// How many pieces of a file can wait between Docker and the archive.
pub(crate) const QUEUE: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct Exported {
    pub path: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Manifest {
    pub format: u32,
    /// The version of Boltyard that wrote it.
    pub boltyard: String,
    /// In seconds since 1970.
    pub created_at: u64,
    /// How the app draws the network. Only the app knows what it means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    /// User and group that the data of each node belongs to.
    pub owners: BTreeMap<String, [u64; 2]>,
    pub network: NetworkSpec,
    #[serde(default)]
    pub seen: Nodes,
}

/// Where the data of a node is inside the archive.
pub(crate) fn folder(node: &str) -> String {
    format!("nodes/{node}")
}

pub(crate) fn io_err(path: &Path) -> impl Fn(io::Error) -> Error {
    let context = path.display().to_string();
    move |source| Error::Io {
        context: context.clone(),
        source,
    }
}

/// The network with everything that a copy of it needs to be the same elsewhere.
///
/// Its nodes keep their versions even where the default is another one, and its data is stored
/// under their own names.
fn portable(spec: &NetworkSpec) -> NetworkSpec {
    let mut spec = spec.clone();
    for node in &mut spec.nodes {
        node.volume = None;
        if node.version.is_none() && node.image.is_none() {
            node.version = Some(default_version(node.kind).into());
        }
    }
    spec
}

/// The other end of what [`boltyard_runtime::Runtime::read_data`] sends, for code that blocks.
struct Received {
    from: mpsc::Receiver<Vec<u8>>,
    chunk: io::Cursor<Vec<u8>>,
}

impl Read for Received {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let read = self.chunk.read(buffer)?;
            if read > 0 || buffer.is_empty() {
                return Ok(read);
            }
            match self.from.blocking_recv() {
                Some(chunk) => self.chunk = io::Cursor::new(chunk),
                None => return Ok(0),
            }
        }
    }
}

/// Adds the data of a node, given as a tar archive, and returns its user and group.
fn pack(zip: &mut ZipWriter<File>, node: &str, data: impl Read) -> Result<[u64; 2]> {
    let failed = |source| Error::Io {
        context: format!("exporting {node}"),
        source,
    };
    let mut owner = [0, 0];
    let mut data = tar::Archive::new(data);
    for entry in data.entries().map_err(failed)? {
        let mut entry = entry.map_err(failed)?;
        let path = entry.path().map_err(failed)?.into_owned();
        let kind = entry.header().entry_type();
        let unusable = |why| {
            let path = path.display();
            Error::invalid(format!("cannot export {node}, because `{path}` {why}"))
        };
        let path = path
            .to_str()
            .ok_or_else(|| unusable("has a name that is not text"))?;
        let path = path.trim_start_matches("./").trim_end_matches('/');
        if path.is_empty() || path == "." {
            let header = entry.header();
            owner = [header.uid().map_err(failed)?, header.gid().map_err(failed)?];
            continue;
        }
        let name = format!("{}/{path}", folder(node));
        let options = SimpleFileOptions::default()
            .unix_permissions(entry.header().mode().map_err(failed)? & 0o777)
            .large_file(entry.size() > u32::MAX.into());
        let packed = |e: zip::result::ZipError| failed(e.into());
        if kind.is_dir() {
            zip.add_directory(name, options).map_err(packed)?;
        } else if kind.is_file() {
            zip.start_file(name, options).map_err(packed)?;
            io::copy(&mut entry, zip).map_err(failed)?;
        } else {
            return Err(unusable("is a link or a device"));
        }
    }
    Ok(owner)
}

/// A file that only gets its name once it is complete, and is deleted otherwise.
struct Unfinished {
    temp: PathBuf,
    path: PathBuf,
}

impl Unfinished {
    fn create(path: &Path) -> Result<(Self, File)> {
        let name = path
            .file_name()
            .filter(|_| !path.is_dir())
            .ok_or_else(|| Error::invalid(format!("`{}` is not a file name", path.display())))?;
        let temp = format!(".{}.{}.part", name.to_string_lossy(), std::process::id());
        let temp = path.with_file_name(temp);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        // It contains private keys.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(&temp).map_err(io_err(path))?;
        let path = path.to_owned();
        Ok((Self { temp, path }, file))
    }

    fn finish(self, file: File) -> Result<Exported> {
        file.sync_all().map_err(io_err(&self.path))?;
        let size_bytes = file.metadata().map_err(io_err(&self.path))?.len();
        fs::rename(&self.temp, &self.path).map_err(io_err(&self.path))?;
        Ok(Exported {
            path: self.path.display().to_string(),
            size_bytes,
        })
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        // Gone already if it was finished.
        let _ = fs::remove_file(&self.temp);
    }
}

/// Runs work that blocks, away from everything that must not wait for it.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    spawn_blocking(work)
        .await
        .unwrap_or_else(|e| Err(Error::invalid(e.to_string())))
}

/// The export or copy is complete, and an error must not look as if it was not.
fn not_started(network: &str, e: Error) -> Error {
    Error::invalid(format!(
        "this worked, but `{network}` did not start again: {e}"
    ))
}

impl Engine {
    /// Writes a whole network to one file, with the wallets, channels and keys of its nodes.
    /// Replaces the file if it exists. Nodes that are running stop for a moment.
    ///
    /// A client can add its own `layout`, which [`Engine::import`] gives back.
    pub async fn export(
        &self,
        network: &str,
        path: &Path,
        layout: Option<String>,
    ) -> Result<Exported> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        // First, so that nothing stops for a place that cannot be written to.
        let (unfinished, file) = Unfinished::create(path)?;
        let helper = image(spec.bitcoind()?);
        self.runtime.ensure_image(&helper).await?;
        // Learns the latest balances and channels.
        self.state(network).await?;

        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let mut manifest = Manifest {
            format: FORMAT,
            boltyard: env!("CARGO_PKG_VERSION").into(),
            created_at: now.unwrap_or_default().as_secs(),
            layout,
            owners: BTreeMap::new(),
            network: portable(&spec),
            seen: self.memory.recall(network),
        };
        let running = self.running_nodes(network).await?;
        let packed = async {
            self.pause(&spec).await?;
            let mut zip = ZipWriter::new(file);
            for node in &spec.nodes {
                self.runtime.ensure_data(network, node.volume()).await?;
                let (to, from) = mpsc::channel(QUEUE);
                let name = node.name.clone();
                let pack = blocking(move || {
                    let chunk = io::Cursor::default();
                    let owner = pack(&mut zip, &name, Received { from, chunk })?;
                    Ok((zip, owner))
                });
                let read = self.runtime.read_data(network, &helper, node.volume(), to);
                let (read, packed) = tokio::join!(read, pack);
                // If Docker failed, the other side only knows that something is missing.
                read?;
                let owner;
                (zip, owner) = packed?;
                manifest.owners.insert(node.name.clone(), owner);
            }
            Ok::<_, Error>(zip)
        }
        .await;
        let resumed = self.resume(&spec, &running).await;
        let mut zip = packed?;
        let exported = blocking(move || {
            let text = toml::to_string(&manifest).map_err(|e| Error::invalid(e.to_string()))?;
            let failed = |e: zip::result::ZipError| io_err(&unfinished.path)(e.into());
            zip.start_file(MANIFEST, SimpleFileOptions::default())
                .map_err(failed)?;
            io::Write::write_all(&mut zip, text.as_bytes()).map_err(io_err(&unfinished.path))?;
            let file = zip.finish().map_err(failed)?;
            unfinished.finish(file)
        })
        .await?;
        resumed.map_err(|e| not_started(network, e))?;
        Ok(exported)
    }

    /// Copies a whole network, with its wallets and channels, under a new name. The copy is stopped.
    /// Its nodes have the same keys, so it can only run while the original is stopped.
    pub async fn duplicate(&self, network: &str, name: &str) -> Result<()> {
        if network == name {
            return Err(Error::invalid(format!("network `{name}` already exists")));
        }
        // Always in the same order, so that two copies made at once never wait for each other.
        let (first, second) = (network.min(name), network.max(name));
        let _guards = (self.change(first).await, self.change(second).await);
        let spec = self.store.load(network)?;
        let mut copy = portable(&spec);
        copy.name = name.into();
        self.check_name(name).await?;
        let helper = image(spec.bitcoind()?);
        self.runtime.ensure_image(&helper).await?;
        self.state(network).await?;

        let running = self.running_nodes(network).await?;
        let copied = async {
            self.pause(&spec).await?;
            for node in &spec.nodes {
                self.runtime.ensure_data(network, node.volume()).await?;
            }
            let source = |volume: &str| Data::Elsewhere {
                network: network.into(),
                volume: volume.into(),
            };
            let pairs = spec.nodes.iter().zip(&copy.nodes);
            let copies = pairs.map(|(from, to)| (source(from.volume()), live(to)));
            self.copy_all(name, &helper, copies.collect()).await?;
            self.store.create(&copy)
        }
        .await;
        if copied.is_err() {
            self.discard(&copy).await;
        } else {
            self.memory.replace(name, self.memory.recall(network));
        }
        let resumed = self.resume(&spec, &running).await;
        if copied.is_err() {
            log_failure("start the network again", resumed);
            return copied;
        }
        resumed.map_err(|e| not_started(network, e))
    }

    /// Networks that exist, and those that only have data in Docker.
    async fn taken_names(&self) -> Result<HashSet<String>> {
        let mut taken = self.runtime.networks_with_data().await?;
        taken.extend(self.store.list()?);
        Ok(taken)
    }

    /// Fails unless a network with data can be created under this name without touching another.
    pub(crate) async fn check_name(&self, name: &str) -> Result<()> {
        validate_name(name)?;
        if self.store.list()?.iter().any(|n| n == name) {
            return Err(Error::invalid(format!("network `{name}` already exists")));
        }
        if self.taken_names().await?.contains(name) {
            return Err(Error::invalid(format!(
                "Docker already has data of another network called `{name}`, choose another name"
            )));
        }
        Ok(())
    }

    /// The wanted name, or the next one like it that is free.
    pub(crate) async fn free_name(&self, wanted: &str) -> Result<String> {
        Ok(next_free(wanted, &self.taken_names().await?))
    }
}

/// `demo`, then `demo-2`, `demo-3` and so on.
pub(crate) fn next_free(wanted: &str, taken: &HashSet<String>) -> String {
    const LONGEST: usize = 32;
    let numbered = (2..).map(|n| {
        let end = format!("-{n}");
        let start = &wanted[..wanted.len().min(LONGEST - end.len())];
        format!("{}{end}", start.trim_end_matches('-'))
    });
    std::iter::once(wanted.to_owned())
        .chain(numbered)
        .find(|name| !taken.contains(name))
        .expect("there are more numbers than networks")
}

#[cfg(test)]
mod tests {
    use boltyard_core::NodeKind;

    use super::*;

    #[test]
    fn free_names_stay_valid() {
        let long = "a".repeat(32);
        let taken = ["demo", "demo-2", &long].map(String::from).into();
        assert_eq!(next_free("new", &taken), "new");
        assert_eq!(next_free("demo", &taken), "demo-3");
        validate_name(&next_free(&long, &taken)).unwrap();
        assert_ne!(next_free(&long, &taken), long);
    }

    #[test]
    fn a_portable_network_does_not_depend_on_this_computer() {
        let mut spec = NetworkSpec::generate("demo", &[(NodeKind::Lnd, 2)]);
        spec.rename("alice", "shop").unwrap();
        spec.nodes[2].image = Some("mine:1".into());
        let portable = portable(&spec);
        assert!(portable.nodes.iter().all(|n| n.volume() == n.name));
        let version = |i: usize| portable.nodes[i].version.as_deref();
        assert_eq!(version(1), Some(default_version(NodeKind::Lnd)));
        assert_eq!(version(2), None, "it has an image of its own");
    }

    #[test]
    fn links_are_never_exported() {
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_mode(0o777);
        header.set_size(0);
        tar.append_link(&mut header, "./key", "/etc/passwd")
            .unwrap();
        let tar = tar.into_inner().unwrap();
        let path = std::env::temp_dir().join(format!("boltyard-links-{}.zip", std::process::id()));
        let (unfinished, file) = Unfinished::create(&path).unwrap();
        let error = pack(&mut ZipWriter::new(file), "alice", &*tar).unwrap_err();
        assert!(error.to_string().contains("`key` is a link"), "{error}");
        let temp = unfinished.temp.clone();
        drop(unfinished);
        assert!(!temp.exists() && !path.exists(), "nothing is left behind");
    }
}

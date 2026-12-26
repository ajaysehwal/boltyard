//! Imports: networks from files that Boltyard or Polar exported.
//!
//! Files can come from anyone. Nothing in them is written to this computer's disk: names inside
//! the archive only choose which of its files go into the Docker volume of which node.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufWriter, Read, Write},
    path::Path,
};

use boltyard_adapters::{default_version, image};
use boltyard_core::{Error, NetworkSpec, NodeKind, Result};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use ts_rs::TS;
use zip::ZipArchive;

use crate::{
    Engine,
    export::{FORMAT, MANIFEST, Manifest, QUEUE, blocking, folder, io_err},
    lnc,
    memory::Nodes,
    polar,
};

/// Far more than networks need, and little enough not to fill a disk by surprise.
const MAX_BYTES: u64 = 20 << 30;
const MAX_FILES: usize = 100_000;
/// For the description of the network, which is read into memory.
const MAX_DESCRIPTION: u64 = 16 << 20;
/// How much is sent to Docker at once.
const CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ImportSource {
    Boltyard,
    Polar,
}

/// What an import would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct ImportPlan {
    pub source: ImportSource,
    /// The network's own name, or the next one like it that is free.
    pub name: String,
    /// In seconds since 1970, if the file says.
    #[ts(type = "number | null")]
    pub created_at: Option<u64>,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub nodes: Vec<ImportedNode>,
    pub notes: Vec<ImportNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct ImportedNode {
    pub name: String,
    /// Its name in the file, if that is another one.
    pub was: Option<String>,
    pub kind: NodeKind,
    /// The image tag it will run, or the whole image if the file asks for one.
    pub version: String,
}

/// Something the user should know before importing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct ImportNote {
    pub kind: NoteKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum NoteKind {
    /// Does not come across.
    LeftOut,
    /// Comes across, but not as it was.
    Changed,
    /// Is only safe if the file is from someone the user trusts.
    Warning,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct Imported {
    pub name: String,
    /// What a client gave to [`Engine::export`].
    pub layout: Option<String>,
    /// Where Polar drew the nodes, in its own scale.
    pub positions: BTreeMap<String, [f64; 2]>,
}

/// What a file describes, whichever program wrote it.
#[derive(Debug)]
pub(crate) struct Plan {
    pub source: ImportSource,
    pub created_at: Option<u64>,
    pub network: NetworkSpec,
    /// Names in the file of nodes that get another one, by their new name.
    pub renamed: BTreeMap<String, String>,
    pub seen: Nodes,
    pub layout: Option<String>,
    pub positions: BTreeMap<String, [f64; 2]>,
    pub notes: Vec<ImportNote>,
    /// For every node of the network, in the same order.
    pub data: Vec<NodeData>,
}

/// Which files of the archive belong to a node.
#[derive(Debug)]
pub(crate) struct NodeData {
    pub folder: String,
    /// User and group.
    pub owner: [u64; 2],
    /// Says where a file from the folder goes in the node's data, if anywhere.
    pub place: fn(&str) -> Option<String>,
}

pub(crate) fn note(kind: NoteKind, text: impl Into<String>) -> ImportNote {
    let text = printable(&text.into());
    ImportNote { kind, text }
}

/// Text from a file, without what could make a terminal show something else.
fn printable(text: &str) -> String {
    let hidden =
        |c: char| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.replace(hidden, "\u{fffd}")
}

/// A file that was read and checked, but not imported yet.
struct Opened {
    zip: ZipArchive<File>,
    plan: Plan,
    /// The files of every node, by their number in the archive, and where they go.
    files: Vec<Vec<(usize, String)>>,
    size_bytes: u64,
}

const DAMAGED: &str = "the file is damaged or incomplete";

fn damaged(e: impl std::fmt::Display) -> Error {
    Error::invalid(format!("{DAMAGED} ({e})"))
}

/// Whether a name stays inside the folder it is put in, on any system.
fn is_safe(name: &str) -> bool {
    name.len() <= 1024
        && !name.contains(['\\', '\0'])
        && name
            .trim_end_matches('/')
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}

fn open(path: &Path) -> Result<Opened> {
    let file = File::open(path).map_err(io_err(path))?;
    if !file.metadata().map_err(io_err(path))?.is_file() {
        return Err(Error::invalid(format!(
            "`{}` is not a file",
            path.display()
        )));
    }
    let mut zip = ZipArchive::new(file).map_err(|_| {
        Error::invalid("not an export of Boltyard or Polar, or the file is damaged or incomplete")
    })?;
    if zip.len() > MAX_FILES {
        return Err(Error::invalid("the file contains too many files"));
    }
    let mut names = Vec::with_capacity(zip.len());
    for index in 0..zip.len() {
        let name = zip
            .name_for_index(index)
            .ok_or_else(|| damaged("no name"))?;
        let name = name.map_err(damaged)?.into_owned();
        if !is_safe(&name) {
            return Err(Error::invalid(format!(
                "the file is not safe to import, because `{name}` would leave its folder"
            )));
        }
        names.push(name);
    }

    let mut plan = if names.iter().any(|n| n == MANIFEST) {
        from_boltyard(&description(&mut zip, MANIFEST)?)?
    } else if names.iter().any(|n| n == polar::DESCRIPTION) {
        polar::plan(&description(&mut zip, polar::DESCRIPTION)?)?
    } else {
        return Err(Error::invalid("not an export of Boltyard or Polar"));
    };

    let mut size_bytes: u64 = 0;
    let mut files = vec![Vec::new(); plan.data.len()];
    let mut had_sessions = vec![false; plan.data.len()];
    for (index, name) in names.iter().enumerate() {
        let entry = zip.by_index_raw(index).map_err(damaged)?;
        if entry.is_symlink() {
            return Err(Error::invalid(format!(
                "the file is not safe to import, because `{name}` is a link"
            )));
        }
        for (node, data) in plan.data.iter().enumerate() {
            let inside = name
                .strip_prefix(&data.folder)
                .and_then(|n| n.strip_prefix('/'))
                .filter(|n| !n.is_empty());
            // Apps of the original must not be able to use the copy.
            if inside.is_some_and(lnc::holds_sessions) {
                had_sessions[node] = true;
            } else if let Some(target) = inside.and_then(data.place) {
                size_bytes = size_bytes.saturating_add(entry.size());
                files[node].push((index, target));
            }
        }
    }
    for (node, _) in plan.network.nodes.iter().zip(had_sessions).filter(|n| n.1) {
        plan.notes.push(note(
            NoteKind::LeftOut,
            format!(
                "the apps paired with {} through Lightning Node Connect, and their accounts. Pair \
                 them again to use the copy.",
                node.name
            ),
        ));
    }
    if size_bytes > MAX_BYTES {
        return Err(Error::invalid(format!(
            "the network is too large to import: {} GB, and the limit is {} GB",
            size_bytes >> 30,
            MAX_BYTES >> 30
        )));
    }
    Ok(Opened {
        zip,
        plan,
        files,
        size_bytes,
    })
}

fn description(zip: &mut ZipArchive<File>, name: &str) -> Result<String> {
    let file = zip.by_name(name).map_err(damaged)?;
    let mut text = String::new();
    file.take(MAX_DESCRIPTION + 1)
        .read_to_string(&mut text)
        .map_err(damaged)?;
    if text.len() as u64 > MAX_DESCRIPTION {
        return Err(Error::invalid(format!("`{name}` in the file is too large")));
    }
    Ok(text)
}

fn from_boltyard(text: &str) -> Result<Plan> {
    #[derive(Deserialize)]
    struct Version {
        format: u32,
    }
    let Version { format } = toml::from_str(text).map_err(damaged)?;
    if format > FORMAT {
        return Err(Error::invalid(
            "the file is from a newer version of Boltyard. Update Boltyard to import it",
        ));
    }
    let manifest: Manifest = toml::from_str(text).map_err(damaged)?;
    let mut network = manifest.network;
    for node in &mut network.nodes {
        node.volume = None;
    }
    network.validate()?;

    let mut notes = Vec::new();
    for name in go_offline(&mut network) {
        let off = match network.node(&name)?.kind {
            NodeKind::Litd => "Tor is off",
            _ => "Tor and Lightning Node Connect are off",
        };
        notes.push(note(
            NoteKind::Changed,
            format!(
                "{off} in {name} until you change that, because the original has the same \
                 addresses."
            ),
        ));
    }
    for node in &network.nodes {
        if let Some(image) = &node.image {
            notes.push(note(
                NoteKind::Warning,
                format!("{} runs its own Docker image, {image}.", node.name),
            ));
        }
        if let Some(command) = &node.command {
            let command = command.split_whitespace().collect::<Vec<_>>().join(" ");
            notes.push(note(
                NoteKind::Warning,
                format!("{} has its own startup command: {command}", node.name),
            ));
        }
        if !node.args.is_empty() {
            let args = node.args.join(" ");
            notes.push(note(
                NoteKind::Warning,
                format!("{} starts with extra arguments: {args}", node.name),
            ));
        }
        if !node.env.is_empty() {
            let names: Vec<_> = node.env.keys().map(String::as_str).collect();
            notes.push(note(
                NoteKind::Warning,
                format!("{} sets variables: {}", node.name, names.join(", ")),
            ));
        }
    }
    let data = network.nodes.iter().map(|node| NodeData {
        folder: folder(&node.name),
        owner: manifest.owners.get(&node.name).copied().unwrap_or_default(),
        place: |path| Some(path.into()),
    });
    Ok(Plan {
        source: ImportSource::Boltyard,
        created_at: Some(manifest.created_at),
        data: data.collect(),
        network,
        renamed: BTreeMap::new(),
        seen: manifest.seen,
        layout: manifest.layout,
        positions: BTreeMap::new(),
        notes,
    })
}

/// Turns off what makes nodes reachable from the internet, and returns the names of those nodes. A
/// file must not do that by itself, and the original may still use the same addresses.
fn go_offline(spec: &mut NetworkSpec) -> Vec<String> {
    let mut changed = Vec::new();
    for node in spec.nodes.iter_mut().filter(|n| n.tor || n.lnc) {
        node.tor = false;
        node.lnc = false;
        changed.push(node.name.clone());
    }
    changed
}

/// Reads exactly as much as was announced, because a tar archive cannot be corrected afterwards.
struct Exact<R> {
    from: R,
    left: u64,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        // Reading past the end is also what makes the archive compare its checksum.
        let read = self.from.read(buffer)?;
        self.left = match (read, self.left) {
            (0, 0) => 0,
            (0, _) => return Err(io::ErrorKind::UnexpectedEof.into()),
            (read, left) => left
                .checked_sub(read as u64)
                .ok_or(io::ErrorKind::InvalidData)?,
        };
        Ok(read)
    }
}

/// Writes files from the archive as a tar archive, with nothing in it but files and folders.
fn unpack(
    zip: &mut ZipArchive<File>,
    files: &[(usize, String)],
    [uid, gid]: [u64; 2],
    to: impl Write,
) -> Result<()> {
    let mut tar = tar::Builder::new(BufWriter::with_capacity(CHUNK, to));
    for (index, target) in files {
        let entry = zip.by_index(*index).map_err(damaged)?;
        let mut header = tar::Header::new_gnu();
        header.set_uid(uid);
        header.set_gid(gid);
        // Never with permission to act as another user.
        header.set_mode(match entry.unix_mode() {
            Some(mode) => mode & 0o777,
            None if entry.is_dir() => 0o700,
            None => 0o600,
        });
        let size = if entry.is_dir() {
            header.set_entry_type(tar::EntryType::Directory);
            0
        } else {
            entry.size()
        };
        header.set_size(size);
        let data = Exact {
            from: entry,
            left: size,
        };
        tar.append_data(&mut header, target.trim_end_matches('/'), data)
            .map_err(damaged)?;
    }
    let mut rest = tar.into_inner().map_err(damaged)?;
    rest.flush().map_err(damaged)
}

/// Passes on what is written to [`boltyard_runtime::Runtime::write_data`].
struct Sent {
    to: mpsc::Sender<io::Result<Vec<u8>>>,
    cancelled: watch::Receiver<bool>,
}

impl Write for Sent {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if *self.cancelled.borrow() {
            return Err(io::Error::other("cancelled"));
        }
        let sent = self.to.blocking_send(Ok(data.into()));
        sent.map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Engine {
    /// Reads and checks a file without importing it.
    pub async fn plan_import(&self, path: &Path) -> Result<ImportPlan> {
        let path = path.to_owned();
        let Opened {
            mut plan,
            size_bytes,
            ..
        } = blocking(move || open(&path)).await?;
        let nodes = plan.network.nodes.iter().map(|node| ImportedNode {
            name: node.name.clone(),
            was: plan.renamed.remove(&node.name),
            kind: node.kind,
            version: printable(
                node.image
                    .as_deref()
                    .or(node.version.as_deref())
                    .unwrap_or(default_version(node.kind)),
            ),
        });
        Ok(ImportPlan {
            source: plan.source,
            nodes: nodes.collect(),
            name: self.free_name(&plan.network.name).await?,
            created_at: plan.created_at,
            size_bytes,
            notes: plan.notes,
        })
    }

    /// Creates a network from a file, under `name` or the one that [`Engine::plan_import`]
    /// suggests. It is stopped. If this fails, nothing is left of it.
    pub async fn import(&self, path: &Path, name: Option<&str>) -> Result<Imported> {
        let path = path.to_owned();
        let Opened {
            mut zip,
            plan,
            files,
            ..
        } = blocking(move || open(&path)).await?;
        let mut network = plan.network;
        network.name = match name {
            Some(name) => name.into(),
            None => self.free_name(&network.name).await?,
        };
        let _guard = self.change(&network.name).await;
        self.check_name(&network.name).await?;

        let helper = image(network.bitcoind()?);
        self.until_shutdown(self.runtime.ensure_image(&helper))
            .await?;
        let cancelled = self.shutting_down.subscribe();
        // From here on, being cancelled must not drop a request to Docker. Docker would still carry
        // it out, and could create something after everything was cleaned up.
        let created = async {
            for ((node, data), files) in network.nodes.iter().zip(&plan.data).zip(files) {
                self.check_running()?;
                let (to, from) = mpsc::channel(QUEUE);
                let owner = data.owner;
                let cancelled = cancelled.clone();
                let unpack = blocking(move || {
                    let sent = Sent {
                        to: to.clone(),
                        cancelled,
                    };
                    let unpacked = unpack(&mut zip, &files, owner, sent);
                    // Nobody takes the data any more, so the reason is on Docker's side.
                    let refused = to.is_closed();
                    if unpacked.is_err() {
                        // Or Docker would take what it has for everything.
                        let _ = to.blocking_send(Err(io::Error::other("cancelled")));
                    }
                    Ok((zip, unpacked, refused))
                });
                let volume = node.volume();
                let write = self
                    .runtime
                    .write_data(&network.name, &helper, volume, from);
                let (written, sent) = tokio::join!(write, unpack);
                let (unpacked, refused);
                (zip, unpacked, refused) = sent?;
                if !refused {
                    unpacked?;
                }
                written?;
            }
            // Only now, so that an unfinished network is never offered.
            self.store.create(&network)
        };
        if let Err(e) = created.await {
            self.discard(&network).await;
            // The reason, rather than what it looked like to Docker.
            self.check_running()?;
            return Err(e);
        }
        self.memory.replace(&network.name, plan.seen);
        Ok(Imported {
            name: network.name,
            layout: plan.layout,
            positions: plan.positions,
        })
    }

    /// Makes an import that is in progress fail and clean up. Nothing can be started afterwards.
    pub fn cancel(&self) {
        self.shutting_down.send_replace(true);
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;

    struct Temp(PathBuf);

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn temp(name: &str) -> Temp {
        let name = format!("boltyard-import-{name}-{}.zip", std::process::id());
        Temp(std::env::temp_dir().join(name))
    }

    fn manifest(format: u32) -> String {
        let manifest = Manifest {
            format,
            boltyard: "0.0.0".into(),
            created_at: 1,
            layout: Some("{}".into()),
            owners: [("alice".into(), [7, 8])].into(),
            network: NetworkSpec::generate("demo", &[(NodeKind::Lnd, 1)]),
            seen: Nodes::new(),
        };
        toml::to_string(&manifest).unwrap()
    }

    fn archive(name: &str, files: &[(&str, &str)]) -> Temp {
        let temp = temp(name);
        let mut zip = ZipWriter::new(File::create(&temp.0).unwrap());
        for (name, text) in files {
            let options = SimpleFileOptions::default().unix_permissions(0o4755);
            zip.start_file(*name, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        temp
    }

    fn problem(temp: &Temp) -> String {
        open(&temp.0).err().expect("must be refused").to_string()
    }

    #[test]
    fn data_goes_to_the_node_it_belongs_to() {
        let manifest = manifest(FORMAT);
        let files = [
            (MANIFEST, manifest.as_str()),
            ("nodes/alice/data/wallet.db", "secret"),
            ("nodes/alice-2/other", "of a node that does not exist"),
            ("nodes/bitcoind/regtest/blocks", "blocks"),
        ];
        let temp = archive("good", &files);
        let mut opened = open(&temp.0).unwrap();
        assert_eq!(opened.plan.layout.as_deref(), Some("{}"));
        assert_eq!(opened.size_bytes, 12);
        assert_eq!(opened.files[0], [(3, "regtest/blocks".into())]);
        assert_eq!(opened.files[1], [(1, "data/wallet.db".into())]);

        let mut tar = Vec::new();
        let owner = opened.plan.data[1].owner;
        unpack(&mut opened.zip, &opened.files[1], owner, &mut tar).unwrap();
        let mut tar = tar::Archive::new(&*tar);
        let mut entries = tar.entries().unwrap();
        let mut entry = entries.next().unwrap().unwrap();
        assert_eq!(entry.path().unwrap().to_str(), Some("data/wallet.db"));
        let header = entry.header();
        assert_eq!((header.uid().unwrap(), header.gid().unwrap()), (7, 8));
        assert_eq!(header.mode().unwrap(), 0o755, "without the setuid bit");
        let mut text = String::new();
        entry.read_to_string(&mut text).unwrap();
        assert_eq!(text, "secret");
        assert!(entries.next().is_none());
    }

    #[test]
    fn apps_of_the_original_stay_behind() {
        let kept = ("nodes/alice/data/wallet.db", "keys");
        let sessions = [
            (
                NodeKind::Lnd,
                "boltyard-lnc/",
                "boltyard-lnc/regtest/litd.db",
            ),
            (
                NodeKind::Litd,
                "lit/regtest/litd.db",
                "lit/regtest/litd.db-wal",
            ),
        ];
        for (kind, one, other) in sessions {
            let mut manifest: Manifest = toml::from_str(&manifest(FORMAT)).unwrap();
            manifest.network.nodes[1].kind = kind;
            let manifest = toml::to_string(&manifest).unwrap();
            let [one, other] = [one, other].map(|path| format!("nodes/alice/{path}"));
            let files = [(MANIFEST, &*manifest), (&*one, ""), (&*other, "x"), kept];
            let opened = open(&archive("sessions", &files).0).unwrap();
            assert_eq!(opened.files[1], [(3, "data/wallet.db".into())]);
            let notes: Vec<_> = opened.plan.notes.iter().map(|n| n.kind).collect();
            assert_eq!(notes, [NoteKind::LeftOut]);

            let opened = open(&archive("no-sessions", &[(MANIFEST, &*manifest), kept]).0).unwrap();
            assert!(opened.plan.notes.is_empty(), "nothing to tell");
        }
    }

    #[test]
    fn names_that_leave_their_folder_are_refused() {
        let safe = ["a", "a/b", "a/b/", "a/..b", "a/b c", ".hidden"];
        let unsafe_names = [
            "", "/", "/a", "../a", "a/../b", "a/..", "./a", "a//b", "a\\b", "a\0b", "..",
        ];
        assert!(safe.into_iter().all(is_safe));
        for name in unsafe_names {
            assert!(!is_safe(name), "{name:?}");
        }
        let manifest = manifest(FORMAT);
        let files = [
            (MANIFEST, manifest.as_str()),
            ("nodes/alice/../../evil", "x"),
        ];
        let error = problem(&archive("escape", &files));
        assert!(error.contains("not safe"), "{error}");
    }

    #[test]
    fn links_are_refused() {
        let temp = temp("link");
        let mut zip = ZipWriter::new(File::create(&temp.0).unwrap());
        let options = SimpleFileOptions::default();
        zip.start_file(MANIFEST, options).unwrap();
        zip.write_all(manifest(FORMAT).as_bytes()).unwrap();
        zip.add_symlink("nodes/alice/data", "/etc", options)
            .unwrap();
        zip.finish().unwrap();
        let error = problem(&temp);
        assert!(error.contains("is a link"), "{error}");
    }

    #[test]
    fn files_that_cannot_be_used_say_why() {
        let newer = manifest(FORMAT + 1);
        let error = problem(&archive("newer", &[(MANIFEST, &newer)]));
        assert!(error.contains("newer version of Boltyard"), "{error}");
        let error = problem(&archive("other", &[("readme.txt", "hello")]));
        assert!(error.contains("not an export"), "{error}");
        let error = problem(&archive("broken", &[(MANIFEST, "format = ")]));
        assert!(error.contains(DAMAGED), "{error}");
        let large = "#".repeat(MAX_DESCRIPTION as usize + 1);
        let error = problem(&archive("large", &[(MANIFEST, &large)]));
        assert!(error.contains("too large"), "{error}");

        let temp = temp("text");
        fs::write(&temp.0, "not a zip").unwrap();
        assert!(problem(&temp).contains("not an export"));
        assert!(open(&std::env::temp_dir()).is_err(), "a folder");
    }

    #[test]
    fn damage_is_noticed() {
        let manifest = manifest(FORMAT);
        let text = "secret ".repeat(1000);
        let files = [(MANIFEST, &*manifest), ("nodes/alice/data", &*text)];
        let temp = archive("damaged", &files);
        let good = fs::read(&temp.0).unwrap();

        fs::write(&temp.0, &good[..good.len() / 2]).unwrap();
        assert!(problem(&temp).contains("damaged"), "half of it is missing");

        // Somewhere in the compressed data, just after its name.
        let mut bad = good.clone();
        let name = b"nodes/alice/data";
        let at = good.windows(name.len()).position(|w| w == name).unwrap();
        bad[at + name.len() + 12] ^= 0xff;
        fs::write(&temp.0, bad).unwrap();
        let mut opened = open(&temp.0).unwrap();
        let unpacked = unpack(&mut opened.zip, &opened.files[1], [0, 0], io::sink());
        assert!(unpacked.unwrap_err().to_string().contains(DAMAGED));
    }

    #[test]
    fn data_that_is_longer_or_shorter_than_announced_is_refused() {
        let read = |left| {
            let from: &[u8] = b"12345";
            io::copy(&mut Exact { from, left }, &mut io::sink())
        };
        assert_eq!(read(5).unwrap(), 5);
        assert!(read(4).is_err() && read(6).is_err());
    }

    #[test]
    fn text_from_a_file_cannot_control_a_terminal() {
        let note = note(NoteKind::Warning, "runs \u{1b}[2Jevil\u{202e}\n");
        assert_eq!(note.text, "runs \u{fffd}[2Jevil\u{fffd}\u{fffd}");
    }

    #[test]
    fn whatever_runs_code_of_others_is_announced() {
        let mut network = NetworkSpec::generate("demo", &[(NodeKind::Lnd, 1)]);
        let alice = &mut network.nodes[1];
        alice.image = Some("evil/lnd:1".into());
        alice.args = vec!["--x".into()];
        alice.command = Some("lnd --y".into());
        alice.env = [("A".into(), "1".into())].into();
        alice.tor = true;
        let text = manifest(FORMAT);
        let mut manifest: Manifest = toml::from_str(&text).unwrap();
        manifest.network = network;
        let plan = from_boltyard(&toml::to_string(&manifest).unwrap()).unwrap();
        let of = |kind| plan.notes.iter().filter(|n| n.kind == kind).count();
        assert_eq!((of(NoteKind::Warning), of(NoteKind::Changed)), (4, 1));
        assert!(!plan.network.nodes[1].tor);
    }
}

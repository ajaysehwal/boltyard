//! What developers need to use a node from their own software.

use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use boltyard_adapters::{Bitcoind, P2P_PORT, cli, docs, driver};
use boltyard_core::{ConnectInfo, Credential, Error, NodeAccess, Result, Secret};
use boltyard_runtime::Runtime;

use crate::Engine;

/// Macaroons, runes and certificates that the user asked for as files, because the ones of the
/// nodes are inside Docker.
pub struct SavedKeys(PathBuf);

impl SavedKeys {
    pub fn new(home: &Path) -> Self {
        Self(home.join("credentials"))
    }

    /// Writes the files of a node and returns their folder. Nobody but the user can read them.
    fn save<'a>(
        &self,
        network: &str,
        node: &str,
        secrets: impl Iterator<Item = &'a Secret>,
    ) -> Result<PathBuf> {
        let dir = self.0.join(network).join(node);
        let failed = |path: &Path| {
            let context = path.display().to_string();
            move |source| Error::Io { context, source }
        };
        fs::create_dir_all(&dir).map_err(failed(&dir))?;
        for secret in secrets {
            let Some(file) = &secret.file else { continue };
            let path = dir.join(file);
            // Something may be reading it right now.
            if fs::read(&path).is_ok_and(|saved| saved == secret.content) {
                continue;
            }
            let mut options = OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options
                .open(&path)
                .and_then(|mut f| f.write_all(&secret.content))
                .map_err(failed(&path))?;
        }
        Ok(dir)
    }

    /// Deletes the files of a node, or of all nodes of a network.
    pub fn delete(&self, network: &str, node: Option<&str>) -> Result<()> {
        let mut dir = self.0.join(network);
        dir.extend(node);
        match fs::remove_dir_all(&dir) {
            Err(source) if source.kind() != ErrorKind::NotFound => Err(Error::Io {
                context: dir.display().to_string(),
                source,
            }),
            _ => Ok(()),
        }
    }
}

impl Engine {
    /// What a developer needs to use a node from their own code or shell.
    pub async fn connect_info(&self, network: &str, node: &str) -> Result<ConnectInfo> {
        let spec = self.store.load(network)?;
        let node = spec.node(node)?;
        let ports = self.ports(network, &node.name).await?;
        let access = self.access(network, &node.name, &ports);
        let mut info = match driver(node.kind) {
            Some(driver) => {
                let mut info = driver.connect_info(&access).await?;
                let pubkey = self.node(&spec, &node.name).await?.info().await?.pubkey;
                let port = access.host_port(P2P_PORT)?;
                info.addresses.push(Credential::new(
                    "Peer address",
                    format!("{pubkey}@127.0.0.1:{port}"),
                ));
                info
            }
            None => Bitcoind::connect_info(&access)?,
        };
        let (program, options) = cli(node.kind)[0];
        let container = Runtime::container_name(network, &node.name);
        info.shell = match options.contains('$') {
            // The options read files in the container, not on this computer.
            true => {
                format!("docker exec -it {container} sh -c '{program} {options} \"$@\"' {program}")
            }
            false => format!("docker exec -it {container} {program} {options}"),
        };
        info.docs = docs(node.kind);
        Ok(info)
    }

    /// Saves the macaroons, runes and certificates of a node as files for software that wants
    /// them that way, and returns their folder. They are deleted together with the node.
    pub async fn save_keys(&self, network: &str, node: &str) -> Result<PathBuf> {
        let _guard = self.change(network).await;
        let info = self.connect_info(network, node).await?;
        let secrets = info.logins.iter().flat_map(|l| &l.secrets);
        self.saved_keys
            .save(network, node, secrets.chain(&info.certificates))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_keys_are_private_and_go_away_with_their_node() {
        let home = std::env::temp_dir().join(format!("boltyard-keys-{}", std::process::id()));
        let keys = SavedKeys::new(&home);
        let secret = |file: Option<&str>| Secret {
            label: "Macaroon".into(),
            file: file.map(Into::into),
            formats: Vec::new(),
            content: vec![1, 2, 255],
        };
        let secrets = [secret(Some("admin.macaroon")), secret(None)];
        let alice = keys.save("net", "alice", secrets.iter()).unwrap();
        let bob = keys.save("net", "bob", secrets.iter()).unwrap();
        let file = alice.join("admin.macaroon");
        let written = || fs::metadata(&file).unwrap().modified().unwrap();
        let first = written();
        // Only a file that has changed is written again.
        keys.save("net", "alice", secrets.iter()).unwrap();
        assert_eq!(written(), first);
        fs::write(&file, "old").unwrap();
        keys.save("net", "alice", secrets.iter()).unwrap();
        assert_eq!(fs::read_dir(&alice).unwrap().count(), 1);
        assert_eq!(fs::read(&file).unwrap(), [1, 2, 255]);
        #[cfg(unix)]
        {
            let mode = std::os::unix::fs::PermissionsExt::mode(
                &fs::metadata(&file).unwrap().permissions(),
            );
            assert_eq!(mode & 0o777, 0o600);
        }
        keys.delete("net", Some("alice")).unwrap();
        assert!(!alice.exists() && bob.exists());
        keys.delete("net", None).unwrap();
        assert!(!bob.exists());
        keys.delete("net", None).unwrap();
        fs::remove_dir_all(home).unwrap();
    }
}

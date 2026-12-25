//! Copies the data of nodes: from volume to volume, and to and from files on this computer.

use std::{
    collections::{HashMap, HashSet},
    io,
    time::Duration,
};

use bollard::{
    models::{ContainerCreateBody, HostConfig, Mount, MountType, VolumeCreateRequest},
    query_parameters::{
        CreateContainerOptionsBuilder, DownloadFromContainerOptionsBuilder,
        ListContainersOptionsBuilder, ListVolumesOptionsBuilder, RemoveVolumeOptions,
        UploadToContainerOptionsBuilder, WaitContainerOptions,
    },
};
use boltyard_core::{Error, Result};
use futures_util::{StreamExt, TryStreamExt, stream};
use tokio::sync::mpsc;

use crate::{LABEL_NETWORK, Runtime, docker_err, labels, object_name, optional};

/// Set on the volumes of snapshots and on the containers that copy data.
const LABEL_SNAPSHOT: &str = "dev.boltyard.snapshot";

/// Prints the size in KiB. Everything is written to disk before it counts as copied.
const COPY: &str = "cp -a /from/. /to/ && sync && du -sk /to | cut -f1";

/// Docker answers an upload only once all of it has arrived.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// A place for the data of one node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    /// What the node itself uses, by the name of its volume.
    Live(String),
    /// A copy that belongs to a snapshot.
    Snapshot { id: String, volume: String },
    /// What a node of another network uses.
    Elsewhere { network: String, volume: String },
}

impl Data {
    /// Names of nodes and their volumes never contain `--`, so the two kinds cannot collide.
    fn name(&self, network: &str) -> String {
        match self {
            Self::Live(volume) => object_name(network, volume),
            Self::Elsewhere { network, volume } => object_name(network, volume),
            Self::Snapshot { id, volume } => {
                object_name(network, &format!("snapshot--{id}--{volume}"))
            }
        }
    }
}

fn mount(volume: String, path: &str, read_only: bool) -> Mount {
    Mount {
        typ: Some(MountType::VOLUME),
        source: Some(volume),
        target: Some(path.into()),
        read_only: Some(read_only),
        ..Default::default()
    }
}

impl Runtime {
    /// Copies the data of a node and returns its size in bytes. Whatever was in `to` is replaced.
    ///
    /// Nothing may be using `from` for writing. `image` only has to contain a shell, and has to be
    /// available already.
    pub async fn copy_data(
        &self,
        network: &str,
        image: &str,
        from: &Data,
        to: &Data,
    ) -> Result<u64> {
        let source = from.name(network);
        // Docker would silently create an empty one instead.
        let found = self.docker.inspect_volume(&source).await;
        if optional(found)?.is_none() {
            return Err(Error::Runtime(format!("the volume `{source}` is missing")));
        }

        let target = to.name(network);
        let copier = format!("{target}--copy");
        // Left over if an earlier attempt was cut short.
        self.remove_container(&copier).await?;
        self.delete_volume(&target).await?;

        let mut labels = labels(network);
        if let Data::Snapshot { id, .. } = to {
            labels.insert(LABEL_SNAPSHOT.into(), id.clone());
        }
        self.create_volume(&target, labels).await?;

        let copied = self.run_copy(network, image, &copier, source, target).await;
        self.remove_container(&copier).await?;
        copied
    }

    async fn run_copy(
        &self,
        network: &str,
        image: &str,
        copier: &str,
        source: String,
        target: String,
    ) -> Result<u64> {
        let mounts = vec![mount(source, "/from", true), mount(target, "/to", false)];
        self.create_copier(network, image, copier, mounts).await?;
        self.start(copier).await?;
        let ended = self
            .docker
            .wait_container(copier, None::<WaitContainerOptions>)
            .try_collect::<Vec<_>>()
            .await;
        let output: String = self
            .container_logs(copier.into(), 5, false)
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .flatten()
            .collect();
        let size = output.trim().parse::<u64>().ok().filter(|_| ended.is_ok());
        size.map(|kib| kib * 1024)
            .ok_or_else(|| Error::Runtime(format!("cannot copy data: {}", output.trim())))
    }

    /// Creates a container that can reach the given volumes and nothing else.
    async fn create_copier(
        &self,
        network: &str,
        image: &str,
        name: &str,
        mounts: Vec<Mount>,
    ) -> Result<()> {
        let mut labels = labels(network);
        labels.insert(LABEL_SNAPSHOT.into(), String::new());
        let body = ContainerCreateBody {
            image: Some(image.into()),
            entrypoint: Some(["sh", "-c", COPY].map(String::from).into()),
            cmd: Some(Vec::new()),
            // Files belong to different users, and keep them.
            user: Some("0:0".into()),
            labels: Some(labels),
            host_config: Some(HostConfig {
                mounts: Some(mounts),
                network_mode: Some("none".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let options = CreateContainerOptionsBuilder::new().name(name).build();
        self.docker
            .create_container(Some(options), body)
            .await
            .map_err(docker_err)?;
        Ok(())
    }

    async fn create_volume(&self, name: &str, labels: HashMap<String, String>) -> Result<()> {
        let request = VolumeCreateRequest {
            name: Some(name.into()),
            labels: Some(labels),
            ..Default::default()
        };
        self.docker
            .create_volume(request)
            .await
            .map_err(docker_err)?;
        Ok(())
    }

    /// Sends the data of a stopped node to `to`, as a tar archive. Ends early, without an error,
    /// when nobody receives it any more.
    ///
    /// Nothing from `image` runs, but it has to be available already.
    pub async fn read_data(
        &self,
        network: &str,
        image: &str,
        volume: &str,
        to: mpsc::Sender<Vec<u8>>,
    ) -> Result<()> {
        let volume = object_name(network, volume);
        let copier = format!("{volume}--copy");
        self.remove_container(&copier).await?;
        let mounts = vec![mount(volume, "/data", true)];
        self.create_copier(network, image, &copier, mounts).await?;
        // Works without starting the container. The dot stands for what is inside the folder.
        let options = DownloadFromContainerOptionsBuilder::new()
            .path("/data/.")
            .build();
        let docker = self.docker.clone().with_timeout(TRANSFER_TIMEOUT);
        let mut chunks = docker
            .download_from_container(&copier, Some(options))
            .boxed();
        let mut result = Ok(Default::default());
        while let Some(chunk) = chunks.next().await {
            result = chunk.map_err(docker_err);
            let Ok(chunk) = &result else { break };
            if to.send(chunk.to_vec()).await.is_err() {
                break;
            }
        }
        drop(chunks);
        self.remove_container(&copier).await?;
        result.map(drop)
    }

    /// Creates the data of a node from a tar archive. If an error comes `from` there, this fails
    /// and leaves a part of the data behind, for [`Runtime::remove_volume`] to delete.
    ///
    /// Nothing from `image` runs, but it has to be available already.
    pub async fn write_data(
        &self,
        network: &str,
        image: &str,
        volume: &str,
        from: mpsc::Receiver<io::Result<Vec<u8>>>,
    ) -> Result<()> {
        let volume = object_name(network, volume);
        let copier = format!("{volume}--copy");
        self.remove_container(&copier).await?;
        self.create_volume(&volume, labels(network)).await?;
        let mounts = vec![mount(volume, "/data", false)];
        self.create_copier(network, image, &copier, mounts).await?;
        let chunks = stream::unfold(from, |mut from| async {
            let chunk = from.recv().await?;
            Some((chunk.map(Into::into), from))
        });
        let options = UploadToContainerOptionsBuilder::new().path("/data").build();
        let docker = self.docker.clone().with_timeout(TRANSFER_TIMEOUT);
        let written = docker
            .upload_to_container(&copier, Some(options), bollard::body_try_stream(chunks))
            .await;
        self.remove_container(&copier).await?;
        written.map_err(docker_err)
    }

    /// Names of all networks that have data in Docker, also of those that belong to another
    /// `BOLTYARD_HOME` or were never completed.
    pub async fn networks_with_data(&self) -> Result<HashSet<String>> {
        let filters = HashMap::from([("label", vec![LABEL_NETWORK])]);
        let options = ListVolumesOptionsBuilder::new().filters(&filters).build();
        let volumes = self.docker.list_volumes(Some(options)).await;
        let volumes = volumes.map_err(docker_err)?.volumes.unwrap_or_default();
        Ok(volumes
            .into_iter()
            .filter_map(|mut v| v.labels.remove(LABEL_NETWORK))
            .collect())
    }

    /// Creates the volume of a node that never started, so that it can be copied like the others.
    pub async fn ensure_data(&self, network: &str, volume: &str) -> Result<()> {
        self.ensure_volume(network, &object_name(network, volume))
            .await
    }

    /// Permanently deletes the data of a node. Its containers have to be gone.
    pub async fn remove_volume(&self, network: &str, volume: &str) -> Result<()> {
        let volume = object_name(network, volume);
        // Left over if copying was cut short, and it would hold on to the volume.
        self.remove_container(&format!("{volume}--copy")).await?;
        self.delete_volume(&volume).await
    }

    /// Permanently deletes one snapshot of a network, or all of them, with what interrupted
    /// attempts left behind.
    pub async fn remove_snapshots(&self, network: &str, id: Option<&str>) -> Result<()> {
        let snapshot = match id {
            Some(id) => format!("{LABEL_SNAPSHOT}={id}"),
            None => LABEL_SNAPSHOT.into(),
        };
        let filters = HashMap::from([(
            "label",
            vec![format!("{LABEL_NETWORK}={network}"), snapshot],
        )]);
        if id.is_none() {
            let options = ListContainersOptionsBuilder::new()
                .all(true)
                .filters(&filters)
                .build();
            let copiers = self.docker.list_containers(Some(options)).await;
            for copier in copiers.map_err(docker_err)? {
                self.remove_container(&copier.id.unwrap_or_default())
                    .await?;
            }
        }
        let options = ListVolumesOptionsBuilder::new().filters(&filters).build();
        let volumes = self.docker.list_volumes(Some(options)).await;
        for volume in volumes.map_err(docker_err)?.volumes.unwrap_or_default() {
            self.delete_volume(&volume.name).await?;
        }
        Ok(())
    }

    async fn delete_volume(&self, name: &str) -> Result<()> {
        optional(
            self.docker
                .remove_volume(name, None::<RemoveVolumeOptions>)
                .await,
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_never_replaces_what_a_node_uses() {
        let live = Data::Live("alice".into()).name("demo");
        let copy = |id: &str| {
            let (id, volume) = (id.into(), "alice".into());
            Data::Snapshot { id, volume }.name("demo")
        };
        assert_eq!(live, object_name("demo", "alice"));
        assert_ne!(live, copy("1"));
        assert_ne!(copy("1"), copy("2"));
    }
}

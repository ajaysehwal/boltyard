//! Copies the data of nodes, for snapshots.

use std::collections::HashMap;

use bollard::{
    models::{ContainerCreateBody, HostConfig, Mount, MountType, VolumeCreateRequest},
    query_parameters::{
        CreateContainerOptionsBuilder, ListContainersOptionsBuilder, ListVolumesOptionsBuilder,
        RemoveVolumeOptions, WaitContainerOptions,
    },
};
use boltyard_core::{Error, Result};
use futures_util::{StreamExt, TryStreamExt};

use crate::{LABEL_NETWORK, Runtime, docker_err, labels, object_name, optional};

/// Set on the volumes of snapshots and on the containers that copy data.
const LABEL_SNAPSHOT: &str = "dev.boltyard.snapshot";

/// Prints the size in KiB. Everything is written to disk before it counts as copied.
const COPY: &str = "cp -a /from/. /to/ && sync && du -sk /to | cut -f1";

/// A place for the data of one node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    /// What the node itself uses, by the name of its volume.
    Live(String),
    /// A copy that belongs to a snapshot.
    Snapshot { id: String, volume: String },
}

impl Data {
    /// Names of nodes and their volumes never contain `--`, so the two kinds cannot collide.
    fn name(&self, network: &str) -> String {
        match self {
            Self::Live(volume) => object_name(network, volume),
            Self::Snapshot { id, volume } => {
                object_name(network, &format!("snapshot--{id}--{volume}"))
            }
        }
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
        let request = VolumeCreateRequest {
            name: Some(target.clone()),
            labels: Some(labels),
            ..Default::default()
        };
        self.docker
            .create_volume(request)
            .await
            .map_err(docker_err)?;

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
        let mount = |volume, path: &str, read_only| Mount {
            typ: Some(MountType::VOLUME),
            source: Some(volume),
            target: Some(path.into()),
            read_only: Some(read_only),
            ..Default::default()
        };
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
                mounts: Some(vec![
                    mount(source, "/from", true),
                    mount(target, "/to", false),
                ]),
                network_mode: Some("none".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let options = CreateContainerOptionsBuilder::new().name(copier).build();
        self.docker
            .create_container(Some(options), body)
            .await
            .map_err(docker_err)?;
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

    /// Creates the volume of a node that never started, so that it can be copied like the others.
    pub async fn ensure_data(&self, network: &str, volume: &str) -> Result<()> {
        self.ensure_volume(network, &object_name(network, volume))
            .await
    }

    /// Permanently deletes the data of a node. Its containers have to be gone.
    pub async fn remove_volume(&self, network: &str, volume: &str) -> Result<()> {
        self.delete_volume(&object_name(network, volume)).await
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

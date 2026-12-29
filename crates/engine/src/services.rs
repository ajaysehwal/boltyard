//! Servers that run next to a Lightning node and belong to it: a Cashu mint and an LNDhub.
//!
//! They keep their data in the volume of the node, so that backups and restores cannot split the
//! pair. A network works without them, so one that fails is only reported.

use boltyard_core::{Error, NodeSpec, Result};
use boltyard_runtime::{Helper, HelperSpec};
use futures_util::{StreamExt, future::try_join_all};

use super::{
    Engine, START_TIMEOUT, TUNNEL_TIMEOUT, cashu, lndhub, snapshots::log_failure, tunnel, wait_for,
};

pub(crate) struct Service {
    /// As in "the Cashu mint is not running".
    pub name: &'static str,
    pub helper: Helper,
    /// A public address for the service alone.
    pub tunnel: Helper,
    pub image: &'static str,
    pub port: u16,
    /// Answers once the service works.
    pub probe: &'static str,
    pub spec: fn(&NodeSpec) -> Result<HelperSpec<'_>>,
    /// Whether it is turned on, in the settings of a node.
    pub setting: fn(&mut NodeSpec) -> &mut bool,
}

const SERVICES: [&Service; 2] = [&cashu::SERVICE, &lndhub::SERVICE];

impl Service {
    fn is_on(&self, node: &NodeSpec) -> bool {
        *(self.setting)(&mut node.clone())
    }
}

/// Where a service is, or why it is not there.
pub(crate) struct ServiceState {
    pub enabled: bool,
    pub url: Option<String>,
    /// Only once it works, which takes about half a minute.
    pub public_url: Option<String>,
    /// Why it does not run, although its node does.
    pub error: Option<String>,
}

/// The images that these nodes need for their services.
pub(crate) fn images(nodes: &[&NodeSpec]) -> Vec<&'static str> {
    let used = |s: &&&Service| nodes.iter().any(|n| s.is_on(n));
    SERVICES.iter().filter(used).map(|s| s.image).collect()
}

impl Engine {
    /// Their tunnels stay open, so that they keep their addresses while the node restarts.
    pub(crate) async fn stop_services(&self, network: &str, node: &str) -> Result<()> {
        let stop = |s: &Service| self.runtime.stop_helper(network, node, s.helper);
        try_join_all(SERVICES.map(stop)).await.map(|_| ())
    }

    pub(crate) async fn remove_services(&self, network: &str, node: &str) -> Result<()> {
        self.stop_services(network, node).await?;
        self.close_service_tunnels(network, node).await?;
        let remove = |s: &Service| self.runtime.remove_helper(network, node, s.helper);
        try_join_all(SERVICES.map(remove)).await.map(|_| ())
    }

    pub(crate) async fn close_service_tunnels(&self, network: &str, node: &str) -> Result<()> {
        let close = |s: &Service| self.runtime.remove_helper(network, node, s.tunnel);
        try_join_all(SERVICES.map(close)).await.map(|_| ())
    }

    /// Gives stopped services to the node's new name. They keep their ports.
    pub(crate) async fn rename_services(&self, network: &str, from: &str, to: &str) -> Result<()> {
        let rename = |s: &Service| self.runtime.rename_helper(network, from, to, s.helper);
        try_join_all(SERVICES.map(rename)).await.map(|_| ())
    }

    async fn start_service(&self, network: &str, node: &NodeSpec, service: &Service) -> Result<()> {
        let name = &node.name;
        self.runtime
            .start_helper(network, name, service.helper, (service.spec)(node)?)
            .await?;
        let client = reqwest::Client::new();
        wait_for(service.name, START_TIMEOUT, || async {
            let port = self
                .runtime
                .helper_port(network, name, service.helper)
                .await?;
            let Some(port) = port else {
                let error = self.service_error(network, name, service).await;
                return Err(Error::node(name, error));
            };
            let url = format!("http://127.0.0.1:{port}{}", service.probe);
            let response = client.get(url).send().await;
            Ok(response
                .is_ok_and(|r| r.status().is_success())
                .then_some(()))
        })
        .await
    }

    /// Starts the services of nodes that work already. One that fails is reported when it is asked
    /// for, and does not keep the network from being used.
    pub(crate) async fn start_services(&self, network: &str, nodes: &[&NodeSpec]) -> Result<()> {
        let all = nodes.iter().flat_map(|node| SERVICES.map(|s| (*node, s)));
        try_join_all(all.map(|(node, service)| async move {
            if !service.is_on(node) {
                return self.turn_off_service(network, &node.name, service).await;
            }
            log_failure(
                &format!("start {} of {}", service.name, node.name),
                self.start_service(network, node, service).await,
            );
            Ok(())
        }))
        .await
        .map(|_| ())
    }

    async fn turn_off_service(&self, network: &str, node: &str, service: &Service) -> Result<()> {
        self.runtime
            .remove_helper(network, node, service.tunnel)
            .await?;
        self.runtime
            .stop_helper(network, node, service.helper)
            .await
    }

    /// Moves the services of a paused node to the node's restored data.
    pub(crate) async fn move_services(&self, network: &str, node: &NodeSpec) -> Result<()> {
        for service in SERVICES {
            if service.is_on(node) {
                let spec = (service.spec)(node)?;
                self.runtime
                    .replace_helper_data(network, &node.name, service.helper, spec)
                    .await?;
                continue;
            }
            for helper in [service.tunnel, service.helper] {
                self.runtime
                    .remove_helper(network, &node.name, helper)
                    .await?;
            }
        }
        Ok(())
    }

    /// Why a service stopped. Only its own final error, because other lines of its log could
    /// contain secrets.
    async fn service_error(&self, network: &str, node: &str, service: &Service) -> String {
        let logs = self.runtime.helper_logs(network, node, service.helper, 20);
        let logs: String = logs
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .flatten()
            .collect();
        let reason = logs.lines().rev().find_map(|l| l.strip_prefix("Error: "));
        match reason {
            Some(reason) => format!("{} stopped: {}", service.name, reason.trim()),
            None => format!("{} is not running", service.name),
        }
    }

    pub(crate) async fn service(
        &self,
        network: &str,
        node: &str,
        service: &Service,
    ) -> Result<ServiceState> {
        let enabled = service.is_on(self.store.load(network)?.node(node)?);
        let port = self
            .runtime
            .helper_port(network, node, service.helper)
            .await?;
        let public_url = match self
            .runtime
            .helper_port(network, node, service.tunnel)
            .await?
        {
            Some(port) => self
                .reachable_host(port)
                .await?
                .map(|host| format!("https://{host}")),
            None => None,
        };
        let is_down =
            enabled && port.is_none() && self.runtime.running_ports(network, node).await?.is_some();
        let error = match is_down {
            true => Some(self.service_error(network, node, service).await),
            false => None,
        };
        Ok(ServiceState {
            enabled,
            error,
            url: port.map(|p| format!("http://127.0.0.1:{p}")),
            public_url,
        })
    }

    pub(crate) async fn set_service(
        &self,
        network: &str,
        node: &str,
        service: &Service,
        on: bool,
    ) -> Result<()> {
        let _guard = self.change(network).await;
        let spec = self.store.load(network)?;
        let target = spec.node(node)?;
        (service.spec)(target)?;
        let stop = || self.runtime.stop_helper(network, node, service.helper);
        if on && self.runtime.running_ports(network, node).await?.is_some() {
            let started = self.start_service(network, target, service);
            if let Err(error) = self.until_shutdown(started).await {
                stop().await?;
                return Err(error);
            }
        } else if !on {
            self.turn_off_service(network, node, service).await?;
        }
        let updated = self.store.update(network, |spec| {
            let target = spec
                .nodes
                .iter_mut()
                .find(|n| n.name == node)
                .ok_or_else(|| Error::invalid("node no longer exists"))?;
            *(service.setting)(target) = on;
            Ok(())
        });
        if updated.is_err() && on && !service.is_on(target) {
            stop().await?;
        }
        updated
    }

    /// A separate, opt-in tunnel publishes only the HTTP endpoint of the service.
    pub(crate) async fn set_service_tunnel(
        &self,
        network: &str,
        node: &str,
        service: &Service,
        on: bool,
    ) -> Result<()> {
        let _guard = self.change(network).await;
        self.store.load(network)?.node(node)?;
        let close = || self.runtime.remove_helper(network, node, service.tunnel);
        if !on {
            return close().await;
        }
        let state = self.service(network, node, service).await?;
        if !state.enabled || state.url.is_none() {
            return Err(Error::invalid(format!("start {} first", service.name)));
        }
        if state.public_url.is_some() {
            return Ok(());
        }
        // One that is still running never became reachable, for instance after an interruption.
        close().await?;
        let helper = HelperSpec {
            image: tunnel::IMAGE,
            entrypoint: None,
            cmd: tunnel::http_command(&service.helper.host(node), service.port),
            env: vec![],
            port: Some(tunnel::STATUS_PORT),
            volume: None,
        };
        self.runtime
            .start_helper(network, node, service.tunnel, helper)
            .await?;
        let what = format!("the tunnel to {}", service.name);
        let result = self
            .until_shutdown(wait_for(&what, TUNNEL_TIMEOUT, || async {
                self.ensure_helper(network, node, service.tunnel).await?;
                Ok(self.service(network, node, service).await?.public_url)
            }))
            .await;
        if result.is_err() {
            close().await?;
        }
        result.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_access_targets_only_the_service() {
        for (service, address) in SERVICES
            .iter()
            .zip(["alice--mint:8085", "alice--lndhub:3000"])
        {
            let command = tunnel::http_command(&service.helper.host("alice"), service.port);
            assert_eq!(command.last().unwrap(), &format!("http://{address}"));
            assert_ne!(service.tunnel.host("alice"), Helper::Tunnel.host("alice"));
        }
    }
}

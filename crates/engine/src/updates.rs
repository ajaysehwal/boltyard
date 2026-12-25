//! Looks for newer versions of Boltyard, only when asked to.

use std::time::Duration;

use boltyard_core::{Error, Result};
use serde::Deserialize;

/// Where people download the latest version.
pub const DOWNLOADS: &str = "https://github.com/ajaysehwal/boltyard/releases/latest";
const LATEST: &str = "https://api.github.com/repos/ajaysehwal/boltyard/releases/latest";

/// The latest published version, if it is newer than this one.
///
/// GitHub sees the request like any visit to its website. It says nothing about this version, the
/// computer or its networks.
pub async fn newer_version() -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
    }

    let failed = |e: reqwest::Error| Error::Runtime(format!("cannot check for updates: {e}"));
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        // GitHub refuses requests without one.
        .user_agent("boltyard")
        .build()
        .map_err(failed)?;
    let response = http.get(LATEST).send().await;
    let response = response.and_then(|r| r.error_for_status());
    let release: Release = response.map_err(failed)?.json().await.map_err(failed)?;
    newer(env!("CARGO_PKG_VERSION"), &release.tag_name)
}

fn newer(current: &str, tag: &str) -> Result<Option<String>> {
    let latest = tag.strip_prefix('v').unwrap_or(tag);
    let unknown = || Error::Runtime(format!("cannot check for updates: unknown version `{tag}`"));
    let is_newer = numbers(latest).ok_or_else(unknown)? > numbers(current).ok_or_else(unknown)?;
    Ok(is_newer.then(|| latest.into()))
}

/// The three parts of a version, so that 0.0.10 comes after 0.0.9.
fn numbers(version: &str) -> Option<[u64; 3]> {
    let parts: Option<Vec<_>> = version.split('.').map(|part| part.parse().ok()).collect();
    parts?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_versions_are_offered() {
        let offered = |current, tag| newer(current, tag).unwrap();
        assert_eq!(offered("0.0.2", "v0.0.3").as_deref(), Some("0.0.3"));
        assert_eq!(offered("0.0.9", "v0.0.10").as_deref(), Some("0.0.10"));
        assert_eq!(offered("0.9.9", "v1.0.0").as_deref(), Some("1.0.0"));
        assert_eq!(offered("0.0.2", "v0.0.2"), None);
        // A build of the next version before it is published.
        assert_eq!(offered("0.1.0", "v0.0.3"), None);
    }

    #[tokio::test]
    #[ignore = "needs the internet"]
    async fn github_tells_the_latest_version() {
        newer_version().await.unwrap();
    }

    #[test]
    fn what_is_not_a_version_is_an_error() {
        for tag in ["", "nightly", "v1.0", "v1.0.0.0", "v1.0.0-beta"] {
            assert!(newer("0.0.2", tag).is_err(), "{tag}");
        }
        assert!(numbers(env!("CARGO_PKG_VERSION")).is_some());
    }
}

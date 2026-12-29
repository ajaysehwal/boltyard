use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use boltyard_adapters::{ECLAIR_BITCOIND, default_version, repository};
use boltyard_core::{Error, NodeKind, Result, validate_tag};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

const KINDS: [NodeKind; 6] = [
    NodeKind::Bitcoind,
    NodeKind::Lnd,
    NodeKind::Cln,
    NodeKind::Litd,
    NodeKind::Eclair,
    NodeKind::LdkServer,
];
/// Docker Hub returns at most 100 tags at a time. LND alone publishes one a day.
const TAG_PAGES: usize = 4;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    /// Versions for new networks, where they differ from the default.
    #[serde(default)]
    versions: BTreeMap<NodeKind, String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ImageSettings {
    pub kind: NodeKind,
    pub repository: String,
    /// The version new networks use.
    pub version: String,
    pub default_version: String,
    /// The Bitcoin Core version for networks with such a node, if it does not work with an older
    /// major version.
    pub bitcoind: Option<String>,
}

impl Settings {
    pub fn version(&self, kind: NodeKind) -> &str {
        self.versions
            .get(&kind)
            .map_or(default_version(kind), String::as_str)
    }

    pub fn images(&self) -> Vec<ImageSettings> {
        KINDS
            .map(|kind| ImageSettings {
                kind,
                repository: repository(kind).into(),
                version: self.version(kind).into(),
                default_version: default_version(kind).into(),
                bitcoind: (kind == NodeKind::Eclair).then(|| ECLAIR_BITCOIND.into()),
            })
            .into()
    }
}

pub struct SettingsFile {
    path: PathBuf,
}

impl SettingsFile {
    pub fn new(home: &Path) -> Self {
        Self {
            path: home.join("settings.toml"),
        }
    }

    fn io_err(&self, source: io::Error) -> Error {
        Error::Io {
            context: self.path.display().to_string(),
            source,
        }
    }

    pub fn load(&self) -> Result<Settings> {
        match fs::read_to_string(&self.path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|e| Error::invalid(format!("{}: {e}", self.path.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(self.io_err(e)),
        }
    }

    pub fn set_version(&self, kind: NodeKind, version: Option<String>) -> Result<()> {
        let mut settings = self.load()?;
        match version {
            Some(version) => {
                validate_tag(&version)?;
                settings.versions.insert(kind, version);
            }
            None => drop(settings.versions.remove(&kind)),
        }
        self.save(&settings)
    }

    fn save(&self, settings: &Settings) -> Result<()> {
        let text = toml::to_string_pretty(settings).map_err(|e| Error::invalid(e.to_string()))?;
        let temp = self.path.with_extension("tmp");
        fs::write(&temp, text).map_err(|e| self.io_err(e))?;
        fs::rename(&temp, &self.path).map_err(|e| self.io_err(e))
    }
}

/// Published versions from Docker Hub, newest first.
pub async fn available_versions(kind: NodeKind) -> Result<Vec<String>> {
    #[derive(Deserialize)]
    struct Page {
        next: Option<String>,
        results: Vec<Tag>,
    }
    #[derive(Deserialize)]
    struct Tag {
        name: String,
    }

    // Boltyard builds these.
    if matches!(kind, NodeKind::LdkServer | NodeKind::Eclair) {
        return Ok(vec![default_version(kind).into()]);
    }
    let failed = |e: reqwest::Error| Error::Runtime(format!("cannot list versions: {e}"));
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(failed)?;
    let repository = repository(kind);
    let base = format!("https://hub.docker.com/v2/repositories/{repository}/tags");
    let mut tags = Vec::new();
    for page in 1..=TAG_PAGES {
        let url = format!("{base}?page_size=100&ordering=last_updated&page={page}");
        let response = http
            .get(url)
            .send()
            .await
            .and_then(|r| r.error_for_status());
        let page: Page = response.map_err(failed)?.json().await.map_err(failed)?;
        tags.extend(
            page.results
                .into_iter()
                .map(|t| t.name)
                .filter(|t| is_useful(t)),
        );
        if page.next.is_none() {
            break;
        }
    }
    Ok(tags)
}

/// Hides tags that would bury the releases: dated daily builds, single-architecture copies, and
/// builds of Lightning Terminal whose web interface only works behind a proxy.
fn is_useful(tag: &str) -> bool {
    let dated = tag
        .strip_prefix("daily-testing-")
        .is_some_and(|d| d.starts_with(char::is_numeric));
    !dated
        && !["-amd64", "-arm64", "-arm32v7", "-arm64v8", "-path-prefix"]
            .iter()
            .any(|suffix| tag.ends_with(suffix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_can_be_changed_and_reset() {
        let home = std::env::temp_dir().join(format!("boltyard-settings-{}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        let file = SettingsFile::new(&home);
        assert_eq!(
            file.load().unwrap().version(NodeKind::Lnd),
            default_version(NodeKind::Lnd)
        );

        file.set_version(NodeKind::Lnd, Some("v0.21.8-beta".into()))
            .unwrap();
        assert_eq!(file.load().unwrap().version(NodeKind::Lnd), "v0.21.8-beta");
        assert!(
            file.set_version(NodeKind::Lnd, Some("evil/image:tag".into()))
                .is_err()
        );

        file.set_version(NodeKind::Lnd, None).unwrap();
        assert_eq!(
            file.load().unwrap().version(NodeKind::Lnd),
            default_version(NodeKind::Lnd)
        );
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn noisy_tags_are_hidden() {
        assert!(!is_useful("daily-testing-20261223"));
        assert!(!is_useful("master-arm64"));
        assert!(!is_useful("v0.18.0-path-prefix"));
        for tag in [
            "daily-testing-only",
            "v0.22.0-beta",
            "latest",
            "31.3-alpine",
        ] {
            assert!(is_useful(tag), "{tag}");
        }
    }
}

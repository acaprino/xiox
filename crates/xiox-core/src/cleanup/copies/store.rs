use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use xiox_model::{normalize_path, path_key};
use xiox_rules::Env;

use super::super::cache_files::{canonical_local_key, local_metadata, ordinary};

const INDEX_LIMIT: u64 = 8 * 1024 * 1024;
const ORPHAN_AGE: Duration = Duration::from_secs(14 * 24 * 60 * 60);

#[derive(Deserialize)]
struct InstallIndex {
    version: u32,
    plugins: BTreeMap<String, Vec<Install>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Install {
    install_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marketplace {
    source: Source,
    install_location: PathBuf,
}

#[derive(Deserialize)]
#[serde(tag = "source")]
enum Source {
    #[serde(rename = "github")]
    GitHub { repo: String, path: Option<PathBuf> },
    #[serde(rename = "git", alias = "url")]
    Git { url: String, path: Option<PathBuf> },
    #[serde(other)]
    Other,
}

impl Source {
    fn is_remote(&self) -> bool {
        match self {
            Self::GitHub { repo, .. } => repo.split_once('/').is_some_and(|(owner, name)| {
                !owner.is_empty() && !name.is_empty() && !name.contains('/')
            }),
            Self::Git { url, .. } => {
                url.starts_with("https://")
                    || url.starts_with("http://")
                    || url.starts_with("ssh://")
                    || url
                        .split_once(':')
                        .is_some_and(|(host, path)| host.contains('@') && !path.is_empty())
            }
            Self::Other => false,
        }
    }

    fn manifest(&self) -> &Path {
        match self {
            Self::Git {
                path: Some(path), ..
            }
            | Self::GitHub {
                path: Some(path), ..
            } => path,
            _ => Path::new(r".claude-plugin\marketplace.json"),
        }
    }

    fn matches_origin(&self, url: &str) -> bool {
        let url = url.strip_suffix(".git").unwrap_or(url);
        match self {
            Self::GitHub { repo, .. } => [
                "https://github.com/",
                "git@github.com:",
                "ssh://git@github.com/",
            ]
            .into_iter()
            .any(|prefix| {
                url.strip_prefix(prefix)
                    .is_some_and(|path| path.eq_ignore_ascii_case(repo))
            }),
            Self::Git { url: expected, .. } => {
                expected.strip_suffix(".git").unwrap_or(expected) == url
            }
            Self::Other => false,
        }
    }
}

pub(super) fn read_small(path: &Path, max: u64) -> Option<Vec<u8>> {
    let metadata = local_metadata(path)?;
    if !metadata.is_file() || metadata.len() > max {
        return None;
    }
    let mut contents = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(max + 1)
        .read_to_end(&mut contents)
        .ok()?;
    (contents.len() as u64 <= max).then_some(contents)
}

fn read_index<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let contents = read_small(path, INDEX_LIMIT)?;
    serde_json::from_slice(contents.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&contents)).ok()
}

pub(super) struct Store {
    root: PathBuf,
    installed: Vec<String>,
}

impl Store {
    pub(super) fn load(env: &Env) -> Option<Self> {
        let root = env
            .get("claude_code_plugin_cache_dir")
            .map(PathBuf::from)
            .or_else(|| {
                env.get("claude_config_dir")
                    .map(PathBuf::from)
                    .or_else(|| {
                        env.get("userprofile")
                            .map(|profile| Path::new(profile).join(".claude"))
                    })
                    .map(|config| config.join("plugins"))
            })?;
        if !local_metadata(&root)?.is_dir()
            || path_key(&fs::canonicalize(&root).ok()?) != path_key(&root)
        {
            return None;
        }
        let index: InstallIndex = read_index(&root.join("installed_plugins.json"))?;
        if index.version != 2 {
            return None;
        }
        // An ambiguous install path can refer to a cache entry through an alias.
        // In that case the index does not establish that any candidate is safe.
        let installed = index
            .plugins
            .into_values()
            .flatten()
            .map(|install| canonical_local_key(&install.install_path))
            .collect::<Option<_>>()?;
        Some(Self { root, installed })
    }

    fn unused(&self, path: &Path) -> bool {
        let key = path_key(path);
        self.installed
            .iter()
            .all(|installed| !contains(installed, &key) && !contains(&key, installed))
    }

    pub(super) fn old_version(&self, version: &Path) -> bool {
        version
            .ancestors()
            .nth(3)
            .is_some_and(|cache| path_key(cache) == path_key(&self.root.join("cache")))
            && self.unused(version)
            && orphaned(version)
    }

    pub(super) fn orphaned_versions(&self, cancel: &AtomicBool) -> Vec<PathBuf> {
        let cache = self.root.join("cache");
        if !local_metadata(&cache).is_some_and(|md| md.is_dir()) {
            return Vec::new();
        }
        let mut versions = Vec::new();
        for marketplace in directories(&cache) {
            for plugin in directories(&marketplace) {
                for version in directories(&plugin) {
                    if cancel.load(Ordering::Relaxed) {
                        return Vec::new();
                    }
                    if self.old_version(&version) {
                        versions.push(version);
                    }
                }
            }
        }
        versions
    }

    pub(super) fn marketplace_copies(&self) -> Vec<PathBuf> {
        let parent = self.root.join("marketplaces");
        if !local_metadata(&parent).is_some_and(|md| md.is_dir()) {
            return Vec::new();
        }
        let Some(index) =
            read_index::<BTreeMap<String, Marketplace>>(&self.root.join("known_marketplaces.json"))
        else {
            return Vec::new();
        };
        let local = index
            .values()
            .filter(|entry| !entry.source.is_remote())
            .map(|entry| canonical_local_key(&entry.install_location))
            .collect::<Option<Vec<_>>>();
        let Some(local) = local else {
            return Vec::new();
        };
        let stages: Vec<_> = directories(&parent)
            .filter(|path| staging_name(path).is_some())
            .collect();
        let mut copies = BTreeSet::new();
        for (name, marketplace) in index {
            let path = normalize_path(&marketplace.install_location);
            let Some(entry) = path.file_name().and_then(|entry| entry.to_str()) else {
                continue;
            };
            if !marketplace.source.is_remote()
                || !entry.eq_ignore_ascii_case(&name)
                || path
                    .parent()
                    .is_none_or(|dir| path_key(dir) != path_key(&parent))
            {
                continue;
            }
            if self.marketplace_copy(&path, &marketplace.source, &local) {
                copies.insert(path);
            }
            if let Source::GitHub { repo, .. } = &marketplace.source {
                let expected = repo.replace('/', "-");
                for stage in &stages {
                    if staging_name(stage)
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&expected))
                        && self.marketplace_copy(stage, &marketplace.source, &local)
                    {
                        copies.insert(stage.clone());
                    }
                }
            }
        }
        copies.into_iter().collect()
    }

    fn marketplace_copy(&self, path: &Path, source: &Source, local: &[String]) -> bool {
        let manifest = source.manifest();
        let key = path_key(path);
        manifest
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
            && local_metadata(&path.join(manifest)).is_some_and(|md| md.is_file())
            && self.unused(path)
            && local
                .iter()
                .all(|other| !contains(other, &key) && !contains(&key, other))
            && matches_origin(path, source)
    }
}

fn staging_name(path: &Path) -> Option<&str> {
    let (prefix, token) = path.file_name()?.to_str()?.rsplit_once("..~")?;
    (token.len() == 6 && token.bytes().all(|c| c.is_ascii_alphanumeric())).then_some(prefix)
}

fn matches_origin(path: &Path, source: &Source) -> bool {
    let Some(head) = read_small(&path.join(r".git\HEAD"), 1024) else {
        return false;
    };
    let Ok(head) = std::str::from_utf8(&head) else {
        return false;
    };
    let head = head.trim();
    if !head.starts_with("ref: refs/")
        && !(matches!(head.len(), 40 | 64) && head.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return false;
    }
    let Some(config) = read_small(&path.join(r".git\config"), 64 * 1024) else {
        return false;
    };
    let Ok(config) = std::str::from_utf8(&config) else {
        return false;
    };
    let mut origin = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            origin = line.eq_ignore_ascii_case(r#"[remote "origin"]"#);
        }
        if origin
            && line.split_once('=').is_some_and(|(key, value)| {
                key.trim().eq_ignore_ascii_case("url") && source.matches_origin(value.trim())
            })
        {
            return true;
        }
    }
    false
}

fn contains(parent: &str, path: &str) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|suffix| suffix.starts_with('\\'))
}

pub(super) fn directories(root: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let metadata = entry.metadata().ok()?;
            (ordinary(&metadata) && metadata.is_dir()).then(|| entry.path())
        })
}

fn orphaned(dir: &Path) -> bool {
    let Some(value) = read_small(&dir.join(".orphaned_at"), 32) else {
        return false;
    };
    let Ok(value) = std::str::from_utf8(&value) else {
        return false;
    };
    let Ok(millis) = value.trim().parse::<u64>() else {
        return false;
    };
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|now| now.checked_sub(Duration::from_millis(millis)))
        .is_some_and(|age| millis > 0 && age >= ORPHAN_AGE)
}

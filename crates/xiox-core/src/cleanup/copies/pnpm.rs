//! Additional stores outside the standard LocalAppData locations handled by pnpm.xml.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::super::cache_files::local_metadata;
use super::store::directories;
use xiox_rules::Env;

pub(super) fn stores(env: &Env, drives: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut paths = BTreeSet::new();
    let home = env.get("userprofile").map(PathBuf::from);
    for root in drives.into_iter().chain(home) {
        let store = root.join(".pnpm-store");
        if !local_metadata(&store).is_some_and(|md| md.is_dir()) {
            continue;
        }
        for dir in directories(&store) {
            let version = dir
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_prefix('v'));
            if !version.is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())) {
                continue;
            }
            // projects/ contains junctions to working directories and must stay in place.
            for name in ["files", "index"] {
                let path = dir.join(name);
                if local_metadata(&path).is_some_and(|md| md.is_dir()) {
                    paths.insert(path);
                }
            }
        }
    }
    paths.into_iter().collect()
}

/// Require a two-hex-digit bucket and a content-addressed file or package index.
/// One unknown entry disqualifies the entire subtree from recycling.
pub(super) fn store_entry(root: &Path, path: &Path, directory: bool) -> bool {
    let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if directory {
        return path.parent() == Some(root) && hex(name, 2);
    }
    if path.parent().and_then(Path::parent) != Some(root) {
        return false;
    }
    if root.ends_with("files") {
        hex(name.strip_suffix("-exec").unwrap_or(name), 126)
    } else {
        name.strip_suffix(".json")
            .and_then(|s| s.split_once('-'))
            .is_some_and(|(key, package)| hex(key, 62) && !package.is_empty())
    }
}

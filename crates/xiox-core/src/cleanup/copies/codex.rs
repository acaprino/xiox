//! Codex selects the standalone CLI and the server independently via current junctions.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::cache_files::local_metadata;
use super::store::{directories, read_small};
use crate::claude_versions::{parse_semver, SemVer};
use xiox_model::{normalize_path, path_key};
use xiox_rules::Env;

pub(super) fn old_releases(env: &Env, skipped: &mut Vec<String>) -> Vec<PathBuf> {
    let Some(home) = env.get("userprofile") else {
        return Vec::new();
    };
    let packages = Path::new(home).join(r".codex\packages");
    ["standalone", "app-server-daemon"]
        .into_iter()
        .filter_map(|name| {
            let package = packages.join(name);
            if fs::symlink_metadata(&package).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
                return None;
            }
            let eligible = older_than_current(&package);
            if eligible.is_none() {
                skipped.push(format!("Skipped Codex {name}: could not verify current, auto-update-version and the active package manifest. Finish updating and analyze again."));
            }
            eligible
        })
        .flatten()
        .collect()
}

fn older_than_current(package: &Path) -> Option<Vec<PathBuf>> {
    let releases = package.join("releases");
    if !local_metadata(&releases)?.is_dir() {
        return None;
    }
    // Read the junction itself. Never follow it outside this package's releases.
    let current = normalize_path(&fs::read_link(package.join("current")).ok()?);
    if path_key(current.parent()?) != path_key(&releases) {
        return None;
    }
    let (active, target) = release(&current)?;
    let update = read_small(&package.join("auto-update-version"), 256)?;
    if std::str::from_utf8(&update).ok()?.trim() != current.file_name()?.to_str()? {
        return None;
    }
    Some(
        directories(&releases)
            .filter(|dir| {
                release(dir).is_some_and(|(version, arch)| arch == target && version < active)
            })
            .collect(),
    )
}

fn release(dir: &Path) -> Option<(SemVer, &str)> {
    let (number, target) = dir.file_name()?.to_str()?.split_once('-')?;
    if !matches!(target, "x86_64-pc-windows-msvc" | "aarch64-pc-windows-msvc")
        || !number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return None;
    }
    let version = parse_semver(number)?;
    let manifest = read_small(&dir.join("codex-package.json"), 16 * 1024)?;
    let data: serde_json::Value = serde_json::from_slice(&manifest).ok()?;
    (data["layoutVersion"] == 1
        && data["variant"] == "codex"
        && data["target"] == target
        && data["version"] == number
        && data["entrypoint"] == "bin/codex.exe"
        && local_metadata(&dir.join("bin/codex.exe"))?.is_file())
    .then_some((version, target))
}

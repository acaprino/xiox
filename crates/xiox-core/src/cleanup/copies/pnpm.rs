//! Package stores must be handled as pairs. pnpm.xml covers only the metadata cache.

use std::collections::BTreeSet;
use std::fs;
use std::sync::atomic::Ordering;
use super::{tree, Kind, NativeCtx, Remove};
use std::path::{Path, PathBuf};

use super::super::cache_files::local_metadata;
use super::store::directories;
use xiox_rules::Env;

pub(super) fn stores(env: &Env, drives: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut paths = BTreeSet::new();
    let home = env.get("userprofile").map(PathBuf::from);
    let local = env.get("localappdata").map(|dir| Path::new(dir).join(r"pnpm\store"));
    let stores = drives.into_iter().chain(home).map(|root| root.join(".pnpm-store"));
    for store in stores.chain(local) {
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
            paths.insert(dir);
        }
    }
    paths.into_iter().collect()
}

const PARTS: [&str; 2] = ["files", "index"];
const RECOVERY_PREFIX: &str = "xiox-pnpm-";

pub(super) fn recovery_folder(root: &Path) -> Option<PathBuf> {
    if !local_metadata(root)?.is_dir() {
        return None;
    }
    directories(root).find(|dir| dir.file_name().and_then(|s| s.to_str())
        .is_some_and(|s| s.starts_with(RECOVERY_PREFIX)))
}

/// The version directory can contain unrelated data. Only its two verified children may move.
pub(super) fn inspect_pair(root: &Path, ctx: &NativeCtx) -> Option<(String, tree::TreeSize)> {
    if recovery_folder(root).is_some() {
        return None;
    }
    let mut size = tree::TreeSize::default();
    let mut key = xiox_model::path_key(root);
    for part in PARTS {
        let (child, measured) = tree::inspect(&root.join(part), Kind::Pnpm, ctx)?;
        key.push('|');
        key.push_str(child.split_once('|')?.1);
        size.files += measured.files;
        size.dirs += measured.dirs;
        size.bytes = size.bytes.saturating_add(measured.bytes);
    }
    Some((key, size))
}

/// Set the pair aside together, check it is the one shown, then delete it. Never overwrite an
/// entry recreated by pnpm. Until the deletion starts, a refusal puts both parts back.
pub(super) fn remove_pair(
    root: &Path, expected: &str, ctx: &NativeCtx, remove: &Remove, running: &dyn Fn() -> bool,
) -> Result<(), String> {
    let stage = root.join(format!("{RECOVERY_PREFIX}{}", std::process::id()));
    fs::create_dir(&stage).map_err(|e| format!("Cannot prepare {}: {e}", stage.display()))?;
    let mut moved = 0;
    let result = (|| {
        for part in PARTS {
            if ctx.cancel.load(Ordering::Relaxed) || running() {
                return Err("Stopped before deleting the store".to_string());
            }
            fs::rename(root.join(part), stage.join(part)).map_err(|e| e.to_string())?;
            moved += 1;
        }
        let same = inspect_pair(&stage, ctx).is_some_and(|(key, _)| {
            key.split_once('|').map(|(_, rest)| rest) == expected.split_once('|').map(|(_, rest)| rest)
        });
        if !same || fs::read_dir(&stage).map_err(|e| e.to_string())?.count() != PARTS.len()
            || ctx.cancel.load(Ordering::Relaxed) || running()
        {
            return Err("Store changed or is in use".to_string());
        }
        Ok(())
    })();
    if let Err(error) = result {
        for part in PARTS[..moved].iter().rev() {
            let original = root.join(part);
            if !fs::symlink_metadata(&original).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                || fs::rename(stage.join(part), &original).is_err()
            {
                return Err(format!("{error}. Restore the remaining folders from {}", stage.display()));
            }
        }
        fs::remove_dir(&stage).map_err(|e| format!("{error}. Check {}: {e}", stage.display()))?;
        return Err(error);
    }
    // A store deleted in part cannot be put back: what is left stays set aside, and Analyze names it.
    let gone = || fs::symlink_metadata(&stage).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    match remove(&stage) {
        Ok(()) if gone() => Ok(()),
        Ok(()) => Err(format!("Deletion left {} behind. Delete it by hand", stage.display())),
        Err(e) => Err(format!("Deletion stopped ({e}). Delete {} by hand", stage.display())),
    }
}

/// Require a two-hex-digit bucket and a content-addressed file or package index.
/// One unknown entry disqualifies the entire subtree from deletion.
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

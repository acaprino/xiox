use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::Ordering;

use xiox_model::path_key;
use xiox_project::{folder_id, FolderId};
use xiox_rules::Guard;

use super::super::cache_files::{local_metadata, ordinary};
use super::Kind;
use crate::native::NativeCtx;

#[derive(Default)]
pub(super) struct TreeSize {
    pub(super) bytes: u64,
    pub(super) files: u64,
    pub(super) dirs: u64,
}

pub(super) fn inspect(path: &Path, kind: Kind, ctx: &NativeCtx) -> Option<(String, TreeSize)> {
    let id = candidate_id(path, ctx.guard)?;
    let (size, stamp) = measure(path, kind, ctx)?;
    (candidate_id(path, ctx.guard)? == id)
        .then(|| (format!("{}|{id:?}|{stamp}", path_key(path)), size))
}

pub(super) fn candidate_id(path: &Path, guard: &Guard) -> Option<FolderId> {
    if guard.protected_dir_removal(path).is_some() || !local_metadata(path)?.is_dir() {
        return None;
    }
    folder_id(path)
}

/// Measure the exact tree sent to the Recycle Bin. If any entry is a reparse
/// point or unreadable, leave the entire tree alone.
fn measure(path: &Path, kind: Kind, ctx: &NativeCtx) -> Option<(TreeSize, u64)> {
    let mut dirs = vec![path.to_path_buf()];
    let mut size = TreeSize::default();
    let mut hasher = DefaultHasher::new();
    let git = path.join(".git");
    while let Some(dir) = dirs.pop() {
        if ctx.cancel.load(Ordering::Relaxed) {
            return None;
        }
        let current = local_metadata(&dir)?;
        if !current.is_dir() {
            return None;
        }
        if dir != path {
            // A Windows directory listing can lag behind the metadata of the directory itself.
            dir.strip_prefix(path).ok()?.hash(&mut hasher);
            (current.creation_time(), current.last_write_time(), current.len()).hash(&mut hasher);
        }
        size.dirs += 1;
        // A different enumeration order conservatively invalidates this preview.
        for entry in fs::read_dir(&dir).ok()? {
            let entry = entry.ok()?;
            if ctx.cancel.load(Ordering::Relaxed) {
                return None;
            }
            let md = entry.metadata().ok()?;
            if !ordinary(&md)
                || md.file_attributes()
                    & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_OFFLINE
                    != 0
            {
                return None;
            }
            let child = entry.path();
            if matches!(kind, Kind::Codex) && dir == path {
                match child.file_name()?.to_str()? {
                    "bin" | "codex-path" | "codex-resources" if md.is_dir() => {}
                    "codex-package.json" if md.is_file() => {}
                    _ => return None,
                }
            }
            if matches!(kind, Kind::Pnpm) && !super::pnpm::store_entry(path, &child, md.is_dir()) {
                return None;
            }
            // A remote clone is recycled intact, including its own .git, but
            // all other protections also apply to the contents of that folder.
            let guarded = match (kind, child.strip_prefix(&git)) {
                (Kind::Marketplace, Ok(rest)) => path.join(rest),
                _ => child.clone(),
            };
            let protected = if md.is_dir() {
                ctx.guard.protected_dir_removal(&guarded)
            } else {
                ctx.guard.protected(&guarded)
            };
            if protected.is_some() {
                return None;
            }
            child.strip_prefix(path).ok()?.hash(&mut hasher);
            md.is_dir().hash(&mut hasher);
            if md.is_dir() {
                dirs.push(child);
            } else if md.is_file() {
                (md.creation_time(), md.last_write_time(), md.len()).hash(&mut hasher);
                size.bytes = size.bytes.saturating_add(md.len());
                size.files += 1;
            }
        }
    }
    Some((size, hasher.finish()))
}

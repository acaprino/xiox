//! Claude loads installed plugin versions directly from its cache. Only versions
//! marked orphaned and absent from the install index are eligible. Marketplace
//! clones are a separate, opt-in operation because updates need those catalogs.

use std::collections::HashSet;
use std::fs;
use std::sync::atomic::Ordering;

use xiox_model::path_key;
use xiox_sessions::{SystemTrash, Trash};

use crate::native::{NativeCleaned, NativeCtx, NativeFound, NativeItem};

mod store;
mod tree;

#[cfg(test)]
mod tests;

use store::Store;
use tree::{candidate_id, inspect};

const RUNNING: &[&str] = &["claude.exe"];
const VERSIONS_ID: &str = "claude_orphaned_plugin_versions";
const MARKETPLACES_ID: &str = "claude_downloaded_marketplaces";

#[derive(Clone, Copy)]
enum Kind {
    Version,
    Marketplace,
}

fn analyze(ctx: &NativeCtx, kind: Kind) -> NativeFound {
    let mut found = NativeFound::default();
    let Some(store) = Store::load(ctx.env) else {
        return found;
    };
    let mut candidates = store.candidates(kind, ctx.cancel);
    candidates.sort();
    for path in candidates {
        if ctx.cancel.load(Ordering::Relaxed) {
            return NativeFound::default();
        }
        if let Some((key, size)) = inspect(&path, kind, ctx) {
            found.items.push(key);
            found.count += 1;
            found.files += size.files;
            found.bytes = found.bytes.saturating_add(size.bytes);
            found.detail.push(format!(
                "{} ({})",
                path.display(),
                xiox_model::fmt_size(size.bytes)
            ));
            found.candidates.push(crate::native::NativeCandidate {
                path,
                bytes: size.bytes,
                files: size.files,
            });
        } else {
            found.skipped += 1;
        }
    }
    found
}

fn clean(
    ctx: &NativeCtx,
    kind: Kind,
    found: &NativeFound,
    trash: &dyn Trash,
    running: &dyn Fn() -> bool,
) -> NativeCleaned {
    let mut done = NativeCleaned::default();
    let mut shown: HashSet<_> = found.items.iter().map(String::as_str).collect();
    let Some(store) = Store::load(ctx.env) else {
        done.note("Skipped: Claude Code's plugin index is unavailable. Run Analyze again.".into());
        return done;
    };
    let shown_paths: HashSet<_> = found
        .items
        .iter()
        .filter_map(|item| item.split_once('|').map(|(path, _)| path))
        .collect();
    for path in store.candidates(kind, ctx.cancel) {
        if ctx.cancel.load(Ordering::Relaxed) {
            break;
        }
        if !shown_paths.contains(path_key(&path).as_str()) {
            continue;
        }
        let Some(id) = candidate_id(&path, ctx.guard) else {
            continue;
        };
        let Some((_, size)) = inspect(&path, kind, ctx).filter(|(key, _)| shown.remove(key.as_str())) else {
            continue;
        };
        let eligible = Store::load(ctx.env).is_some_and(|fresh| match kind {
            Kind::Version => fresh.old_version(&path),
            Kind::Marketplace => fresh.marketplace_copies().contains(&path),
        });
        if !eligible || candidate_id(&path, ctx.guard) != Some(id) {
            done.note(format!("Skipped {}: folder is no longer eligible.", path.display()));
            continue;
        }
        if ctx.cancel.load(Ordering::Relaxed) {
            break;
        }
        if running() {
            done.note("Skipped: Claude Code is running.".into());
            break;
        }
        match trash.to_bin(&path) {
            Ok(()) if fs::symlink_metadata(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) => {
                done.removed += 1;
                done.files += size.files;
                done.dirs += size.dirs;
                done.recycled = done.recycled.saturating_add(size.bytes);
                done.done.push(format!("Moved to the Recycle Bin: {}", path.display()));
            }
            Ok(()) => {
                done.failed += 1;
                done.note(format!("{}: folder still present after recycling.", path.display()));
            }
            Err(error) => {
                done.failed += 1;
                done.note(format!("{}: {error}", path.display()));
            }
        }
    }
    if !shown.is_empty() {
        done.note("Skipped items that changed or are no longer eligible. Run Analyze again.".into());
    }
    done
}

fn claude_running() -> bool {
    !crate::rules::running_among(RUNNING, &crate::rules::processes()).is_empty()
}

pub(super) fn recycles(id: &str) -> bool {
    matches!(id, VERSIONS_ID | MARKETPLACES_ID)
}

fn item(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    warning: &'static str,
    analyze: fn(&NativeCtx) -> NativeFound,
    clean: fn(&NativeCtx, &NativeFound) -> NativeCleaned,
) -> NativeItem {
    NativeItem {
        id,
        label,
        description,
        analyze,
        clean,
        group: crate::rules::EMBEDDED_GROUP,
        warning: Some(warning),
        warning_extra: None,
        default_on: false,
        needs_admin: false,
        running: RUNNING,
        needs_preview: true,
    }
}

pub(crate) fn items() -> [NativeItem; 2] {
    [
        item(
            VERSIONS_ID,
            "Orphaned Claude Code plugin versions",
            "Finds plugin versions that have been orphaned for at least 14 days and are no longer installed.",
            "Close Claude Code first. Selected versions go to the Recycle Bin.",
            |ctx| analyze(ctx, Kind::Version),
            |ctx, found| clean(ctx, Kind::Version, found, &SystemTrash, &claude_running),
        ),
        item(
            MARKETPLACES_ID,
            "Downloaded Claude Code marketplace clones",
            "Finds local clones of remote marketplaces with no installed plugin loaded from inside the clone.",
            "Close Claude Code first. Catalogs go to the Recycle Bin. Restore them or refresh marketplaces in Claude Code before browsing or installing plugins.",
            |ctx| analyze(ctx, Kind::Marketplace),
            |ctx, found| clean(ctx, Kind::Marketplace, found, &SystemTrash, &claude_running),
        ),
    ]
}

//! Downloaded copies with an exact tree preview, revalidation and permanent removal.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use xiox_model::path_key;

use crate::native::{NativeCleaned, NativeCtx, NativeFound, NativeItem};

mod codex;
mod pnpm;
mod store;
mod tree;

#[cfg(test)]
mod tests;

use store::Store;
use tree::candidate_id;

const CLAUDE: &[&str] = &["claude.exe"];
const CODEX: &[&str] = &[
    "codex.exe",
    "codex-exec-server.exe",
    "codex-code-mode-host.exe",
];
const PNPM: &[&str] = &["pnpm.exe", "node.exe"];
const CODEX_ID: &str = "codex_old_releases";
const PNPM_ID: &str = "pnpm_extra_stores";
const VERSIONS_ID: &str = "claude_orphaned_plugin_versions";
const MARKETPLACES_ID: &str = "claude_downloaded_marketplaces";

#[derive(Clone, Copy)]
enum Kind {
    Version,
    Marketplace,
    Codex,
    Pnpm,
}

impl Kind {
    fn candidates(self, ctx: &NativeCtx) -> Option<Vec<PathBuf>> {
        Some(match self {
            Self::Version => Store::load(ctx.env)?.orphaned_versions(ctx.cancel),
            Self::Marketplace => Store::load(ctx.env)?.marketplace_copies(),
            Self::Codex => codex::old_releases(ctx.env, &mut Vec::new()),
            Self::Pnpm => pnpm::stores(ctx.env, super::global::scan::roots()),
        })
    }
}

fn analyze(ctx: &NativeCtx, kind: Kind) -> NativeFound {
    let mut skipped = Vec::new();
    let paths = match kind {
        Kind::Codex => codex::old_releases(ctx.env, &mut skipped),
        _ => kind.candidates(ctx).unwrap_or_default(),
    };
    let mut found = measure(ctx, kind, paths);
    found.skipped += skipped.len() as u64;
    found.detail.extend(skipped);
    found
}

fn inspect(path: &std::path::Path, kind: Kind, ctx: &NativeCtx) -> Option<(String, tree::TreeSize)> {
    match kind {
        Kind::Pnpm => pnpm::inspect_pair(path, ctx),
        _ => tree::inspect(path, kind, ctx),
    }
}

fn measure(ctx: &NativeCtx, kind: Kind, mut candidates: Vec<PathBuf>) -> NativeFound {
    let mut found = NativeFound::default();
    candidates.sort();
    for path in candidates {
        if ctx.cancel.load(Ordering::Relaxed) {
            return NativeFound::default();
        }
        if let Some((key, size)) = inspect(&path, kind, ctx) {
            if matches!(kind, Kind::Pnpm) && size.files == 0 {
                continue;
            }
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
            if matches!(kind, Kind::Pnpm) {
                if let Some(recovery) = pnpm::recovery_folder(&path) {
                    found.detail.push(format!("Interrupted pnpm cleanup. Check {} before retrying.", recovery.display()));
                    continue;
                }
            }
            found
                .detail
                .push(format!("Skipped {} (unverified contents)", path.display()));
        }
    }
    found
}

fn clean(
    ctx: &NativeCtx,
    kind: Kind,
    found: &NativeFound,
    remove: &Remove,
    running: &dyn Fn(&Path) -> bool,
) -> NativeCleaned {
    let mut done = NativeCleaned::default();
    let mut shown: HashSet<_> = found.items.iter().map(String::as_str).collect();
    let Some(candidates) = kind.candidates(ctx) else {
        done.note("Skipped: Claude Code's plugin index is unavailable. Run Analyze again.".into());
        return done;
    };
    let shown_paths: HashSet<_> = found
        .items
        .iter()
        .filter_map(|item| item.split_once('|').map(|(path, _)| path))
        .collect();
    for path in candidates {
        if ctx.cancel.load(Ordering::Relaxed) {
            break;
        }
        if !shown_paths.contains(path_key(&path).as_str()) {
            continue;
        }
        let Some(id) = candidate_id(&path, ctx.guard) else {
            continue;
        };
        let Some((key, size)) =
            inspect(&path, kind, ctx).filter(|(key, _)| shown.remove(key.as_str()))
        else {
            continue;
        };
        let eligible = match kind {
            Kind::Version => Store::load(ctx.env).is_some_and(|fresh| fresh.old_version(&path)),
            _ => kind
                .candidates(ctx)
                .is_some_and(|fresh| fresh.contains(&path)),
        };
        if !eligible || candidate_id(&path, ctx.guard) != Some(id) {
            done.note(format!(
                "Skipped {}: folder is no longer eligible.",
                path.display()
            ));
            continue;
        }
        if ctx.cancel.load(Ordering::Relaxed) {
            break;
        }
        if running(&path) {
            // Codex is judged release by release: the others can still go.
            if matches!(kind, Kind::Codex) {
                done.note(format!("Skipped {}: Codex is running from it.", path.display()));
                continue;
            }
            done.note("Skipped because the application is running.".into());
            break;
        }
        let removed = if matches!(kind, Kind::Pnpm) {
            pnpm::remove_pair(&path, &key, ctx, remove, &|| running(&path))
        } else {
            remove(&path)
        };
        match removed {
            Ok(()) if matches!(kind, Kind::Pnpm) || fs::symlink_metadata(&path)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                done.removed += 1;
                done.files += size.files;
                done.dirs += size.dirs;
                done.freed = done.freed.saturating_add(size.bytes);
                done.done
                    .push(if matches!(kind, Kind::Pnpm) {
                        format!("Deleted files and index from {}", path.display())
                    } else {
                        format!("Deleted {}", path.display())
                    });
            }
            Ok(()) => {
                done.failed += 1;
                done.note(format!(
                    "{}: folder still present after deletion.",
                    path.display()
                ));
            }
            Err(error) => {
                done.failed += 1;
                done.note(format!("{}: {error}", path.display()));
            }
        }
    }
    if !shown.is_empty() {
        done.note(
            "Skipped items that changed or are no longer eligible. Run Analyze again.".into(),
        );
    }
    done
}

/// How a verified tree leaves the disk: `delete` in the app; a test can make it fail.
type Remove = dyn Fn(&Path) -> Result<(), String>;

/// Delete the tree for good. A link inside it is removed as a link, never followed.
fn delete(path: &Path) -> Result<(), String> {
    fs::remove_dir_all(path).map_err(|e| e.to_string())
}

fn busy(names: &[&'static str]) -> bool {
    let active = crate::rules::processes();
    active.is_empty() || !crate::rules::running_among(names, &active).is_empty()
}

pub(super) fn manual(id: &str) -> bool {
    matches!(id, CODEX_ID | PNPM_ID)
}

fn item(
    id: &'static str,
    running: &'static [&'static str],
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
        running,
        needs_preview: true,
    }
}

pub(crate) fn items() -> [NativeItem; 4] {
    [
        item(
            VERSIONS_ID,
            CLAUDE,
            "Orphaned Claude Code plugin versions",
            "Finds plugin versions that have been orphaned for at least 14 days and are no longer installed.",
            "Close Claude Code first. Selected versions are deleted permanently.",
            |ctx| analyze(ctx, Kind::Version),
            |ctx, found| clean(ctx, Kind::Version, found, &delete, &|_| busy(CLAUDE)),
        ),
        item(
            MARKETPLACES_ID,
            CLAUDE,
            "Downloaded Claude Code marketplace clones",
            "Finds local clones of remote marketplaces with no installed plugin loaded from inside the clone.",
            "Close Claude Code first. Catalogs are deleted permanently. Refresh marketplaces in Claude Code before browsing or installing plugins.",
            |ctx| analyze(ctx, Kind::Marketplace),
            |ctx, found| clean(ctx, Kind::Marketplace, found, &delete, &|_| busy(CLAUDE)),
        ),
        item(
            CODEX_ID,
            // Codex keeps a daemon running: a name would block this entry for good. `clean` asks
            // each release whether a process runs from it (`codex::in_use`).
            &[],
            "Old Codex versions",
            "Finds older standalone and app server releases. Keeps the active version of each package and every newer version.",
            "A release that Codex is still running from is skipped. Older releases are deleted permanently. Going back to a previous version requires another download.",
            |ctx| analyze(ctx, Kind::Codex),
            |ctx, found| {
                clean(ctx, Kind::Codex, found, &delete, &|release| {
                    codex::in_use(release, &crate::rules::process_images(), CODEX)
                })
            },
        ),
        item(
            PNPM_ID,
            PNPM,
            "pnpm stores on local drives",
            "Finds paired package files and indexes in LocalAppData, your profile and each local fixed drive. Leaves projects and unrecognized stores untouched.",
            "Close Node and pnpm first. Packages and indexes are deleted permanently, together. The next pnpm install may download packages again. Hard links can reduce the space recovered.",
            |ctx| analyze(ctx, Kind::Pnpm),
            |ctx, found| clean(ctx, Kind::Pnpm, found, &delete, &|_| busy(PNPM)),
        ),
    ]
}

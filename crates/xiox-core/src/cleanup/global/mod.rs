//! Full-disk discovery and verified file removal for Cleanup's «All drives» category.
//! Discovered folders stay unticked and Caution by default, are excluded from remembered
//! selections, bulk select-all, «Don't ask again» and automatic cleaning, and delete only
//! files whose identity was verified during the current analysis.

mod disksage;
pub(crate) mod hints;
pub(crate) mod names;
pub(crate) mod scan;
#[cfg(test)]
mod tests;

use crate::sys::{fmt_count, fmt_size, plural};
use crate::view::{Check, LevelView, RowKind, RowView};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use xiox_rules::safedelete::delete_idle_with_retry;
use xiox_rules::{Env, Guard};

pub(crate) use hints::Hints;
pub(crate) use scan::{CoveredPaths, Group, Limits, Search, KIND_ORDER};
pub use scan::{DriveScanPrefs, Effort, Scan};

/// Maximum drive-discovered folder rows rendered at once inside Cleanup's «All drives» group.
/// Search filters all scanned groups before this cap is applied.
pub(crate) const MAX_SHOWN_GROUPS: usize = 200;
/// Individual drive files shown per page in the confirmation dialog.
pub(crate) const REVIEW_PAGE_SIZE: usize = 50;

pub(crate) struct CleanGroup {
    pub folder: PathBuf,
    pub kind_label: &'static str,
    pub files: Vec<scan::File>,
}

pub(crate) enum DriveJob {
    Analyze {
        roots: Option<Vec<PathBuf>>,
        prefs: DriveScanPrefs,
        limits: Limits,
    },
    Clean {
        groups: Vec<CleanGroup>,
    },
}

#[derive(Debug, Default)]
pub(crate) struct DriveCleanedItem {
    pub name: String,
    pub kind_label: &'static str,
    pub freed: u64,
    pub removed: u64,
    pub failed: u64,
    pub note: Option<String>,
}

#[derive(Debug, Default)]
pub struct DriveCleaned {
    pub(crate) freed: u64,
    pub(crate) removed: u64,
    pub(crate) failed: Vec<(PathBuf, String)>,
    pub(crate) unreached: u64,
    pub(crate) items: Vec<DriveCleanedItem>,
    pub(crate) by_kind: Vec<(String, u64)>,
}

pub(crate) fn guard() -> Guard {
    let mut env = Env::for_rules();
    let mut protected = crate::rules::own_folders(&env);
    if let Some(install) = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(PathBuf::from))
    {
        protected.push(install);
    }
    crate::rules::protect_own_folders(&mut env, &protected);
    Guard::new(&env)
}

fn delete_file(file: &scan::File, guard: &Guard, patient: bool) -> Result<u64, String> {
    if file.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pyc"))
        && (!super::cache_files::local_metadata(&file.path).is_some_and(|md| md.is_file())
            || !super::python_bytecode::bytecode_with_source(&file.path))
    {
        return Err("Python source is no longer available. Bytecode kept.".into());
    }
    delete_idle_with_retry(&file.path, guard, &file.identity, patient)
}

pub(crate) fn clean_selected(
    groups: &[CleanGroup],
    cancel: &AtomicBool,
    progress: impl Fn(f32, &Path),
) -> DriveCleaned {
    let guard = guard();
    let total: usize = groups.iter().map(|g| g.files.len()).sum();
    let mut out = DriveCleaned::default();
    let mut by_kind = BTreeMap::<&'static str, u64>::new();
    let mut attempted = 0usize;

    for group in groups {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut group_freed = 0u64;
        let mut group_removed = 0u64;
        let mut group_failed = 0u64;
        let mut first_err: Option<String> = None;

        for file in &group.files {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            match delete_file(file, &guard, out.failed.is_empty()) {
                Ok(size) => {
                    group_removed += 1;
                    group_freed = group_freed.saturating_add(size);
                }
                Err(why) => {
                    group_failed += 1;
                    if first_err.is_none() {
                        first_err = Some(why.clone());
                    }
                    if out.failed.len() < 50 {
                        out.failed.push((file.path.clone(), why));
                    }
                }
            }
            attempted += 1;
            if total > 0 && attempted.is_multiple_of(128) {
                progress(attempted as f32 / total as f32, &group.folder);
            }
        }

        out.freed = out.freed.saturating_add(group_freed);
        out.removed += group_removed;
        if group_freed > 0 {
            let entry = by_kind.entry(group.kind_label).or_insert(0);
            *entry = entry.saturating_add(group_freed);
        }
        out.items.push(DriveCleanedItem {
            name: group.folder.display().to_string(),
            kind_label: group.kind_label,
            freed: group_freed,
            removed: group_removed,
            failed: group_failed,
            note: first_err,
        });
    }

    out.unreached = total.saturating_sub(attempted) as u64;
    out.by_kind = by_kind
        .into_iter()
        .map(|(label, bytes)| (format!("All drives – {label}"), bytes))
        .collect();
    out
}

pub(crate) fn verified_bytes(group: &Group) -> u64 {
    group
        .files
        .iter()
        .map(|file| file.bytes)
        .fold(0u64, u64::saturating_add)
}

pub(crate) fn row(id: String, group: &Group, selected: bool, available: bool) -> RowView {
    let in_preview = group.selectable();
    let reason = group.review.as_ref().map(|r| r.summary.clone())
        .or_else(|| group.kind.review_only().map(str::to_string)).or_else(|| {
        (!in_preview).then(|| {
            if group.limited_bytes.is_some() {
                "Verification limit reached. These files were counted but cannot be selected.".into()
            } else if group.system_area {
                "Protected system location. Review this folder in Explorer.".into()
            } else if group.unverified > 0 {
                "Xiox could not verify these files during the scan. Review this folder in Explorer."
                    .into()
            } else {
                "Review this folder in Explorer. Selection requires a recognized file type or cache format."
                    .into()
            }
        })
    });
    let summary = format!(
        "{} of {} verified for removal",
        fmt_count(group.files.len() as u64),
        plural(group.count, "file", "files"),
    );
    let mut detail = vec![
        ("folder".into(), group.folder.display().to_string()),
        ("type".into(), group.kind.label().into()),
        ("files".into(), summary),
        (
            "size".into(),
            if in_preview && verified_bytes(group) != group.bytes {
                format!(
                    "{} ({} verified)",
                    fmt_size(group.bytes),
                    fmt_size(verified_bytes(group))
                )
            } else {
                fmt_size(group.bytes)
            },
        ),
        (
            "mode".into(),
            if in_preview {
                "permanently".into()
            } else {
                "review only".into()
            },
        ),
        ("automatic cleaning".into(), "Manual only".into()),
    ];
    let mut lines = group
        .files
        .iter()
        .take(30)
        .map(|file| file.path.display().to_string())
        .collect::<Vec<_>>();
    if let Some(review) = &group.review {
        detail.push(("DiskSage".into(), review.summary.clone()));
        detail.push(("examples".into(), format!("{} of {} matches", review.examples.len(), group.count)));
        lines.clone_from(&review.examples);
    }
    if group.files.len() > lines.len() {
        detail.push((
            "preview".into(),
            format!(
                "First {} of {}",
                fmt_count(lines.len() as u64),
                plural(group.files.len(), "file", "files"),
            ),
        ));
    }
    RowView {
        id,
        kind: RowKind::Item,
        parent: None,
        check: if !in_preview {
            Check::None
        } else if selected {
            Check::On
        } else {
            Check::Off
        },
        enabled: available && in_preview,
        explorable: false,
        expanded: None,
        storage_page: false,
        icon: None,
        name: group.folder.display().to_string(),
        sub: Some(if in_preview && group.files.len() as u64 != group.count {
            format!("{} · {} of {} removable", group.kind.label(), fmt_count(group.files.len() as u64), fmt_count(group.count))
        } else {
            group.kind.label().into()
        }),
        level: in_preview.then_some(LevelView::Caution),
        cells: vec![fmt_count(group.count)],
        bytes: Some(group.bytes),
        size_text: None,
        muted: !in_preview,
        why: reason,
        detail,
        lines,
    }
}

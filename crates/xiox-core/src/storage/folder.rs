//! One level of Storage navigation. An NTFS snapshot supplies subtree totals when available.

use super::{is_safe_local_path, share_text, UNSAFE_PATH};
use crate::sys;
use crate::view::{blank_row, RowKind, RowView};
use std::cmp::Ordering as SortOrder;
use std::fs::{self, DirEntry, Metadata};
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
use xiox_disktree::DiskIndex;
use xiox_model::{DirIndex, SizeInfo};

pub(super) const MAX_FILES: usize = 250;
const MAX_MEASURED_ENTRIES: usize = 2_000_000;
const MEASUREMENT_TIME: Duration = Duration::from_secs(30);

pub struct FolderContents {
    pub(super) path: PathBuf,
    entries: Vec<Entry>,
    pub(super) total: u64,
    pub(super) partial: bool,
    pub(super) omitted: usize,
}

struct Entry {
    path: PathBuf,
    name: String,
    is_dir: bool,
    size: SizeInfo,
    partial: bool,
}

impl Entry {
    fn id(&self) -> String {
        format!("entry:{}", self.path.display())
    }

    fn row(&self, share: u64) -> RowView {
        let bytes = self.size.logical_bytes;
        let size = sys::fmt_size(bytes);
        let size_text = self.partial.then(|| {
            if self.size.file_count == 0 {
                "Unmeasured".into()
            } else {
                format!("≥ {size}")
            }
        });
        RowView {
            name: self.name.clone(),
            sub: Some(if self.is_dir { "Folder" } else { "File" }.into()),
            explorable: self.is_dir && is_safe_local_path(&self.path),
            cells: vec![
                if self.partial {
                    "—".into()
                } else {
                    sys::fmt_count(self.size.file_count)
                },
                share_text(bytes, share),
            ],
            bytes: Some(bytes),
            detail: vec![
                ("path".into(), self.path.display().to_string()),
                ("size".into(), size_text.clone().unwrap_or(size)),
            ],
            size_text,
            ..blank_row(self.id(), RowKind::Item)
        }
    }

    fn by_size(a: &Self, b: &Self) -> SortOrder {
        b.size
            .logical_bytes
            .cmp(&a.size.logical_bytes)
            .then_with(|| a.name.cmp(&b.name))
    }
}

impl FolderContents {
    pub(super) fn rows(&self) -> Vec<RowView> {
        let denominator = if self.partial { 0 } else { self.total };
        self.entries.iter().map(|e| e.row(denominator)).collect()
    }

    pub(super) fn entry(&self, id: &str) -> Option<(&Path, bool)> {
        let path = id.strip_prefix("entry:")?;
        self.entries
            .iter()
            .find(|e| e.path.to_str() == Some(path))
            .map(|e| (e.path.as_path(), e.is_dir))
    }

    pub(super) fn describe(&self, row: &mut RowView) {
        let label = if self.partial {
            "Partial measurement"
        } else if self.entries.is_empty() {
            "Empty folder"
        } else if self.omitted > 0 {
            "Largest files shown"
        } else {
            return;
        };
        row.sub = Some(label.into());
        if self.omitted > 0 {
            row.lines.push(format!(
                "{} more files are included in the total.",
                sys::fmt_count(self.omitted as u64)
            ));
        }
    }
}

struct Budget<'a> {
    cancel: &'a AtomicBool,
    remaining: usize,
    deadline: Instant,
}

impl Budget<'_> {
    fn take(&mut self) -> bool {
        if self.remaining == 0
            || self.cancel.load(Ordering::Relaxed)
            || Instant::now() >= self.deadline
        {
            return false;
        }
        self.remaining -= 1;
        true
    }
}

fn is_reparse(meta: &Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn real_directory(path: &Path) -> bool {
    is_safe_local_path(path)
        && path
            .ancestors()
            .all(|p| fs::symlink_metadata(p).is_ok_and(|meta| meta.is_dir() && !is_reparse(&meta)))
}

fn ordinary_entry(entry: io::Result<DirEntry>) -> io::Result<Option<(DirEntry, Metadata)>> {
    let entry = entry?;
    let meta = entry.metadata()?;
    Ok((!is_reparse(&meta)).then_some((entry, meta)))
}

fn measure(root: &Path, budget: &mut Budget<'_>) -> (SizeInfo, bool) {
    let mut stack = vec![root.to_path_buf()];
    let mut size = SizeInfo::default();
    let mut partial = false;
    while let Some(dir) = stack.pop() {
        if !budget.take() {
            return (size, true);
        }
        if !fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir() && !is_reparse(&meta)) {
            partial = true;
            continue;
        }
        let Ok(listing) = fs::read_dir(dir) else {
            partial = true;
            continue;
        };
        for item in listing {
            if !budget.take() {
                return (size, true);
            }
            match ordinary_entry(item) {
                Ok(Some((entry, meta))) if meta.is_dir() => stack.push(entry.path()),
                Ok(Some((_, meta))) if meta.is_file() => {
                    size.logical_bytes = size.logical_bytes.saturating_add(meta.len());
                    size.file_count += 1;
                }
                Err(_) => partial = true,
                _ => {}
            }
        }
    }
    (size, partial)
}

pub(super) fn read(
    path: PathBuf,
    index: Option<&DiskIndex>,
    cancel: &AtomicBool,
) -> Result<FolderContents, String> {
    if !real_directory(&path) {
        return Err(UNSAFE_PATH.into());
    }
    let listing = fs::read_dir(&path).map_err(|e| format!("Could not read the folder: {e}"))?;
    let mut budget = Budget {
        cancel,
        remaining: MAX_MEASURED_ENTRIES,
        deadline: Instant::now() + MEASUREMENT_TIME,
    };
    let mut partial = false;
    let mut folders = Vec::new();
    let mut files = Vec::new();
    let mut total = 0u64;
    let mut file_count = 0usize;
    for item in listing {
        if cancel.load(Ordering::Relaxed) {
            partial = true;
            break;
        }
        match ordinary_entry(item) {
            Ok(Some((entry, meta))) => {
                let entry = Entry {
                    path: entry.path(),
                    name: entry.file_name().to_string_lossy().into_owned(),
                    is_dir: meta.is_dir(),
                    size: file_size(&meta),
                    partial: false,
                };
                if entry.is_dir {
                    folders.push(entry);
                } else {
                    total = total.saturating_add(entry.size.logical_bytes);
                    file_count += 1;
                    files.push(entry);
                    if files.len() == 2 * MAX_FILES {
                        files.select_nth_unstable_by(MAX_FILES, Entry::by_size);
                        files.truncate(MAX_FILES);
                    }
                }
            }
            Err(_) => partial = true,
            Ok(None) => {}
        }
    }
    for entry in &mut folders {
        (entry.size, entry.partial) = match index.and_then(|ix| ix.size_of(&entry.path)) {
            Some(size) => (size, false),
            None => measure(&entry.path, &mut budget),
        };
        partial |= entry.partial;
        total = total.saturating_add(entry.size.logical_bytes);
    }
    files.sort_by(Entry::by_size);
    files.truncate(MAX_FILES);
    let omitted = file_count - files.len();
    folders.extend(files);
    folders.sort_by(Entry::by_size);
    Ok(FolderContents {
        path,
        entries: folders,
        total,
        partial,
        omitted,
    })
}

fn file_size(meta: &Metadata) -> SizeInfo {
    if meta.is_file() {
        SizeInfo {
            logical_bytes: meta.len(),
            file_count: 1,
            allocated_bytes: None,
        }
    } else {
        SizeInfo::default()
    }
}

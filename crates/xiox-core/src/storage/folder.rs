//! Paged Storage inspection. Folder totals use the NTFS snapshot or a bounded allocation walk.

use super::{is_safe_local_path, share_text, UNSAFE_PATH};
use crate::sys;
use crate::view::{blank_row, RowKind, RowView};
use std::fs::{self, DirEntry, Metadata, ReadDir};
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
use xiox_cleaner::{file_allocation, FileAllocation};
use xiox_disktree::DiskIndex;
use xiox_model::DirIndex;

pub(super) const PAGE_SIZE: usize = 200;
const MAX_MEASURED_ENTRIES: usize = 2_000_000;
const MEASUREMENT_TIME: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Default)]
struct Usage {
    bytes: u64,
    files: u64,
    partial: bool,
}

impl Usage {
    fn add(&mut self, other: Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.files = self.files.saturating_add(other.files);
        self.partial |= other.partial;
    }

    fn size_text(&self) -> String {
        match (self.partial, self.bytes) {
            (true, 0) => "Unmeasured".into(),
            (true, bytes) => format!("≥ {}", sys::fmt_size(bytes)),
            (false, bytes) => sys::fmt_size(bytes),
        }
    }
}

pub struct FolderContents {
    pub(super) path: PathBuf,
    pub(super) offset: usize,
    entries: Vec<Entry>,
    more: bool,
    usage: Usage,
    listing_partial: bool,
}

struct Entry {
    path: PathBuf,
    name: String,
    is_dir: bool,
    usage: Usage,
    shared: bool,
}

pub(super) fn entry_id(path: &Path) -> String {
    format!("entry:{}", path.display())
}

impl Entry {
    fn row(&self, drive_total: u64) -> RowView {
        let bytes = self.usage.bytes;
        let size = if self.shared {
            "Shared allocation".into()
        } else {
            self.usage.size_text()
        };
        RowView {
            name: self.name.clone(),
            sub: Some(if self.is_dir { "Folder" } else { "File" }.into()),
            explorable: self.is_dir && is_safe_local_path(&self.path),
            cells: vec![
                if self.usage.partial && self.is_dir {
                    "—".into()
                } else {
                    sys::fmt_count(self.usage.files)
                },
                if self.usage.partial {
                    "—".into()
                } else {
                    share_text(bytes, drive_total)
                },
            ],
            bytes: (!self.usage.partial || bytes > 0).then_some(bytes),
            detail: vec![
                ("path".into(), self.path.display().to_string()),
                ("size on disk".into(), size.clone()),
            ],
            size_text: self.usage.partial.then_some(size),
            ..blank_row(entry_id(&self.path), RowKind::Item)
        }
    }
}

impl FolderContents {
    pub(super) fn rows(&self, drive_total: u64) -> Vec<RowView> {
        let mut rows: Vec<_> = self.entries.iter().map(|e| e.row(drive_total)).collect();
        for (offset, name) in self.links() {
            rows.push(RowView {
                name: name.into(),
                storage_page: true,
                ..blank_row(self.page_id(offset), RowKind::Item)
            });
        }
        rows
    }

    fn page_id(&self, offset: usize) -> String {
        format!("page:{offset}:{}", self.path.display())
    }

    fn links(&self) -> impl Iterator<Item = (usize, &'static str)> {
        [
            (self.offset > 0).then(|| (self.offset.saturating_sub(PAGE_SIZE), "Previous entries")),
            self.more.then(|| (self.offset + PAGE_SIZE, "Next entries")),
        ]
        .into_iter()
        .flatten()
    }

    pub(super) fn page_offset(&self, id: &str) -> Option<usize> {
        self.links()
            .find_map(|(offset, _)| (self.page_id(offset) == id).then_some(offset))
    }

    pub(super) fn entry(&self, id: &str) -> Option<(&Path, bool)> {
        let path = id.strip_prefix("entry:")?;
        self.entries
            .iter()
            .find(|e| e.path.to_str() == Some(path))
            .map(|e| (e.path.as_path(), e.is_dir))
    }

    pub(super) fn directories(&self) -> impl Iterator<Item = &Path> {
        self.entries
            .iter()
            .filter(|e| e.is_dir)
            .map(|e| e.path.as_path())
    }

    pub(super) fn size_text(&self) -> String {
        self.usage.size_text()
    }

    pub(super) fn empty(&self) -> bool {
        self.entries.is_empty() && self.offset == 0 && !self.more
    }

    pub(super) fn has_partial_measurements(&self) -> bool {
        self.listing_partial || self.usage.partial || self.entries.iter().any(|e| e.usage.partial)
    }

    pub(super) fn page_label(&self) -> Option<String> {
        (self.offset > 0 || self.more).then(|| {
            format!(
                "Page {} · sort applies to this page",
                self.offset / PAGE_SIZE + 1
            )
        })
    }

    pub(super) fn describe(&self, row: &mut RowView) {
        row.sub = self.page_label().or_else(|| {
            if self.has_partial_measurements() {
                Some("Partial measurement".into())
            } else if self.empty() {
                Some("No local entries".into())
            } else {
                row.sub.take()
            }
        });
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

fn file_usage(path: &Path, metadata: &Metadata) -> (Usage, bool) {
    let allocation = file_allocation(path, metadata.file_attributes());
    let usage = match allocation {
        FileAllocation::Unique(bytes) => Usage {
            bytes,
            files: 1,
            partial: false,
        },
        FileAllocation::Shared | FileAllocation::Unavailable => Usage {
            files: 1,
            partial: true,
            ..Usage::default()
        },
    };
    (usage, matches!(allocation, FileAllocation::Shared))
}

fn list(path: &Path) -> io::Result<ReadDir> {
    if !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !is_reparse(&meta)) {
        return Err(io::Error::other("Directory is unavailable"));
    }
    fs::read_dir(path)
}

fn measure(root: &Path, budget: &mut Budget<'_>) -> Usage {
    let Ok(listing) = list(root) else {
        return Usage {
            partial: true,
            ..Usage::default()
        };
    };
    let mut stack = vec![listing];
    let mut usage = Usage::default();
    while let Some(listing) = stack.last_mut() {
        let Some(item) = listing.next() else {
            stack.pop();
            continue;
        };
        if !budget.take() {
            usage.partial = true;
            break;
        }
        match ordinary_entry(item) {
            Ok(Some((entry, meta))) if meta.is_dir() => match list(&entry.path()) {
                Ok(listing) => stack.push(listing),
                Err(_) => usage.partial = true,
            },
            Ok(Some((entry, meta))) if meta.is_file() => {
                usage.add(file_usage(&entry.path(), &meta).0)
            }
            Err(_) => usage.partial = true,
            _ => {}
        }
    }
    usage
}

fn indexed_usage(index: Option<&DiskIndex>, path: &Path) -> Option<Usage> {
    let size = index?.size_of(path)?;
    Some(Usage {
        bytes: size.allocated_bytes?,
        files: size.file_count,
        partial: false,
    })
}

pub(super) fn read(
    path: PathBuf,
    offset: usize,
    index: Option<&DiskIndex>,
    cancel: &AtomicBool,
) -> Result<FolderContents, String> {
    if !real_directory(&path) {
        return Err(UNSAFE_PATH.into());
    }
    let listing = fs::read_dir(&path).map_err(|e| format!("Could not read the folder ({e})"))?;
    let mut budget = Budget {
        cancel,
        remaining: MAX_MEASURED_ENTRIES,
        deadline: Instant::now() + MEASUREMENT_TIME,
    };
    let mut entries = Vec::new();
    let mut more = false;
    let mut listing_partial = false;
    let mut page_found = offset == 0;
    for (at, item) in listing.enumerate() {
        if cancel.load(Ordering::Relaxed) {
            listing_partial = true;
            break;
        }
        if at < offset {
            continue;
        }
        page_found = true;
        if at - offset == PAGE_SIZE {
            more = true;
            break;
        }
        let (entry, meta) = match ordinary_entry(item) {
            Ok(Some(entry)) => entry,
            Ok(None) => continue,
            Err(_) => {
                listing_partial = true;
                continue;
            }
        };
        let path = entry.path();
        let is_dir = meta.is_dir();
        let (usage, shared) = if is_dir {
            (
                indexed_usage(index, &path).unwrap_or_else(|| measure(&path, &mut budget)),
                false,
            )
        } else {
            file_usage(&path, &meta)
        };
        entries.push(Entry {
            path,
            name: entry.file_name().to_string_lossy().into_owned(),
            is_dir,
            usage,
            shared,
        });
    }
    if !page_found && !listing_partial {
        return read(path, 0, index, cancel);
    }
    entries.sort_by(|a, b| {
        b.usage
            .bytes
            .cmp(&a.usage.bytes)
            .then_with(|| a.name.cmp(&b.name))
    });
    let usage = indexed_usage(index, &path).unwrap_or_else(|| {
        let mut subtotal = Usage {
            partial: listing_partial || offset > 0 || more,
            ..Usage::default()
        };
        for entry in &entries {
            subtotal.add(entry.usage);
        }
        subtotal
    });
    Ok(FolderContents {
        path,
        offset,
        entries,
        more,
        usage,
        listing_partial,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use xiox_disktree::Node;

    #[test]
    fn indexed_folders_use_physical_allocation_in_rows_and_shares() {
        let index = DiskIndex::from_nodes(
            r"C:\",
            vec![
                Node {
                    is_dir: true,
                    ..Default::default()
                },
                Node {
                    is_dir: true,
                    name: Some("Cache".into()),
                    ..Default::default()
                },
                Node {
                    parent: 1,
                    size: 64 * 1024,
                    alloc: 4096,
                    ..Default::default()
                },
            ],
        );
        let path = PathBuf::from(r"C:\Cache");
        let row = Entry {
            usage: indexed_usage(Some(&index), &path).unwrap(),
            path,
            name: "Cache".into(),
            is_dir: true,
            shared: false,
        }
        .row(40_960);
        assert_eq!(row.bytes, Some(4096));
        assert_eq!(row.cells, ["1", "10%"]);
    }

    #[test]
    fn sparse_file_rows_report_allocated_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let root = xiox_model::normalize_path(temp.path());
        let path = root.join("sparse.vhdx");
        let mut file = fs::File::create(path).unwrap();
        let mut returned = 0;
        // SAFETY: the file handle is live and SET_SPARSE accepts empty input and output buffers.
        let marked = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_SET_SPARSE,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(marked, 0, "test requires an NTFS temporary directory");
        let length = 64 * 1024 * 1024;
        file.set_len(length).unwrap();
        file.seek(SeekFrom::Start(1 << 20)).unwrap();
        file.write_all(&[1; 4096]).unwrap();
        file.sync_all().unwrap();
        drop(file);
        let contents = read(root, 0, None, &AtomicBool::new(false)).unwrap();
        let rows = contents.rows(4 * length);
        let bytes = rows[0].bytes.unwrap();
        assert!(
            bytes >= 4096 && bytes < length,
            "reported {bytes} bytes for a sparse {length}-byte file"
        );
    }
}

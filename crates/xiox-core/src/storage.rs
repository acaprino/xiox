//! Read-only Storage inspector: shows where disk space goes on every fixed drive (top folder tree
//! from the NTFS MFT or a bounded filesystem walk) and flags large non-cache space hogs
//! (`pagefile.sys`, `hiberfil.sys`, `Downloads`, `System Volume Information`, large `.vhdx` virtual
//! disks, and duplicate numbered install folders in `Program Files`).
//!
//! Nothing here ever deletes or modifies files or system settings. The only actions are safe
//! read-only navigation and handoffs to Explorer and Developers.

mod folder;

use crate::dev::{BUSY, NOTHING_TO_CANCEL};
use crate::notify::{Outbox, SectionId, SharedNotifier};
use crate::sys;
use crate::view::*;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Instant;
use xiox_cleaner::{file_allocation, FileAllocation};
use xiox_disktree::{DiskIndex, TreeDir};
use xiox_model::{path_key, DirIndex, SizeInfo};

/// Target id of the Highlights view in the sidebar.
pub const HIGHLIGHTS_TARGET: &str = "highlights";
/// Minimum folder or root-file size included in the per-drive breakdown (50 MB).
pub const MIN_TREE_BYTES: u64 = 50 * 1024 * 1024;
/// The overview measures the root rows. Deeper levels are loaded as branches open.
pub const MAX_TREE_DEPTH: usize = 1;
/// Maximum children kept per parent folder in the per-drive breakdown.
pub const MAX_TREE_CHILDREN: usize = 25;
/// Minimum size to highlight `Downloads` (500 MB).
const MIN_DOWNLOADS_HIGHLIGHT: u64 = 500 * 1024 * 1024;
/// Minimum size to highlight `System Volume Information` (1 GB).
const MIN_SVI_HIGHLIGHT: u64 = 1024 * 1024 * 1024;
/// Minimum size to highlight a `.vhdx` file (500 MB).
const MIN_VHDX_HIGHLIGHT: u64 = 500 * 1024 * 1024;
/// Minimum size to highlight a duplicate numbered folder in `Program Files` (100 MB).
const MIN_DUP_HIGHLIGHT: u64 = 100 * 1024 * 1024;
/// Minimum size to highlight an automatic `pagefile.sys` (8 GB).
const MIN_AUTO_PAGEFILE_HIGHLIGHT: u64 = 8 * 1024 * 1024 * 1024;
/// Minimum size to highlight `hiberfil.sys` (512 MB).
const MIN_HIBERFIL_HIGHLIGHT: u64 = 512 * 1024 * 1024;
/// Entry budget per drive for the non-admin walk fallback.
const MAX_WALK_ENTRIES: usize = 350_000;
/// Recursion depth limit for the non-admin walk fallback.
const MAX_WALK_DEPTH: usize = 8;

pub const UNKNOWN_TARGET: &str = "That storage view does not exist.";
pub const NO_SCAN: &str = "Analyze first to inspect drives and highlights.";
pub const UNKNOWN_ROW: &str = "Select an item in the list first.";
pub const FOLDER_ONLY: &str = "Only folders can be added to Developers.";
pub const UNSAFE_PATH: &str = "That path cannot be opened safely.";
pub const JOB_DIED: &str = "The storage scan stopped unexpectedly. Press “Analyze” to try again.";

/// Paging file configuration parsed from `HKLM\...\Memory Management\PagingFiles`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PagingMode {
    Automatic,
    Fixed { path: String, min_mb: u64, max_mb: u64 },
}

/// A large file sitting directly in a drive root (e.g. `C:\pagefile.sys`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootFile {
    pub name: String,
    pub path: PathBuf,
    pub allocation: FileAllocation,
    pub logical_bytes: u64,
}

impl RootFile {
    fn overview_bytes(&self) -> u64 {
        self.allocation.unique_bytes().unwrap_or(self.logical_bytes)
    }
}

/// Space breakdown of one fixed drive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveInfo {
    pub letter: char,
    pub label: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
    pub backend: String,
    pub tree: Vec<TreeDir>,
    pub partial_folders: HashSet<PathBuf>,
    pub root_files: Vec<RootFile>,
    pub warnings: Vec<String>,
}

/// One diagnostic highlight (a space hog outside automated cache cleanup).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Highlight {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub bytes: Option<u64>,
    pub size_text: Option<String>,
    pub summary: String,
    pub guidance: Vec<String>,
    pub detail: Vec<(String, String)>,
}

/// Result of one Storage scan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageScan {
    pub drives: Vec<DriveInfo>,
    pub highlights: Vec<Highlight>,
    pub warnings: Vec<String>,
    pub elapsed_ms: u64,
    pub used_mft: bool,
    pub cancelled: bool,
}

/// Messages sent from the background Storage scan thread.
pub enum StorageMsg {
    Step(String, f32),
    Scanned(StorageScan, Option<Arc<DiskIndex>>, Browsing),
    Explored(FolderDestination, Result<FolderTree, String>),
    Restored(BranchPages),
}

pub enum FolderDestination {
    View,
    ReplaceView,
    Branch(String),
}

type Page = Arc<folder::FolderContents>;
type BranchPages = HashMap<String, Page>;

pub struct FolderTree {
    root: Page,
    descendants: BranchPages,
}

#[derive(Default)]
pub struct Browsing {
    folders: Vec<Page>,
    branches: BranchPages,
}

type ScanStorage = fn(bool, &Arc<AtomicBool>, &Outbox<StorageMsg>) -> (StorageScan, Option<Arc<DiskIndex>>);

/// Worker seams so unit tests can substitute the disk scanner and Explorer.
#[derive(Clone, Copy)]
pub struct StorageWorkers {
    pub scan: ScanStorage,
    pub open: fn(&Path, bool) -> Result<(), String>,
}

impl StorageWorkers {
    pub const REAL: StorageWorkers = StorageWorkers { scan: real_scan, open: real_open_in_explorer };
}

pub struct StorageState {
    target: String,
    pub(crate) scan: Option<StorageScan>,
    index: Option<Arc<DiskIndex>>,
    browsing: Browsing,
    expanded: HashMap<String, usize>,
    refresh_queued: bool,
    stale: bool,
    job: Option<Receiver<StorageMsg>>,
    cancel: Option<Arc<AtomicBool>>,
    text: String,
    progress: f32,
    error: Option<String>,
    notice: Option<(Tone, String)>,
    workers: StorageWorkers,
}

impl Default for StorageState {
    fn default() -> Self {
        Self::new()
    }
}

impl StorageState {
    pub fn new() -> Self {
        StorageState {
            target: HIGHLIGHTS_TARGET.into(),
            scan: None,
            index: None,
            browsing: Browsing::default(),
            expanded: HashMap::new(),
            refresh_queued: false,
            stale: false,
            job: None,
            cancel: None,
            text: String::new(),
            progress: 0.0,
            error: None,
            notice: None,
            workers: StorageWorkers::REAL,
        }
    }

    pub fn with_workers(mut self, workers: StorageWorkers) -> Self {
        self.workers = workers;
        self
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn cancelling(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| c.load(Ordering::SeqCst))
    }

    fn install_scan(
        &mut self,
        scan: StorageScan,
        index: Option<Arc<DiskIndex>>,
        browsing: Browsing,
    ) {
        self.notice = None;
        self.error = None;
        let valid_target = self.target == HIGHLIGHTS_TARGET
            || scan.drives.iter().any(|d| drive_target(d.letter) == self.target);
        if !valid_target {
            self.target = HIGHLIGHTS_TARGET.into();
        }
        self.scan = Some(scan);
        self.index = index;
        self.browsing = browsing;
    }

    #[cfg(test)]
    pub(crate) fn set_scan(&mut self, scan: StorageScan, index: Option<Arc<DiskIndex>>) {
        self.install_scan(scan, index, Browsing::default());
    }

    pub(crate) fn invalidate(&mut self) {
        if self.scan.is_none() && !self.busy() {
            return;
        }
        self.stale = true;
        self.refresh_queued = true;
    }

    pub(crate) fn refresh_if_stale(&mut self, notifier: SharedNotifier, admin: bool) {
        if self.refresh_queued && !self.busy() {
            if let Err(reason) = self.analyze(notifier, admin) {
                self.error = Some(reason);
            }
        }
    }

    pub fn set_notice(&mut self, tone: Tone, text: String) {
        self.notice = Some((tone, text));
    }

    pub fn poll(&mut self) {
        let Some(rx) = &self.job else { return };
        let mut msgs = Vec::new();
        let mut gone = false;
        loop {
            match rx.try_recv() {
                Ok(m) => msgs.push(m),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
            }
        }
        let mut done = false;
        for m in msgs {
            match m {
                StorageMsg::Step(t, p) => {
                    self.text = t;
                    self.progress = p;
                }
                StorageMsg::Scanned(scan, index, browsing) => {
                    if scan.cancelled && self.scan.is_some() {
                        self.set_notice(
                            Tone::Warn,
                            "Analysis cancelled. Showing the previous Storage analysis.".into(),
                        );
                    } else {
                        self.install_scan(scan, index, browsing);
                        self.stale = self.refresh_queued;
                    }
                    done = true;
                }
                StorageMsg::Explored(destination, result) => {
                    if self.cancelling() {
                        self.set_notice(Tone::Warn, "Folder inspection cancelled.".into());
                    } else {
                        match result {
                            Ok(tree) => self.show_folder(destination, tree),
                            Err(reason) => self.error = Some(reason),
                        }
                    }
                    done = true;
                }
                StorageMsg::Restored(branches) => {
                    if !self.cancelling() {
                        self.browsing.branches = branches;
                    }
                    done = true;
                }
            }
        }
        if gone && !done {
            self.error = Some(JOB_DIED.into());
            done = true;
        }
        if done {
            self.job = None;
            self.cancel = None;
        }
    }

    // ---------- intents ----------

    pub fn select(&mut self, target: &str) -> Result<(), String> {
        if self.busy() {
            return Err(BUSY.into());
        }
        if target == HIGHLIGHTS_TARGET {
            self.target = HIGHLIGHTS_TARGET.into();
            self.notice = None;
            self.browsing = Browsing::default();
            return Ok(());
        }
        let known = self.scan.as_ref().is_some_and(|s| s.drives.iter().any(|d| drive_target(d.letter) == target));
        if !known {
            return Err(UNKNOWN_TARGET.into());
        }
        self.target = target.to_string();
        self.notice = None;
        self.browsing = Browsing::default();
        Ok(())
    }

    pub fn analyze(&mut self, notifier: SharedNotifier, admin: bool) -> Result<(), String> {
        let scan = self.workers.scan;
        let locations: Vec<_> = self
            .browsing
            .folders
            .iter()
            .map(|page| (page.path.clone(), page.offset))
            .collect();
        let expanded = self.expanded.clone();
        let target = self.target.clone();
        let label = if self.stale {
            "Refreshing storage after Cleanup…"
        } else {
            "Inspecting drives…"
        };
        self.start_job(notifier, label.into(), move |cancel, out| {
            let (scan, index) = scan(admin, &cancel, &out);
            let browsing = restore_browsing(
                locations,
                &target,
                &scan,
                &expanded,
                index.as_deref(),
                &cancel,
            );
            out.send(StorageMsg::Scanned(scan, index, browsing));
        })?;
        self.index = None;
        self.refresh_queued = false;
        Ok(())
    }

    fn start_job(
        &mut self,
        notifier: SharedNotifier,
        text: String,
        work: impl FnOnce(Arc<AtomicBool>, Outbox<StorageMsg>) + Send + 'static,
    ) -> Result<(), String> {
        if self.busy() {
            return Err(BUSY.into());
        }
        self.error = None;
        self.notice = None;
        self.text = text;
        self.progress = 0.0;
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        self.job = Some(rx);
        self.cancel = Some(cancel.clone());
        std::thread::spawn(move || work(cancel, Outbox::new(tx, notifier, SectionId::Storage)));
        Ok(())
    }

    pub(crate) fn explore(&mut self, row: &str, notifier: SharedNotifier) -> Result<(), String> {
        let path = self.resolve_folder_for_dev(row)?;
        let offset = self
            .browsing
            .branches
            .get(row)
            .map_or(0, |page| page.offset);
        self.inspect_folder(path, offset, notifier, FolderDestination::View)
    }

    pub(crate) fn browse_drive(&mut self, notifier: SharedNotifier) -> Result<(), String> {
        let drive = self
            .current_drive()
            .ok_or_else(|| UNKNOWN_TARGET.to_string())?;
        self.inspect_folder(
            drive_root(drive.letter),
            0,
            notifier,
            FolderDestination::View,
        )
    }

    pub(crate) fn set_expanded(
        &mut self,
        row: &str,
        open: bool,
        notifier: SharedNotifier,
    ) -> Result<(), String> {
        if self.busy() {
            return Err(BUSY.into());
        }
        if self.browsing.folders.is_empty() && self.current_drive().is_none() {
            return Err(UNKNOWN_ROW.into());
        }
        if self.browsing.branches.contains_key(row) == open {
            return Ok(());
        }
        let path = self.resolve_folder_for_dev(row)?;
        if open {
            let offset = self.expanded.get(row).copied().unwrap_or_default();
            self.inspect_folder(
                path,
                offset,
                notifier,
                FolderDestination::Branch(row.to_owned()),
            )?;
        } else {
            self.expanded.remove(row);
            self.evict_branch(&path);
        }
        Ok(())
    }

    fn evict_branch(&mut self, path: &Path) {
        self.browsing
            .branches
            .retain(|_, page| !page.path.starts_with(path));
    }

    pub(crate) fn turn_page(&mut self, row: &str, notifier: SharedNotifier) -> Result<(), String> {
        if let Some((path, offset)) = self.browsing.folders.last().and_then(|page| {
            page.page_offset(row)
                .map(|offset| (page.path.clone(), offset))
        }) {
            return self.inspect_folder(path, offset, notifier, FolderDestination::ReplaceView);
        }
        let (id, path, offset) = self
            .browsing
            .branches
            .iter()
            .find_map(|(id, page)| {
                page.page_offset(row)
                    .map(|offset| (id.clone(), page.path.clone(), offset))
            })
            .ok_or_else(|| UNKNOWN_ROW.to_string())?;
        self.inspect_folder(path, offset, notifier, FolderDestination::Branch(id))
    }

    fn show_folder(&mut self, destination: FolderDestination, tree: FolderTree) {
        let FolderTree { root, descendants } = tree;
        match destination {
            FolderDestination::View => {
                self.browsing.folders.push(root);
                self.browsing.branches.clear();
            }
            FolderDestination::ReplaceView => {
                if let Some(page) = self.browsing.folders.last_mut() {
                    *page = root;
                }
                self.browsing.branches.clear();
            }
            FolderDestination::Branch(row) => {
                self.evict_branch(&root.path);
                self.expanded.insert(row.clone(), root.offset);
                self.browsing.branches.insert(row, root);
            }
        }
        self.browsing.branches.extend(descendants);
    }

    fn inspect_folder(
        &mut self,
        path: PathBuf,
        offset: usize,
        notifier: SharedNotifier,
        destination: FolderDestination,
    ) -> Result<(), String> {
        let index = self.cached_index();
        let expanded = self.expanded.clone();
        self.start_job(
            notifier,
            format!("Measuring {}…", path.display()),
            move |cancel, out| {
                let result = folder::read(path, offset, index.as_deref(), &cancel).map(|page| {
                    let descendants = read_open_branches(
                        page.directories(),
                        &expanded,
                        index.as_deref(),
                        &cancel,
                    );
                    FolderTree {
                        root: Arc::new(page),
                        descendants,
                    }
                });
                out.send(StorageMsg::Explored(destination, result));
            },
        )
    }

    fn cached_index(&self) -> Option<Arc<DiskIndex>> {
        if self.stale {
            None
        } else {
            self.index.clone()
        }
    }

    pub(crate) fn up(&mut self, notifier: SharedNotifier) -> Result<(), String> {
        if self.busy() {
            return Err(BUSY.into());
        }
        self.browsing
            .folders
            .pop()
            .ok_or_else(|| UNKNOWN_TARGET.to_string())?;
        self.error = None;
        self.notice = None;
        self.browsing.branches.clear();
        let paths = browsing_roots(&self.browsing.folders, self.current_drive())
            .filter(|path| self.expanded.contains_key(&folder::entry_id(path)))
            .map(Path::to_path_buf)
            .collect::<Vec<_>>();
        if paths.is_empty() {
            return Ok(());
        }
        let index = self.cached_index();
        let expanded = self.expanded.clone();
        self.start_job(
            notifier,
            "Restoring expanded folders…".into(),
            move |cancel, out| {
                out.send(StorageMsg::Restored(read_open_branches(
                    paths.iter().map(PathBuf::as_path),
                    &expanded,
                    index.as_deref(),
                    &cancel,
                )));
            },
        )
    }

    pub(crate) fn folder_path(&self) -> Option<&Path> {
        self.browsing.folders.last().map(|f| f.path.as_path())
    }

    pub fn cancel_job(&mut self) -> Result<(), String> {
        let Some(cancel) = &self.cancel else {
            return Err(NOTHING_TO_CANCEL.into());
        };
        cancel.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Resolves a row id from the current scan to `(path, is_dir)`.
    pub fn row_target(&self, row: &str) -> Result<(PathBuf, bool), String> {
        let current = self
            .browsing
            .folders
            .last()
            .and_then(|folder| folder.entry(row));
        if let Some((path, is_dir)) = current.or_else(|| {
            self.browsing
                .branches
                .values()
                .find_map(|page| page.entry(row))
        }) {
            return Ok((path.to_path_buf(), is_dir));
        }
        if !self.browsing.folders.is_empty() {
            return Err(UNKNOWN_ROW.into());
        }
        let scan = self.scan.as_ref().ok_or_else(|| NO_SCAN.to_string())?;
        if let Some(h) = scan.highlights.iter().find(|h| h.id == row) {
            return Ok((h.path.clone(), h.is_dir));
        }
        for d in &scan.drives {
            for (i, rf) in d.root_files.iter().enumerate() {
                if root_file_id(d.letter, i) == row {
                    return Ok((rf.path.clone(), false));
                }
            }
            for dir in &d.tree {
                if folder::entry_id(&dir.path) == row {
                    return Ok((dir.path.clone(), true));
                }
            }
        }
        Err(UNKNOWN_ROW.into())
    }

    pub fn open_folder(&mut self, row: &str) -> Result<(), String> {
        if self.busy() {
            return Err(BUSY.into());
        }
        let (path, is_dir) = self.row_target(row)?;
        if !is_safe_local_path(&path) {
            return Err(UNSAFE_PATH.into());
        }
        (self.workers.open)(&path, !is_dir)?;
        Ok(())
    }

    pub fn resolve_folder_for_dev(&self, row: &str) -> Result<PathBuf, String> {
        if self.busy() {
            return Err(BUSY.into());
        }
        let (path, is_dir) = self.row_target(row)?;
        if !is_dir {
            return Err(FOLDER_ONLY.into());
        }
        if !is_safe_local_path(&path) {
            return Err(UNSAFE_PATH.into());
        }
        Ok(path)
    }

    // ---------- view ----------

    pub fn view(&self, _admin: bool) -> SectionView {
        let rows = self.rows();
        let has_rows = !rows.is_empty();
        let has_targets = rows.iter().any(|row| !row.storage_page);
        SectionView {
            section: SectionId::Storage,
            rev: 0,
            job: self.job_view(),
            status: self.status_view(),
            nav: self.nav_view(),
            options: Vec::new(),
            title: self.title(),
            subtitle: self.subtitle(),
            columns: self.columns(),
            bulk: false,
            empty: self.empty_view(!has_rows),
            rows,
            notices: self.notices_view(),
            warnings: self.warnings_view(),
            actions: self.actions_view(has_targets),
            search: None,
            drive: None,
            drives: Vec::new(),
            share_of: self.share_of(),
            dialog: None,
            report: None,
            footer: self.footer(),
        }
    }

    /// The size the `Share of drive` of the list is of: the drive's, for a drive or a folder in it. None for the highlights,
    /// which say no share. A drive walked folder by folder has it too: its sizes are lower bounds, and so is a share of the
    /// drive, where a share of the rows alone would say too much.
    fn share_of(&self) -> Option<u64> {
        let total = match self.browsing.folders.last() {
            Some(folder) => self.capacity(&folder.path),
            None => self.current_drive()?.total_bytes,
        };
        (total > 0).then_some(total)
    }

    fn current_drive(&self) -> Option<&DriveInfo> {
        let scan = self.scan.as_ref()?;
        scan.drives.iter().find(|d| drive_target(d.letter) == self.target)
    }

    fn title(&self) -> String {
        if let Some(path) = self.folder_path() {
            return path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned();
        }
        match self.current_drive() {
            Some(d) => format!("Drive {}:", d.letter),
            None => "Highlights".into(),
        }
    }

    fn subtitle(&self) -> String {
        if let Some(folder) = self.browsing.folders.last() {
            return format!("{} · {} on disk", folder.path.display(), folder.size_text());
        }
        let Some(scan) = &self.scan else {
            return String::new();
        };
        if let Some(d) = self.current_drive() {
            format!(
                "{} used of {} · {} free · read-only",
                sys::fmt_size(d.used_bytes),
                sys::fmt_size(d.total_bytes),
                sys::fmt_size(d.free_bytes)
            )
        } else {
            let count = sys::plural(scan.highlights.len(), "item", "items");
            format!("{count} outside cache cleanup · read-only")
        }
    }

    fn columns(&self) -> Vec<ColumnView> {
        let col = |title: &str, kind| ColumnView { title: title.into(), kind };
        if self.target == HIGHLIGHTS_TARGET && self.browsing.folders.is_empty() {
            vec![col("Location", ColumnKind::Name), col("Kind", ColumnKind::Cell), col("Size", ColumnKind::Size)]
        } else {
            vec![
                col("Folder · file", ColumnKind::Name),
                col("Files", ColumnKind::Count),
                col("Share of drive", ColumnKind::Cell),
                col("Size on disk", ColumnKind::Size),
            ]
        }
    }

    fn job_view(&self) -> Option<JobView> {
        if !self.busy() {
            return None;
        }
        let label = if self.cancelling() {
            "Cancelling…".into()
        } else if self.text.is_empty() {
            "Inspecting drives…".into()
        } else {
            self.text.clone()
        };
        Some(JobView { label, fraction: self.progress, detail: None })
    }

    fn status_view(&self) -> StatusView {
        if self.busy() {
            let badge = if self.cancelling() { "Cancelling" } else { "Analyzing" };
            return StatusView { badge: badge.into(), text: String::new() };
        }
        let Some(scan) = &self.scan else {
            return StatusView { badge: "Ready".into(), text: "No analysis yet".into() };
        };
        let badge = if scan.cancelled { "Analysis cancelled" } else { "Analysis done" };
        let how = if scan.used_mft { "sizes from the disk MFT" } else { "folders walked normally" };
        let drives = sys::plural(scan.drives.len(), "drive", "drives");
        let highlights = sys::plural(scan.highlights.len(), "highlight", "highlights");
        StatusView {
            badge: badge.into(),
            text: format!("{drives} · {highlights} · {} · {how}", crate::dev::fmt_elapsed(scan.elapsed_ms)),
        }
    }

    fn nav_view(&self) -> Vec<NavItem> {
        let mut nav = vec![NavItem {
            id: HIGHLIGHTS_TARGET.into(),
            name: "Highlights".into(),
            note: self.scan.as_ref().map(|s| sys::plural(s.highlights.len(), "item", "items")),
            bytes: self.scan.as_ref().map(|s| s.highlights.iter().filter_map(|h| h.bytes).sum()),
            active: self.target == HIGHLIGHTS_TARGET,
        }];
        if let Some(scan) = &self.scan {
            for d in &scan.drives {
                let id = drive_target(d.letter);
                nav.push(NavItem {
                    name: drive_label(d.letter, &d.label),
                    note: Some(format!("{} free of {}", sys::fmt_size(d.free_bytes), sys::fmt_size(d.total_bytes))),
                    bytes: Some(d.used_bytes),
                    active: self.target == id,
                    id,
                });
            }
        }
        nav
    }

    fn rows(&self) -> Vec<RowView> {
        if let Some(folder) = self.browsing.folders.last() {
            return self.with_branches(folder.rows(self.capacity(&folder.path)));
        }
        let Some(scan) = &self.scan else {
            return Vec::new();
        };
        if self.target == HIGHLIGHTS_TARGET {
            return scan.highlights.iter().map(highlight_row).collect();
        }
        let Some(drive) = self.current_drive() else {
            return Vec::new();
        };
        self.with_branches(drive_rows(drive))
    }

    fn with_branches(&self, mut pending: Vec<RowView>) -> Vec<RowView> {
        pending.reverse();
        let mut rows = Vec::new();
        while let Some(mut row) = pending.pop() {
            if row.explorable {
                let branch = self.browsing.branches.get(&row.id);
                row.expanded = Some(branch.is_some());
                if let Some(branch) = branch {
                    branch.describe(&mut row);
                    pending.extend(
                        branch
                            .rows(self.capacity(&branch.path))
                            .into_iter()
                            .rev()
                            .map(|mut child| {
                                child.parent = Some(row.id.clone());
                                child.kind = RowKind::Child;
                                child
                            }),
                    );
                }
            }
            rows.push(row);
        }
        rows
    }

    fn capacity(&self, path: &Path) -> u64 {
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return 0;
        };
        let Prefix::Disk(letter) = prefix.kind() else {
            return 0;
        };
        self.scan
            .as_ref()
            .and_then(|scan| {
                scan.drives
                    .iter()
                    .find(|drive| drive.letter.eq_ignore_ascii_case(&char::from(letter)))
            })
            .map_or(0, |drive| drive.total_bytes)
    }

    fn empty_view(&self, no_rows: bool) -> Option<EmptyView> {
        if !no_rows {
            return None;
        }
        Some(if self.busy() {
            EmptyView {
                title: "Inspecting storage".into(),
                text: "Reading fixed drives to find the largest folders, virtual disks and system files.".into(),
            }
        } else if let Some(folder) = self.browsing.folders.last() {
            EmptyView {
                title: if folder.has_partial_measurements() {
                    "No entries could be measured"
                } else {
                    "No local files or folders"
                }
                .into(),
                text: "Use “Up one level” to return to the previous list.".into(),
            }
        } else if self.scan.is_none() {
            EmptyView {
                title: "Storage overview".into(),
                text: "Press “Analyze” to see where disk space goes on each drive and spot large files outside cache cleanup.".into(),
            }
        } else if self.target == HIGHLIGHTS_TARGET {
            EmptyView {
                title: "No highlights found".into(),
                text: "No fixed paging file, oversized Downloads, large virtual disks or duplicate Program Files folders were spotted.".into(),
            }
        } else {
            EmptyView {
                title: "Nothing large found".into(),
                text: "No folders or root files larger than 50 MB were found on this drive.".into(),
            }
        })
    }

    fn notices_view(&self) -> Vec<NoticeView> {
        let mut out = Vec::new();
        if let Some(err) = &self.error {
            out.push(NoticeView { tone: Tone::Error, text: err.clone(), more: Vec::new() });
        }
        if let Some((tone, text)) = &self.notice {
            out.push(NoticeView { tone: *tone, text: text.clone(), more: Vec::new() });
        }
        if self.scan.as_ref().is_some_and(|s| s.cancelled) && !self.busy() {
            out.push(NoticeView {
                tone: Tone::Warn,
                text: "Analysis cancelled: some drives or folders were skipped.".into(),
                more: Vec::new(),
            });
        }
        if self.stale && !self.busy() {
            out.push(NoticeView {
                tone: Tone::Warn,
                text: "Cleanup changed the disk. Analyze to refresh the previous Storage results."
                    .into(),
                more: Vec::new(),
            });
        }
        if let Some(folder) = self.browsing.folders.last() {
            if folder.has_partial_measurements() {
                out.push(NoticeView {
                    tone: Tone::Warn,
                    text: "Partial sizes. Some entries could not be read or measured within the scan limit. Open a subfolder to measure it on its own.".into(),
                    more: Vec::new(),
                });
            }
            if let Some(label) = folder.page_label() {
                out.push(NoticeView {
                    tone: Tone::Info,
                    text: label,
                    more: Vec::new(),
                });
            }
        }
        out
    }

    fn warnings_view(&self) -> Vec<String> {
        let Some(scan) = &self.scan else {
            return Vec::new();
        };
        let mut w = scan.warnings.clone();
        for d in &scan.drives {
            w.extend(d.warnings.iter().cloned());
        }
        w
    }

    fn actions_view(&self, has_rows: bool) -> Vec<ActionView> {
        let busy = self.busy();
        let mut v = vec![ActionView {
            id: "analyze".into(),
            label: "Analyze".into(),
            key: Some("a".into()),
            enabled: !busy,
            primary: false,
        }];
        if busy {
            let cancelling = self.cancelling();
            v.push(ActionView {
                id: "cancel".into(),
                label: if cancelling { "Cancelling…" } else { "Cancel" }.into(),
                key: Some("Esc".into()),
                enabled: !cancelling,
                primary: false,
            });
        }
        v.push(ActionView {
            id: "open".into(),
            label: "Open in Explorer".into(),
            key: Some("Enter".into()),
            enabled: !busy && has_rows,
            primary: true,
        });
        v.push(ActionView {
            id: "addDev".into(),
            label: "Add to Developers".into(),
            key: None,
            enabled: !busy && has_rows,
            primary: false,
        });
        if !self.browsing.folders.is_empty() {
            v.push(ActionView {
                id: "up".into(),
                label: "Up one level".into(),
                key: None,
                enabled: !busy,
                primary: false,
            });
        } else if self.current_drive().is_some() {
            v.push(ActionView {
                id: "browseDrive".into(),
                label: "Browse all folders".into(),
                key: None,
                enabled: !busy,
                primary: false,
            });
        }
        v
    }

    fn footer(&self) -> Option<String> {
        self.scan.as_ref()?;
        Some("Read-only view: Xiox never deletes personal or system files from Storage.".into())
    }
}

fn drive_target(letter: char) -> String {
    format!("drive:{}", letter.to_ascii_uppercase())
}

fn root_file_id(letter: char, index: usize) -> String {
    format!("rf:{}:{index}", letter.to_ascii_uppercase())
}

fn drive_root(letter: char) -> PathBuf {
    PathBuf::from(format!("{}:\\", letter.to_ascii_uppercase()))
}

fn browsing_roots<'a>(
    folders: &'a [Page],
    drive: Option<&'a DriveInfo>,
) -> impl Iterator<Item = &'a Path> {
    let page = folders.last();
    page.into_iter().flat_map(|page| page.directories()).chain(
        drive
            .filter(|_| page.is_none())
            .into_iter()
            .flat_map(|drive| drive.tree.iter().map(|dir| dir.path.as_path())),
    )
}

fn read_open_branches<'a>(
    roots: impl Iterator<Item = &'a Path>,
    expanded: &HashMap<String, usize>,
    index: Option<&DiskIndex>,
    cancel: &AtomicBool,
) -> BranchPages {
    let mut pending: Vec<_> = roots.map(Path::to_path_buf).collect();
    let mut branches = HashMap::new();
    while let Some(path) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let id = folder::entry_id(&path);
        let Some(&offset) = expanded.get(&id) else {
            continue;
        };
        if let Ok(page) = folder::read(path, offset, index, cancel) {
            pending.extend(page.directories().map(Path::to_path_buf));
            branches.insert(id, Arc::new(page));
        }
    }
    branches
}

fn restore_browsing(
    locations: Vec<(PathBuf, usize)>,
    target: &str,
    scan: &StorageScan,
    expanded: &HashMap<String, usize>,
    index: Option<&DiskIndex>,
    cancel: &AtomicBool,
) -> Browsing {
    let mut folders = Vec::new();
    if scan.cancelled {
        return Browsing::default();
    }
    for (path, offset) in locations {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(page) = folder::read(path, offset, index, cancel) else {
            break;
        };
        folders.push(Arc::new(page));
    }
    let drive = scan
        .drives
        .iter()
        .find(|drive| target == drive_target(drive.letter));
    let branches = read_open_branches(browsing_roots(&folders, drive), expanded, index, cancel);
    Browsing { folders, branches }
}

fn highlight_row(h: &Highlight) -> RowView {
    RowView {
        check: Check::None,
        enabled: true,
        explorable: h.is_dir && is_safe_local_path(&h.path),
        name: h.title.clone(),
        sub: Some(h.summary.clone()),
        cells: vec![h.kind.clone()],
        bytes: h.bytes,
        size_text: h.size_text.clone(),
        detail: h.detail.clone(),
        lines: h.guidance.clone(),
        ..blank_row(h.id.clone(), RowKind::Item)
    }
}

fn share_text(bytes: u64, total: u64) -> String {
    if total == 0 || bytes == 0 {
        return "—".into();
    }
    let tenths = bytes.saturating_mul(1000) / total;
    if tenths < 10 {
        "< 1%".into()
    } else {
        format!("{}%", (tenths + 5) / 10)
    }
}

fn drive_rows(drive: &DriveInfo) -> Vec<RowView> {
    let denom = drive.total_bytes;
    let mut rows = Vec::new();
    for (i, rf) in drive.root_files.iter().enumerate() {
        let bytes = rf.allocation.unique_bytes();
        let share = bytes.map_or_else(|| "—".into(), |bytes| share_text(bytes, denom));
        let size = match rf.allocation {
            FileAllocation::Unique(bytes) => sys::fmt_size(bytes),
            FileAllocation::Shared => "Shared allocation".into(),
            FileAllocation::Unavailable => "Unmeasured".into(),
        };
        rows.push(RowView {
            check: Check::None,
            enabled: true,
            name: rf.name.clone(),
            sub: Some(rf.path.display().to_string()),
            cells: vec!["—".into(), share.clone()],
            bytes,
            size_text: bytes.is_none().then(|| size.clone()),
            detail: vec![
                ("item".into(), rf.name.clone()),
                ("path".into(), rf.path.display().to_string()),
                ("size on disk".into(), size),
                ("file length".into(), sys::fmt_size(rf.logical_bytes)),
                ("share".into(), share),
            ],
            ..blank_row(root_file_id(drive.letter, i), RowKind::Item)
        });
    }
    for dir in &drive.tree {
        let bytes = dir.size.effective_bytes();
        let estimated = drive.backend == "walk";
        let share = if estimated {
            "—".into()
        } else {
            share_text(bytes, denom)
        };
        let size = if estimated {
            format!("≥ {}", sys::fmt_size(bytes))
        } else {
            sys::fmt_size(bytes)
        };
        rows.push(RowView {
            check: Check::None,
            enabled: true,
            name: dir.name.clone(),
            why: drive.partial_folders.contains(&dir.path).then(|| "Partial size. Some contents could not be measured.".into()),
            explorable: is_safe_local_path(&dir.path),
            sub: Some(dir.path.display().to_string()),
            cells: vec![sys::fmt_count(dir.size.file_count), share.clone()],
            bytes: Some(bytes),
            detail: vec![
                ("item".into(), dir.name.clone()),
                ("folder".into(), dir.path.display().to_string()),
                ("files".into(), sys::fmt_count(dir.size.file_count)),
                ("size on disk".into(), size.clone()),
                ("share".into(), share),
            ],
            size_text: estimated.then_some(size),
            ..blank_row(folder::entry_id(&dir.path), RowKind::Item)
        });
    }
    rows
}

// ---------------------------------------------------------------------------
// Pure parsing & detection helpers (unit tested directly).

/// Parses `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management\PagingFiles`.
///
/// Windows writes `"?:\\pagefile.sys"` when automatic management is enabled, or
/// `"C:\\pagefile.sys <min_mb> <max_mb>"` where `0 0` means system-managed and positive numbers
/// mean a manually configured paging file size.
pub fn parse_paging_files(lines: &[String]) -> PagingMode {
    for raw in lines {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        let path = parts[0];
        if path.starts_with("?:") {
            return PagingMode::Automatic;
        }
        if parts.len() >= 3 {
            let min_mb = parts[1].parse::<u64>().unwrap_or(0);
            let max_mb = parts[2].parse::<u64>().unwrap_or(0);
            if min_mb > 0 || max_mb > 0 {
                return PagingMode::Fixed { path: path.to_string(), min_mb, max_mb };
            }
        }
    }
    PagingMode::Automatic
}

/// Finds duplicate numbered folders among direct sibling directory names (e.g. `Android Studio1`
/// beside `Android Studio`).
///
/// To avoid false positives like `v2`, `SDK 10`, or `Tool-2`, a candidate must end in ASCII digits
/// immediately following an ASCII alphabetic character, with base length >= 3, and have a matching
/// sibling whose name equals the stripped base (case-insensitive).
pub fn find_duplicate_numbered_names(names: &[String]) -> Vec<(String, String)> {
    let by_lower: HashMap<String, &str> = names.iter().map(|n| (n.to_lowercase(), n.as_str())).collect();
    let mut out = Vec::new();
    for name in names {
        let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
        if base.len() == name.len() || base.len() < 3 {
            continue;
        }
        if !base.chars().last().is_some_and(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        // Ignore version-like suffixes such as "v2" or "rc1".
        if base.ends_with(['v', 'V']) && base.len() >= 2 && !base[..base.len() - 1].ends_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        if let Some(&orig) = by_lower.get(&base.to_lowercase()) {
            out.push((name.clone(), orig.to_string()));
        }
    }
    out.sort_by_key(|a| a.0.to_lowercase());
    out
}

/// Rejects non-local paths, relative paths, `..`, and control characters before opening Explorer
/// or adding a folder to Developers.
pub fn is_safe_local_path(path: &Path) -> bool {
    let Some(s) = path.to_str() else {
        return false;
    };
    if s.contains(['\0', '\r', '\n']) {
        return false;
    }
    let mut comps = path.components();
    let ok_prefix = matches!(comps.next(), Some(Component::Prefix(pre)) if matches!(pre.kind(), Prefix::Disk(_)));
    let ok_root = matches!(comps.next(), Some(Component::RootDir));
    ok_prefix && ok_root && !comps.any(|c| matches!(c, Component::ParentDir))
}

// ---------------------------------------------------------------------------
// Real Windows implementation.

fn real_open_in_explorer(path: &Path, select: bool) -> Result<(), String> {
    if !is_safe_local_path(path) {
        return Err(UNSAFE_PATH.into());
    }
    if !path.exists() && stat_locked_file(path).is_none() {
        return Err(format!("Path no longer exists: {}", path.display()));
    }
    let explorer = PathBuf::from(sys::windir()).join("explorer.exe");
    let mut cmd = std::process::Command::new(&explorer);
    if select {
        cmd.arg("/select,").arg(path);
    } else {
        cmd.arg(path);
    }
    cmd.spawn().map_err(|e| format!("Could not open Windows Explorer: {e}"))?;
    Ok(())
}

/// Queries the size of a file using `FindFirstFileW`, which works even on exclusively locked
/// system files such as `C:\pagefile.sys` and `C:\hiberfil.sys`.
fn stat_locked_file(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, FILE_ATTRIBUTE_DIRECTORY, WIN32_FIND_DATAW};

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut data: WIN32_FIND_DATAW =
        // SAFETY: `WIN32_FIND_DATAW` is a plain Win32 C struct where all-zero bytes are valid.
        unsafe { std::mem::zeroed() };
    // SAFETY: `wide` is NUL-terminated and outlives the call; `data` is valid writable storage.
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: `handle` is valid and non-INVALID_HANDLE_VALUE.
    unsafe { FindClose(handle) };
    if data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return None;
    }
    Some(((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64))
}

/// Returns `(total_bytes, free_bytes)` for a fixed drive root like `C:\`.
fn drive_space(root: &Path) -> (u64, u64) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: `wide` is NUL-terminated; out pointers are valid stack locals.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok != 0 { (total, free) } else { (0, 0) }
}

fn read_paging_files() -> Vec<String> {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;
    let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management")
    else {
        return Vec::new();
    };
    k.get_value::<Vec<String>, _>("PagingFiles").unwrap_or_default()
}

/// Lists large files (`>= min_bytes`) sitting directly in a drive root, including hidden/locked
/// system files such as `pagefile.sys` and `hiberfil.sys`.
fn scan_root_files(root: &Path, min_bytes: u64) -> Vec<RootFile> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        FindClose, FindFirstFileW, FindNextFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, WIN32_FIND_DATAW,
    };

    let pattern = root.join("*");
    let wide: Vec<u16> = pattern.as_os_str().encode_wide().chain([0]).collect();
    let mut data: WIN32_FIND_DATAW =
        // SAFETY: `WIN32_FIND_DATAW` is a plain Win32 C struct where all-zero bytes are valid.
        unsafe { std::mem::zeroed() };
    // SAFETY: `wide` is NUL-terminated; `data` is valid writable storage.
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut out = Vec::new();
    loop {
        let attrs = data.dwFileAttributes;
        if attrs & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
            let len = data
                .cFileName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(data.cFileName.len());
            let name = std::ffi::OsString::from_wide(&data.cFileName[..len])
                .to_string_lossy()
                .into_owned();
            if !name.is_empty() && name != "." && name != ".." {
                let path = root.join(&name);
                let file = RootFile {
                    allocation: file_allocation(&path, attrs),
                    logical_bytes: (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow),
                    name,
                    path,
                };
                if file.overview_bytes() >= min_bytes {
                    out.push(file);
                }
            }
        }
        // SAFETY: `handle` is valid; `data` is valid writable storage.
        if unsafe { FindNextFileW(handle, &mut data) } == 0 {
            break;
        }
    }
    // SAFETY: `handle` is valid.
    unsafe { FindClose(handle) };
    out.sort_by(|a, b| {
        b.overview_bytes()
            .cmp(&a.overview_bytes())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out.truncate(MAX_TREE_CHILDREN);
    out
}

/// Bounded fallback walk used when running without administrator rights (or on non-NTFS volumes).
fn walk_top_tree(
    root: &Path,
    min_bytes: u64,
    max_tree_depth: usize,
    max_children: usize,
    cancel: &AtomicBool,
) -> (Vec<TreeDir>, bool, HashSet<PathBuf>) {
    struct WalkBudget<'a> {
        cancel: &'a AtomicBool,
        visited: usize,
        omissions: usize,
        partial_folders: HashSet<PathBuf>,
        deadline: Instant,
    }

    fn is_reparse(md: &std::fs::Metadata) -> bool {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        md.file_type().is_symlink() || md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    fn walk_dir(
        dir: &Path,
        depth: usize,
        max_tree_depth: usize,
        min_bytes: u64,
        max_children: usize,
        budget: &mut WalkBudget<'_>,
    ) -> (u64, u64, Vec<TreeDir>) {
        if budget.cancel.load(Ordering::Relaxed) {
            return (0, 0, Vec::new());
        }
        if budget.visited >= MAX_WALK_ENTRIES {
            budget.omissions += 1;
            return (0, 0, Vec::new());
        }
        let Ok(rd) = std::fs::read_dir(dir) else {
            budget.omissions += 1;
            return (0, 0, Vec::new());
        };
        let mut bytes = 0u64;
        let mut files = 0u64;
        let mut children = Vec::new();
        for entry in rd {
            let Ok(entry) = entry else {
                budget.omissions += 1;
                continue;
            };
            budget.visited += 1;
            if budget.visited.is_multiple_of(256) {
                if budget.cancel.load(Ordering::Relaxed) {
                    break;
                }
                if Instant::now() >= budget.deadline {
                    budget.omissions += 1;
                    break;
                }
            }
            if budget.visited >= MAX_WALK_ENTRIES {
                budget.omissions += 1;
                break;
            }
            let path = entry.path();
            let Ok(md) = entry.metadata() else {
                budget.omissions += 1;
                continue;
            };
            if is_reparse(&md) {
                continue;
            }
            if md.is_file() {
                use std::os::windows::fs::MetadataExt;
                match file_allocation(&path, md.file_attributes()) {
                    FileAllocation::Unique(allocated) => bytes = bytes.saturating_add(allocated),
                    FileAllocation::Shared => {}
                    FileAllocation::Unavailable => budget.omissions += 1,
                }
                files += 1;
            } else if md.is_dir() && depth >= MAX_WALK_DEPTH {
                budget.omissions += 1;
            } else if md.is_dir() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if depth == 0 && (name.eq_ignore_ascii_case("System Volume Information") || name.eq_ignore_ascii_case("$Recycle.Bin")) {
                    continue;
                }
                let before = budget.omissions;
                let (cb, cf, grand) = walk_dir(&path, depth + 1, max_tree_depth, min_bytes, max_children, budget);
                bytes = bytes.saturating_add(cb);
                files = files.saturating_add(cf);
                if depth < max_tree_depth && cb >= min_bytes {
                    if depth == 0 && budget.omissions != before {
                        budget.partial_folders.insert(path.clone());
                    }
                    children.push(TreeDir {
                        path,
                        name,
                        size: SizeInfo {
                            allocated_bytes: Some(cb),
                            file_count: cf,
                            ..SizeInfo::default()
                        },
                        children: grand,
                    });
                }
            }
        }
        children.sort_by(|a, b| b.size.effective_bytes().cmp(&a.size.effective_bytes()).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        children.truncate(max_children);
        (bytes, files, children)
    }

    let mut budget = WalkBudget {
        cancel,
        visited: 0,
        omissions: 0,
        partial_folders: HashSet::new(),
        deadline: Instant::now() + std::time::Duration::from_secs(30),
    };
    let (_, _, tree) = walk_dir(root, 0, max_tree_depth, min_bytes, max_children, &mut budget);
    budget.partial_folders.retain(|p| tree.iter().any(|dir| &dir.path == p));
    (tree, budget.omissions > 0, budget.partial_folders)
}

/// A bounded fallback yields a lower bound when part of a highlight was inaccessible.
fn dir_size_quick(dir: &Path, index: Option<&DiskIndex>, cancel: &AtomicBool) -> Option<(u64, bool)> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if let Some(info) = index.and_then(|ix| ix.size_of(dir)) {
        // The index has already traversed the volume.
        return Some((info.effective_bytes(), false));
    }
    if !crate::cleanup::cache_files::local_metadata(dir).is_some_and(|md| md.is_dir()) {
        return None;
    }
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    let mut total = 0u64;
    let mut visited = 0usize;
    let mut partial = false;
    while let Some((cur, depth)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Ok(rd) = std::fs::read_dir(&cur) else {
            partial = true;
            continue;
        };
        for entry in rd {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            if visited >= 100_000 {
                return Some((total, true));
            }
            visited += 1;
            let Ok((entry, md)) = entry.and_then(|e| e.metadata().map(|md| (e, md))) else {
                partial = true;
                continue;
            };
            if !crate::cleanup::cache_files::ordinary(&md) {
                continue;
            }
            if md.is_file() {
                total = total.saturating_add(md.len());
            } else if md.is_dir() {
                if depth < 6 {
                    stack.push((entry.path(), depth + 1));
                } else {
                    partial = true;
                }
            }
        }
    }
    Some((total, partial))
}

fn system_drive_root() -> PathBuf {
    let sys_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let mut s = sys_drive.trim().to_string();
    if !s.ends_with('\\') {
        s.push('\\');
    }
    PathBuf::from(s)
}

fn collect_highlights(
    index: Option<&xiox_disktree::DiskIndex>,
    env: &xiox_rules::Env,
    cancel: &AtomicBool,
) -> Vec<Highlight> {
    let mut out = Vec::new();
    let sys_root = system_drive_root();

    // 1. Paging file (`pagefile.sys`).
    let pagefile = sys_root.join("pagefile.sys");
    let paging_mode = parse_paging_files(&read_paging_files());
    if let Some(bytes) = stat_locked_file(&pagefile) {
        match paging_mode {
            PagingMode::Fixed { min_mb, max_mb, .. } => {
                out.push(Highlight {
                    id: "hl:pagefile".into(),
                    title: "Fixed paging file (pagefile.sys)".into(),
                    kind: "Paging file".into(),
                    path: pagefile.clone(),
                    is_dir: false,
                    bytes: Some(bytes),
                    size_text: None,
                    summary: format!(
                        "Manual size ({}–{} MB) instead of automatic Windows management",
                        sys::fmt_count(min_mb),
                        sys::fmt_count(max_mb)
                    ),
                    guidance: vec![
                        "Xiox never modifies virtual memory settings automatically.".into(),
                        "To restore automatic sizing: press Win + R → sysdm.cpl → Advanced → Performance Settings → Advanced → Virtual memory → Change → tick “Automatically manage paging file size for all drives”, then restart Windows.".into(),
                    ],
                    detail: vec![
                        ("item".into(), "Fixed paging file (pagefile.sys)".into()),
                        ("path".into(), pagefile.display().to_string()),
                        ("size".into(), sys::fmt_size(bytes)),
                        ("configured".into(), format!("{}–{} MB (manual)", sys::fmt_count(min_mb), sys::fmt_count(max_mb))),
                    ],
                });
            }
            PagingMode::Automatic if bytes >= MIN_AUTO_PAGEFILE_HIGHLIGHT => {
                out.push(Highlight {
                    id: "hl:pagefile".into(),
                    title: "Windows paging file (pagefile.sys)".into(),
                    kind: "Paging file".into(),
                    path: pagefile.clone(),
                    is_dir: false,
                    bytes: Some(bytes),
                    size_text: None,
                    summary: "System-managed virtual memory on disk".into(),
                    guidance: vec![
                        "Windows manages this file automatically based on RAM usage.".into(),
                        "If it remains unusually large after heavy workloads, restarting Windows usually shrinks it.".into(),
                    ],
                    detail: vec![
                        ("item".into(), "Windows paging file (pagefile.sys)".into()),
                        ("path".into(), pagefile.display().to_string()),
                        ("size".into(), sys::fmt_size(bytes)),
                        ("configured".into(), "Automatic (system-managed)".into()),
                    ],
                });
            }
            PagingMode::Automatic => {}
        }
    }

    // 2. Hibernation file (`hiberfil.sys`).
    let hiberfil = sys_root.join("hiberfil.sys");
    if let Some(bytes) = stat_locked_file(&hiberfil).filter(|&b| b >= MIN_HIBERFIL_HIGHLIGHT) {
        out.push(Highlight {
            id: "hl:hiberfil".into(),
            title: "Windows hibernation file (hiberfil.sys)".into(),
            kind: "Hibernation".into(),
            path: hiberfil.clone(),
            is_dir: false,
            bytes: Some(bytes),
            size_text: None,
            summary: "Reserved for Hibernation and Fast Startup".into(),
            guidance: vec![
                "To disable hibernation and remove hiberfil.sys safely, open Cleanup → Windows → Windows hibernation file (requires administrator).".into(),
            ],
            detail: vec![
                ("item".into(), "Windows hibernation file (hiberfil.sys)".into()),
                ("path".into(), hiberfil.display().to_string()),
                ("size".into(), sys::fmt_size(bytes)),
            ],
        });
    }

    // 3. Downloads folder (`%USERPROFILE%\Downloads`).
    if let Some(profile) = env.get("userprofile") {
        let downloads = PathBuf::from(profile).join("Downloads");
        let dl_bytes = (downloads.is_dir() && !cancel.load(Ordering::Relaxed))
            .then(|| dir_size_quick(&downloads, index, cancel))
            .flatten()
            .filter(|&(b, _)| b >= MIN_DOWNLOADS_HIGHLIGHT);
        if let Some((bytes, partial)) = dl_bytes {
            let mut guidance = vec![
                "Personal files are never deleted automatically by Xiox.".into(),
                "Use “Open in Explorer” to move large videos, installers or archives to another drive or delete what you no longer need.".into(),
            ];
            let top_subs: Vec<(String, u64)> = if let Some(ix) = index {
                ix.children_of(&downloads)
                    .into_iter()
                    .take(3)
                    .filter(|d| d.size.effective_bytes() >= 100 * 1024 * 1024)
                    .map(|d| {
                        let n = d.path.file_name().map_or_else(|| d.path.display().to_string(), |s| s.to_string_lossy().into_owned());
                        (n, d.size.effective_bytes())
                    })
                    .collect()
            } else {
                Vec::new()
            };
            for (name, b) in &top_subs {
                guidance.push(format!("Subfolder: {name} ({})", sys::fmt_size(*b)));
            }
            let summary = if let Some((first, b)) = top_subs.first() {
                format!("Personal folder · largest subfolder: {first} ({})", sys::fmt_size(*b))
            } else {
                "Personal folder — Xiox never cleans Downloads automatically".into()
            };
            out.push(Highlight {
                id: "hl:downloads".into(),
                title: "Downloads folder".into(),
                kind: "Personal folder".into(),
                path: downloads.clone(),
                is_dir: true,
                bytes: Some(bytes),
                size_text: partial.then(|| format!("≥ {}", sys::fmt_size(bytes))),
                summary,
                guidance,
                detail: vec![
                    ("item".into(), "Downloads folder".into()),
                    ("folder".into(), downloads.display().to_string()),
                    (if partial { "partial size" } else { "size" }.into(), sys::fmt_size(bytes)),
                ],
            });
        }
    }

    // 4. System Volume Information (via MFT size without opening protected ACLs).
    let svi = sys_root.join("System Volume Information");
    if let Some(info) = index.and_then(|ix| ix.size_of(&svi)) {
        let bytes = info.effective_bytes();
        if bytes >= MIN_SVI_HIGHLIGHT {
            out.push(Highlight {
                id: "hl:svi".into(),
                title: "System Volume Information".into(),
                kind: "System Restore".into(),
                path: svi.clone(),
                is_dir: true,
                bytes: Some(bytes),
                size_text: None,
                summary: "Windows restore points and volume shadow copies".into(),
                guidance: vec![
                    "Managed by Windows System Protection — never delete files inside this folder manually.".into(),
                    "To review or reduce restore-point quota: press Win + R → sysdm.cpl → System Protection → Configure.".into(),
                ],
                detail: vec![
                    ("item".into(), "System Volume Information".into()),
                    ("folder".into(), svi.display().to_string()),
                    ("size".into(), sys::fmt_size(bytes)),
                ],
            });
        }
    }

    // 5. Large virtual disks (`.vhdx` >= 500 MB: WSL, Docker Desktop, Kiri).
    if !cancel.load(Ordering::Relaxed) {
        let local = env.get("localappdata").map(PathBuf::from);
        let mut vhdx_idx = 0usize;
        for (name, path, bytes) in crate::wsl::inspect_vhdx(local) {
            if bytes < MIN_VHDX_HIGHLIGHT {
                continue;
            }
            let file_name = path.file_name().map_or_else(|| "disk.vhdx".into(), |s| s.to_string_lossy().into_owned());
            out.push(Highlight {
                id: format!("hl:vhdx:{vhdx_idx}"),
                title: format!("Virtual disk: {name} ({file_name})"),
                kind: "Virtual disk".into(),
                path: path.clone(),
                is_dir: false,
                bytes: Some(bytes),
                size_text: None,
                summary: "WSL / container virtual disk — grows dynamically and rarely shrinks alone".into(),
                guidance: vec![
                    "Never delete a .vhdx directly unless you intend to discard its entire Linux filesystem.".into(),
                    "To reclaim unused blocks safely, run Cleanup → Development & AI → Compact WSL virtual disks (requires administrator).".into(),
                ],
                detail: vec![
                    ("item".into(), format!("{name} ({file_name})")),
                    ("path".into(), path.display().to_string()),
                    ("size".into(), sys::fmt_size(bytes)),
                ],
            });
            vhdx_idx += 1;
        }
    }

    // 6. Duplicate numbered folders in Program Files / Program Files (x86) (depth 1 and 2).
    if !cancel.load(Ordering::Relaxed) {
        let mut dup_idx = 0usize;
        let mut seen: HashSet<String> = HashSet::new();
        let bases: Vec<PathBuf> = ["programfiles", "programfiles(x86)"]
            .into_iter()
            .filter_map(|k| env.get(k).map(PathBuf::from))
            .collect();
        for base in bases {
            if !base.is_dir() || cancel.load(Ordering::Relaxed) {
                continue;
            }
            let mut containers = vec![base.clone()];
            if let Ok(rd) = std::fs::read_dir(&base) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        containers.push(p);
                    }
                }
            }
            for container in containers {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(rd) = std::fs::read_dir(&container) else {
                    continue;
                };
                let mut names = Vec::new();
                for e in rd.flatten() {
                    if e.file_type().is_ok_and(|t| t.is_dir()) {
                        names.push(e.file_name().to_string_lossy().into_owned());
                    }
                }
                for (dup_name, orig_name) in find_duplicate_numbered_names(&names) {
                    let dup_path = container.join(&dup_name);
                    if !seen.insert(path_key(&dup_path)) {
                        continue;
                    }
                    let Some((bytes, partial)) = dir_size_quick(&dup_path, index, cancel).filter(|&(b, _)| b >= MIN_DUP_HIGHLIGHT) else {
                        continue;
                    };
                    out.push(Highlight {
                        id: format!("hl:dup:{dup_idx}"),
                        title: format!("Duplicate install folder: {dup_name}"),
                        kind: "Duplicate install".into(),
                        path: dup_path.clone(),
                        is_dir: true,
                        bytes: Some(bytes),
                        size_text: partial.then(|| format!("≥ {}", sys::fmt_size(bytes))),
                        summary: format!("Numbered copy beside “{orig_name}” — inspect before removing"),
                        guidance: vec![
                            format!("Found alongside “{orig_name}” in {}.", container.display()),
                            "Older installers or interrupted updates sometimes leave a numbered duplicate behind. Check Settings → Apps → Installed apps and inspect both folders in Explorer before deleting.".into(),
                        ],
                        detail: vec![
                            ("item".into(), dup_name),
                            ("folder".into(), dup_path.display().to_string()),
                            ("alongside".into(), container.join(&orig_name).display().to_string()),
                            (if partial { "partial size" } else { "size" }.into(), sys::fmt_size(bytes)),
                        ],
                    });
                    dup_idx += 1;
                }
            }
        }
    }

    out.sort_by(|a, b| b.bytes.unwrap_or(0).cmp(&a.bytes.unwrap_or(0)).then_with(|| a.title.cmp(&b.title)));
    out
}

fn real_scan(
    admin: bool,
    cancel: &Arc<AtomicBool>,
    outbox: &Outbox<StorageMsg>,
) -> (StorageScan, Option<Arc<DiskIndex>>) {
    let started = Instant::now();
    let fixed = xiox_disktree::fixed_drives();
    let mut warnings = Vec::new();

    outbox.send(StorageMsg::Step(
        if admin { "Reading disk MFT…".into() } else { "Inspecting fixed drives…".into() },
        0.05,
    ));

    let progress = xiox_disktree::Progress { cancel: cancel.clone(), ..Default::default() };
    let (index, mft_warnings) = if admin {
        let mut combined: Option<xiox_disktree::DiskIndex> = None;
        let mut w = Vec::new();
        let total = fixed.len().max(1) as f32;
        for (i, d) in fixed.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if !d.ntfs {
                continue;
            }
            outbox.send(StorageMsg::Step(format!("Reading MFT of {}:", d.letter), 0.1 + 0.4 * (i as f32 / total)));
            match xiox_disktree::volume_index(d.letter, &progress) {
                Ok(ix) => match combined.as_mut() {
                    Some(all) => all.merge(ix),
                    None => combined = Some(ix),
                },
                Err(_) if cancel.load(Ordering::Relaxed) => break,
                Err(_) => w.push(format!("Drive {}: not available for fast MFT read: using normal walk.", d.letter)),
            }
        }
        (combined, w)
    } else {
        warnings.push("Running without administrator rights: using normal folder walk (some protected system folders cannot be measured). Run as administrator for instant full-disk MFT sizes.".into());
        (None, Vec::new())
    };
    warnings.extend(mft_warnings);

    let used_mft = index.is_some();
    let mut drives = Vec::new();
    let drive_total = fixed.len().max(1) as f32;
    for (i, d) in fixed.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let root = d.root();
        outbox.send(StorageMsg::Step(format!("Measuring drive {}:", d.letter), 0.5 + 0.35 * (i as f32 / drive_total)));
        let (total_bytes, free_bytes) = drive_space(&root);
        let used_bytes = total_bytes.saturating_sub(free_bytes);
        let root_files = scan_root_files(&root, MIN_TREE_BYTES);
        let mut d_warnings = Vec::new();
        let (tree, backend, partial_folders) = match index.as_ref().filter(|ix| ix.size_of(&root).is_some()) {
            Some(ix) => (ix.top_tree(&root, MAX_TREE_DEPTH, MIN_TREE_BYTES, MAX_TREE_CHILDREN), "mft".to_string(), HashSet::new()),
            None => {
                let (t, truncated, partial_folders) = walk_top_tree(
                    &root,
                    MIN_TREE_BYTES,
                    MAX_TREE_DEPTH,
                    MAX_TREE_CHILDREN,
                    cancel,
                );
                if truncated {
                    d_warnings.push(format!(
                        "Drive {}: partial totals due to traversal limits or unreadable entries. Open a folder to measure it separately.",
                        d.letter
                    ));
                }
                (t, "walk".to_string(), partial_folders)
            }
        };
        drives.push(DriveInfo {
            letter: d.letter,
            label: d.label.clone(),
            total_bytes,
            free_bytes,
            used_bytes,
            backend,
            tree,
            partial_folders,
            root_files,
            warnings: d_warnings,
        });
    }

    outbox.send(StorageMsg::Step("Checking highlights…".into(), 0.9));
    let env = xiox_rules::Env::for_rules();
    let highlights = if cancel.load(Ordering::Relaxed) {
        Vec::new()
    } else {
        collect_highlights(index.as_ref(), &env, cancel)
    };

    (
        StorageScan {
            drives,
            highlights,
            warnings,
            elapsed_ms: started.elapsed().as_millis() as u64,
            used_mft,
            cancelled: cancel.load(Ordering::Relaxed),
        },
        index.map(Arc::new),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::testing::{action, err, notifier};
    use std::sync::Mutex;

    static OPENED: Mutex<Vec<(PathBuf, bool)>> = Mutex::new(Vec::new());

    fn fake_open(path: &Path, select: bool) -> Result<(), String> {
        OPENED.lock().unwrap_or_else(|e| e.into_inner()).push((path.to_path_buf(), select));
        Ok(())
    }

    fn sample_scan() -> StorageScan {
        StorageScan {
            drives: vec![DriveInfo {
                letter: 'C',
                label: String::new(),
                total_bytes: 500_000_000_000,
                free_bytes: 100_000_000_000,
                used_bytes: 400_000_000_000,
                backend: "mft".into(),
                partial_folders: HashSet::new(),
                tree: vec![TreeDir {
                    path: PathBuf::from(r"C:\Users"),
                    name: "Users".into(),
                    size: SizeInfo { logical_bytes: 200_000_000_000, allocated_bytes: Some(200_000_000_000), file_count: 10_000 },
                    children: vec![],
                }],
                root_files: vec![RootFile {
                    name: "pagefile.sys".into(),
                    path: PathBuf::from(r"C:\pagefile.sys"),
                    allocation: FileAllocation::Unavailable,
                    logical_bytes: 34_359_738_368,
                }],
                warnings: vec![],
            }],
            highlights: vec![
                Highlight {
                    id: "hl:pagefile".into(),
                    title: "Fixed paging file (pagefile.sys)".into(),
                    kind: "Paging file".into(),
                    path: PathBuf::from(r"C:\pagefile.sys"),
                    is_dir: false,
                    bytes: Some(34_359_738_368),
                    size_text: None,
                    summary: "Manual size (32768–32768 MB)".into(),
                    guidance: vec!["Use sysdm.cpl".into()],
                    detail: vec![("item".into(), "Fixed paging file (pagefile.sys)".into())],
                },
                Highlight {
                    id: "hl:downloads".into(),
                    title: "Downloads folder".into(),
                    kind: "Personal folder".into(),
                    path: PathBuf::from(r"C:\Users\u\Downloads"),
                    is_dir: true,
                    bytes: Some(12_500_000_000),
                    size_text: None,
                    summary: "Personal folder".into(),
                    guidance: vec!["Review in Explorer".into()],
                    detail: vec![("item".into(), "Downloads folder".into())],
                },
            ],
            warnings: vec![],
            elapsed_ms: 420,
            used_mft: true,
            cancelled: false,
        }
    }

    fn quick_scan(
        _admin: bool,
        _cancel: &Arc<AtomicBool>,
        out: &Outbox<StorageMsg>,
    ) -> (StorageScan, Option<Arc<DiskIndex>>) {
        out.send(StorageMsg::Step("Reading MFT…".into(), 0.5));
        (sample_scan(), None)
    }

    fn finish_job(state: &mut StorageState) {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while state.busy() && Instant::now() < deadline {
            state.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!state.busy());
    }

    #[test]
    fn the_view_names_the_size_its_shares_are_of_where_the_list_says_one() {
        let mut state = StorageState::new();
        state.set_scan(sample_scan(), None);
        assert_eq!(state.view(false).share_of, None, "the highlights say no share");
        state.select("drive:C").unwrap();
        let drive = state.view(false);
        assert_eq!(drive.share_of, Some(500_000_000_000), "the shares of a drive are of its size");
        let users = drive.rows.iter().find(|row| row.name == "Users").unwrap();
        assert_eq!(users.cells[1], "40%", "200 GB of 500 GB: the share a map of the list gives too");

        let mut walked = sample_scan();
        walked.drives[0].backend = "walk".into();
        state.set_scan(walked, None);
        state.select("drive:C").unwrap();
        assert_eq!(
            state.view(false).share_of,
            Some(500_000_000_000),
            "a walked drive's sizes are lower bounds: a share of the drive is too, a share of the rows would say too much"
        );
    }

    #[test]
    fn depth_limit_marks_the_overview_as_partial() {
        let dir = tempfile::tempdir().unwrap();
        let deep = (0..=MAX_WALK_DEPTH).fold(dir.path().to_owned(), |d, _| d.join("a"));
        std::fs::create_dir_all(deep).unwrap();
        std::fs::create_dir(dir.path().join("shallow")).unwrap();
        let (_, partial, paths) = walk_top_tree(dir.path(), 0, 1, 10, &AtomicBool::new(false));
        assert!(partial);
        assert!(paths.contains(&dir.path().join("a")));
        assert!(!paths.contains(&dir.path().join("shallow")));
        assert!(dir_size_quick(dir.path(), None, &AtomicBool::new(true)).is_none());
        assert_eq!(dir_size_quick(&xiox_model::normalize_path(dir.path()), None, &AtomicBool::new(false)), Some((0, true)));
    }

    #[test]
    fn storage_drive_names_follow_the_latest_scan() {
        let mut state = StorageState::new();
        for label in ["System", "Windows"] {
            let mut scan = sample_scan();
            scan.drives[0].label = label.into();
            state.set_scan(scan, None);
            let shown = state.view(false);
            assert_eq!(shown.nav[1].id, "drive:C");
            assert_eq!(shown.nav[1].name, format!("{label} (C:)"));
        }
    }

    #[test]
    fn exploration_opens_children_past_the_drive_overview_and_returns_to_the_parent() {
        let temp = tempfile::tempdir().unwrap();
        let path = xiox_model::normalize_path(temp.path()).join(r"Users\u\AppData");
        let cache = path.join(r"Local\Vendor\Cache");
        std::fs::create_dir_all(&cache).unwrap();
        let data = cache.join("data.bin");
        let direct = path.join("direct.txt");
        std::fs::write(&data, [0; 100]).unwrap();
        std::fs::write(&direct, [0; 10]).unwrap();
        let mut scan = sample_scan();
        scan.highlights[0].path = path;
        scan.highlights[0].is_dir = true;
        let id = scan.highlights[0].id.clone();
        let mut state = StorageState::new();
        state.set_scan(scan, None);

        state.explore(&id, notifier()).unwrap();
        finish_job(&mut state);
        let app_data = state.view(false);
        assert_eq!(app_data.title, "AppData");
        assert_eq!(app_data.rows[0].name, "Local");
        let FileAllocation::Unique(allocated) = file_allocation(&data, 0) else {
            panic!("temporary file allocation")
        };
        assert_eq!(app_data.rows[0].bytes, Some(allocated));
        assert!(app_data.rows[0].explorable);
        assert_eq!(app_data.rows[1].name, "direct.txt");
        let FileAllocation::Unique(allocated) = file_allocation(&direct, 0) else {
            panic!("temporary file allocation")
        };
        assert_eq!(app_data.rows[1].bytes, Some(allocated));
        assert!(!app_data.rows[1].explorable);
        assert!(state.explore(&app_data.rows[1].id, notifier()).is_err());

        state.explore(&app_data.rows[0].id, notifier()).unwrap();
        finish_job(&mut state);
        let local = state.view(false);
        assert_eq!(local.rows[0].name, "Vendor");
        state.explore(&local.rows[0].id, notifier()).unwrap();
        finish_job(&mut state);
        assert_eq!(state.view(false).rows[0].name, "Cache");
        state.up(notifier()).unwrap();
        assert_eq!(state.view(false).title, "Local");
        state.up(notifier()).unwrap();
        assert_eq!(state.view(false).rows, app_data.rows);
    }

    #[test]
    fn expanded_branches_stay_in_the_drive_view_and_reopen_with_their_children() {
        let temp = tempfile::tempdir().unwrap();
        let path = xiox_model::normalize_path(temp.path()).join("AppData");
        std::fs::create_dir_all(path.join(r"Local\Vendor\Cache\Empty")).unwrap();
        std::fs::create_dir_all(path.join("Roaming")).unwrap();
        std::fs::write(path.join(r"Local\Vendor\Cache\file.txt"), b"data").unwrap();
        let root_id = folder::entry_id(&path);
        let mut scan = sample_scan();
        let root = &mut scan.drives[0].tree[0];
        root.path = path;
        root.name = "AppData".into();
        let mut state = StorageState::new();
        state.set_scan(scan, None);
        state.select("drive:C").unwrap();

        let mut parent = root_id.clone();
        for name in ["Local", "Vendor", "Cache", "Empty"] {
            state.set_expanded(&parent, true, notifier()).unwrap();
            finish_job(&mut state);
            let view = state.view(false);
            assert_eq!(view.title, "Drive C:");
            let row = view.rows.iter().find(|r| r.name == name).unwrap();
            assert_eq!(row.parent.as_deref(), Some(parent.as_str()));
            assert_eq!(row.expanded, Some(false));
            parent = row.id.clone();
        }
        state.set_expanded(&parent, true, notifier()).unwrap();
        finish_job(&mut state);
        let expanded = state.view(false).rows;
        assert!(expanded.iter().any(|r| r.name == "file.txt"));
        let leaf = expanded.iter().find(|r| r.id == parent).unwrap();
        assert_eq!(leaf.sub.as_deref(), Some("No local entries"));
        assert!(expanded.iter().any(|r| r.name == "Roaming"));
        let locked = expanded.iter().find(|r| r.name == "pagefile.sys").unwrap();
        assert_eq!(locked.size_text.as_deref(), Some("Unmeasured"));
        assert_eq!(locked.bytes, None);
        assert_eq!(locked.cells[1], "—");
        state.set_expanded(&root_id, false, notifier()).unwrap();
        assert!(state.browsing.branches.is_empty());
        assert_eq!(state.view(false).rows.len(), 2);
        state.set_expanded(&root_id, true, notifier()).unwrap();
        finish_job(&mut state);
        assert_eq!(state.view(false).rows, expanded);
    }

    #[test]
    fn wide_folders_offer_every_entry_without_loading_all_rows_at_once() {
        let temp = tempfile::tempdir().unwrap();
        let path = xiox_model::normalize_path(temp.path());
        for i in 0..=folder::PAGE_SIZE {
            std::fs::create_dir(path.join(format!("folder-{i:03}"))).unwrap();
        }
        let mut scan = sample_scan();
        scan.highlights[0].path = path;
        scan.highlights[0].is_dir = true;
        let id = scan.highlights[0].id.clone();
        let mut state = StorageState::new();
        state.set_scan(scan, None);
        state.explore(&id, notifier()).unwrap();
        finish_job(&mut state);
        let first = state.view(false).rows;
        assert_eq!(
            first.iter().filter(|row| row.explorable).count(),
            folder::PAGE_SIZE
        );
        let next = first.iter().find(|row| row.storage_page).unwrap();
        state.turn_page(&next.id, notifier()).unwrap();
        finish_job(&mut state);
        let second = state.view(false).rows;
        let last = second.iter().find(|row| row.explorable).unwrap();
        assert!(!first.iter().any(|row| row.id == last.id));
        assert_eq!(second.len(), 2);
        let previous = second.iter().find(|row| row.storage_page).unwrap();
        state.turn_page(&previous.id, notifier()).unwrap();
        finish_job(&mut state);
        assert_eq!(state.view(false).rows, first);
    }

    #[test]
    fn refresh_after_cleanup_preserves_the_focused_folder_and_reloads_open_branches() {
        let temp = tempfile::tempdir().unwrap();
        let path = xiox_model::normalize_path(temp.path()).join("AppData");
        let cache = path.join("Cache");
        std::fs::create_dir_all(&cache).unwrap();
        let deleted = cache.join("old.txt");
        std::fs::write(&deleted, b"old").unwrap();
        let mut scan = sample_scan();
        scan.highlights[0].path = path;
        scan.highlights[0].is_dir = true;
        let id = scan.highlights[0].id.clone();
        let mut state = StorageState::new().with_workers(StorageWorkers {
            scan: quick_scan,
            open: fake_open,
        });
        state.set_scan(scan, None);
        state.explore(&id, notifier()).unwrap();
        finish_job(&mut state);
        state
            .set_expanded(&folder::entry_id(&cache), true, notifier())
            .unwrap();
        finish_job(&mut state);
        assert!(state
            .view(false)
            .rows
            .iter()
            .any(|row| row.name == "old.txt"));
        std::fs::remove_file(deleted).unwrap();
        state.invalidate();
        state.refresh_if_stale(notifier(), false);
        finish_job(&mut state);
        let refreshed = state.view(false);
        assert_eq!(refreshed.title, "AppData");
        assert_eq!(refreshed.rows.len(), 1);
        assert_eq!(refreshed.rows[0].expanded, Some(true));
        assert_eq!(refreshed.rows[0].sub.as_deref(), Some("No local entries"));
    }

    #[test]
    fn parse_paging_files_distinguishes_automatic_and_fixed() {
        assert_eq!(parse_paging_files(&[]), PagingMode::Automatic);
        assert_eq!(parse_paging_files(&[r"?:\pagefile.sys".into()]), PagingMode::Automatic);
        assert_eq!(parse_paging_files(&[r"C:\pagefile.sys 0 0".into()]), PagingMode::Automatic);
        assert_eq!(
            parse_paging_files(&[r"C:\pagefile.sys 32768 32768".into()]),
            PagingMode::Fixed { path: r"C:\pagefile.sys".into(), min_mb: 32768, max_mb: 32768 }
        );
    }

    #[test]
    fn duplicate_numbered_folder_detection_matches_real_dups_only() {
        let names: Vec<String> = [
            "Android Studio",
            "Android Studio1",
            "SDK",
            "SDK 10",
            "Tool-v",
            "Tool-v2",
            "ab",
            "ab1",
            "Chrome",
            "Chrome2",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            find_duplicate_numbered_names(&names),
            vec![
                ("Android Studio1".to_string(), "Android Studio".to_string()),
                ("Chrome2".to_string(), "Chrome".to_string()),
            ]
        );
    }

    #[test]
    fn safe_local_path_rejects_unc_relative_and_traversal() {
        assert!(is_safe_local_path(Path::new(r"C:\Users\u\Downloads")));
        for bad in [r"\\server\share\x", r"relative\dir", r"C:\Users\..\Windows", "C:\\bad\npath"] {
            assert!(!is_safe_local_path(Path::new(bad)), "should reject {bad:?}");
        }
    }

    #[test]
    fn storage_state_views_selection_open_and_add_to_dev() {
        let mut st = StorageState::new().with_workers(StorageWorkers { scan: quick_scan, open: fake_open });
        let idle = st.view(true);
        assert_eq!(idle.section, SectionId::Storage);
        assert_eq!(idle.title, "Highlights");
        assert!(idle.rows.is_empty() && idle.empty.is_some());
        assert!(action(&idle, "analyze").enabled);
        assert!(!action(&idle, "open").enabled && !action(&idle, "addDev").enabled);
        assert_eq!(err(st.select("drive:C")), UNKNOWN_TARGET);

        st.analyze(notifier(), true).unwrap();
        finish_job(&mut st);
        let hl = st.view(true);
        assert_eq!(hl.nav.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["highlights", "drive:C"]);
        assert_eq!(hl.rows.len(), 2);
        assert_eq!(hl.rows[0].id, "hl:pagefile");
        assert!(action(&hl, "open").enabled && action(&hl, "addDev").enabled);
        assert_eq!(err(st.resolve_folder_for_dev("hl:pagefile")), FOLDER_ONLY);
        assert_eq!(st.resolve_folder_for_dev("hl:downloads").unwrap(), PathBuf::from(r"C:\Users\u\Downloads"));

        OPENED.lock().unwrap_or_else(|e| e.into_inner()).clear();
        st.open_folder("hl:pagefile").unwrap();
        st.open_folder("hl:downloads").unwrap();
        let opened = OPENED.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert_eq!(opened, vec![(PathBuf::from(r"C:\pagefile.sys"), true), (PathBuf::from(r"C:\Users\u\Downloads"), false)]);

        st.select("drive:C").unwrap();
        let drv = st.view(true);
        assert_eq!(drv.title, "Drive C:");
        assert_eq!(
            drv.columns.iter().map(|c| (c.title.as_str(), c.kind)).collect::<Vec<_>>(),
            [
                ("Folder · file", ColumnKind::Name),
                ("Files", ColumnKind::Count),
                ("Share of drive", ColumnKind::Cell),
                ("Size on disk", ColumnKind::Size),
            ]
        );
        assert_eq!(
            drv.rows
                .iter()
                .map(|r| (r.id.as_str(), r.kind))
                .collect::<Vec<_>>(),
            [
                ("rf:C:0", RowKind::Item),
                (r"entry:C:\Users", RowKind::Item),
            ]
        );
        assert_eq!(
            st.resolve_folder_for_dev(r"entry:C:\Users").unwrap(),
            PathBuf::from(r"C:\Users")
        );
        assert_eq!(drv.rows[1].expanded, Some(false));
    }
}

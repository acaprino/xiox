//! The walk of the drives for Cleanup's «All drives»: every folder that may hold a leftover is opened and held
//! while it is read, every file offered for removal has its identity taken during the walk, in batches checked side by
//! side. What a name means is in
//! [`super::names`]; which folders are worth opening comes, where the drive allows it, from [`super::hints`].

use crate::view::DriveScanKind;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::{
    QueryDosDeviceW, FILE_ATTRIBUTE_OFFLINE, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use xiox_rules::{preview_regular_file, Guard};

use super::super::cache_files::ordinary;
use super::super::python_bytecode::bytecode_with_source;
use crate::parallel::checked_in_order;
use super::disksage;
use super::hints::Hints;
use super::names::{
    cache_artifact, database_marker, dump_name, file_kind, folder_scope, is_crash_dump, journal_name, name,
    skip_directory, Scope,
};
pub(crate) use super::names::{Kind, KIND_ORDER};

/// User-configured scope for full-disk discovery during Cleanup analysis.
/// Persisted in `pref.json` so Cleanup remembers which extra types to scan;
/// never selects any discovered file for deletion or automatic cleaning.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct DriveScanPrefs {
    pub enabled: bool,
    pub temporary: bool,
    pub logs: bool,
    pub caches: bool,
    pub review_only: bool,
    pub disk_sage: bool,
}

impl Default for DriveScanPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            temporary: true,
            logs: true,
            caches: true,
            review_only: false,
            disk_sage: false,
        }
    }
}

impl DriveScanPrefs {
    #[cfg(test)]
    pub(crate) fn all() -> Self {
        Self {
            enabled: true,
            temporary: true,
            logs: true,
            caches: true,
            review_only: true,
            disk_sage: false,
        }
    }

    pub(crate) fn includes(self, kind: Kind) -> bool {
        match kind {
            Kind::Potential => self.disk_sage,
            Kind::Temporary | Kind::Downloads => self.temporary,
            Kind::Logs => self.logs,
            Kind::Cache => self.caches,
            Kind::AppData | Kind::History | Kind::WebData | Kind::Backup | Kind::Updater => {
                self.review_only
            }
        }
    }

    pub(crate) fn active(self) -> bool {
        self.enabled && (self.temporary || self.logs || self.caches || self.review_only || self.disk_sage)
    }

    pub(crate) fn set_kind(&mut self, target: DriveScanKind, on: bool) {
        match target {
            DriveScanKind::Temporary => self.temporary = on,
            DriveScanKind::Logs => self.logs = on,
            DriveScanKind::Caches => self.caches = on,
            DriveScanKind::ReviewOnly => self.review_only = on,
            DriveScanKind::DiskSage => self.disk_sage = on,
        }
    }

    pub(crate) fn active_labels(self) -> Vec<&'static str> {
        let mut labels = Vec::new();
        if self.temporary {
            labels.push("Temporary");
        }
        if self.logs {
            labels.push("Logs");
        }
        if self.caches {
            labels.push("Caches");
        }
        if self.review_only {
            labels.push("Review-only");
        }
        if self.disk_sage {
            labels.push("DiskSage");
        }
        labels
    }

    pub(crate) fn short_note(self) -> String {
        if !self.enabled {
            return "Off".into();
        }
        let labels = self.active_labels();
        if labels.is_empty() {
            "No types selected".into()
        } else {
            labels.join(", ")
        }
    }
}

/// Normalized paths already claimed by built-in Cleanup categories, native items, or rules.
#[derive(Default)]
pub(crate) struct CoveredPaths {
    paths: HashSet<String>,
    canonical_dirs: HashMap<PathBuf, PathBuf>,
}

impl CoveredPaths {
    pub(crate) fn insert(&mut self, path: &Path) {
        self.paths.insert(xiox_model::path_key(path));
    }

    /// Inserts both the lexical path and its canonicalized (8.3-expanded) counterpart, caching
    /// parent directory lookups so thousands of sibling files cost a single canonicalize.
    pub(crate) fn insert_canonical(&mut self, path: &Path) {
        self.insert(path);
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            if name.to_string_lossy().contains('~') {
                if let Ok(canonical) = fs::canonicalize(path) {
                    self.insert(&canonical);
                    return;
                }
            }
            let canonical_parent = self
                .canonical_dirs
                .entry(parent.to_path_buf())
                .or_insert_with(|| {
                    fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf())
                });
            self.paths
                .insert(xiox_model::path_key(&canonical_parent.join(name)));
        } else if let Ok(canonical) = fs::canonicalize(path) {
            self.insert(&canonical);
        }
    }

    /// Inserts a directory (both lexical and canonical) so `scan_filtered` skips its subtree.
    pub(crate) fn insert_dir(&mut self, dir: &Path) {
        if dir.as_os_str().is_empty() {
            return;
        }
        self.insert(dir);
        let canonical = self
            .canonical_dirs
            .entry(dir.to_path_buf())
            .or_insert_with(|| fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
        self.paths.insert(xiox_model::path_key(canonical));
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        !self.paths.is_empty() && self.paths.contains(&xiox_model::path_key(path))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub review: Option<disksage::Review>,
    pub folder: PathBuf,
    pub kind: Kind,
    pub count: u64,
    pub bytes: u64,
    pub files: Vec<File>,
    pub system_area: bool,
    pub unverified: u64,
    pub limited_bytes: Option<u64>,
}

impl Group {
    pub(crate) fn selectable(&self) -> bool {
        self.kind.review_only().is_none() && !self.files.is_empty()
    }

    pub(crate) fn visible(&self, review: bool) -> bool {
        self.kind == Kind::Potential || review || self.selectable() || self.limited_bytes.is_some()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct File {
    pub path: PathBuf,
    pub identity: String,
    pub bytes: u64,
}

/// How the search spent its time: told under the analysis, so that a slow one says which part was slow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effort {
    /// Reading the drives' file tables, done beside the analysis of the catalog.
    pub index: Duration,
    /// The whole walk, the checks of the files included.
    pub walk: Duration,
    /// Taking the identity of the files offered for removal: a part of `walk`.
    pub verify: Duration,
    /// Files whose identity was asked for.
    pub checked: u64,
    /// Folders opened.
    pub opened: u64,
    /// Folders the indexed drives hold, opened or not.
    pub folders: u64,
    /// Drives walked with their index, out of `roots`.
    pub indexed: usize,
    pub roots: usize,
}

#[derive(Default, Debug)]
pub struct Scan {
    pub(super) candidates: disksage::Shortlist,
    pub(crate) disk_sage: Option<Result<String, String>>,
    pub(crate) groups: Vec<Group>,
    pub(crate) unreadable: u64,
    pub(crate) unverified: u64,
    pub(crate) limited: bool,
    pub(crate) cancelled: bool,
    pub(crate) effort: Effort,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub files_per_root: usize,
}

impl Limits {
    pub const DEFAULT: Self = Self {
        files_per_root: 150_000,
    };
}

fn local_entry(metadata: &fs::Metadata) -> bool {
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    ordinary(metadata)
        && metadata.file_attributes()
            & (FILE_ATTRIBUTE_OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS)
            == 0
}

fn removable_cache_file(path: &Path, leaf: &str, generated: bool) -> bool {
    if leaf.ends_with(".pyc") {
        return bytecode_with_source(path);
    }
    leaf != "cachedir.tag" && (generated || cache_artifact(path, leaf))
}

/// Holding each ancestor without FILE_SHARE_DELETE keeps the path used by read_dir from
/// being renamed or exchanged for a junction while its descendants are visited.
struct Directory {
    sample: disksage::Sample,
    _hold: fs::File,
    path: PathBuf,
    scope: Option<Scope>,
    entries: fs::ReadDir,
    /// A database keeps its files here: a `.log` beside them is its journal, not a log.
    database: Option<bool>,
}

impl Directory {
    // A second, streaming pass is needed only for folders containing a potential journal.
    fn has_database(&self, cancel: &AtomicBool) -> std::io::Result<bool> {
        for entry in fs::read_dir(&self.path)? {
            if cancel.load(Ordering::Relaxed) {
                return Ok(true);
            }
            let entry = entry?;
            if database_marker(&name(Path::new(&entry.file_name()))) && entry.file_type()?.is_file() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn open(path: PathBuf, scope: Option<Scope>) -> std::io::Result<Self> {
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_dir() || !local_entry(&metadata) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let hold = fs::OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        let metadata = hold.metadata()?;
        if !metadata.is_dir() || !local_entry(&metadata) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            sample: disksage::Sample::default(),
            _hold: hold,
            entries: fs::read_dir(&path)?,
            path,
            scope,
            database: None,
        })
    }
}

/// Whether the file starts as a Windows crash dump does. Programs give `.dmp` to exports of their data too, and
/// only the content tells them apart.
fn starts_as_crash_dump(path: &Path) -> bool {
    let mut head = [0u8; 8];
    fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok()
        && is_crash_dump(&head)
}

fn direct_disk(letter: char) -> bool {
    let device = [letter as u16, u16::from(b':'), 0];
    let mut target = [0u16; 512];
    // SAFETY: the name is NUL terminated and the output has the advertised writable length.
    let written =
        unsafe { QueryDosDeviceW(device.as_ptr(), target.as_mut_ptr(), target.len() as u32) };
    if written == 0 {
        return false;
    }
    let name = String::from_utf16_lossy(target.split(|&unit| unit == 0).next().unwrap_or_default());
    // DRIVE_FIXED alone also admits cloud volumes and substitutions. Only direct disk
    // mappings are eligible for recursive discovery. Mounted VHDs use this mapping too.
    name.to_ascii_lowercase()
        .starts_with(r"\device\harddiskvolume")
}

pub(crate) fn roots() -> Vec<PathBuf> {
    xiox_disktree::fixed_drives()
        .into_iter()
        .filter(|drive| direct_disk(drive.letter))
        .map(|drive| drive.root())
        .collect()
}

/// Keep traversal independent of the preview limit so every drive still reports its findings.
#[cfg(test)]
pub(super) fn scan(
    roots: &[PathBuf],
    guard: &Guard,
    cancel: &AtomicBool,
    limits: Limits,
    progress: impl Fn(f32, &Path),
) -> Scan {
    scan_filtered(
        roots,
        guard,
        cancel,
        limits,
        DriveScanPrefs::all(),
        &CoveredPaths::default(),
        progress,
    )
}

/// [`Search::run`] with no index: every folder is opened.
#[cfg(test)]
pub(crate) fn scan_filtered(
    roots: &[PathBuf],
    guard: &Guard,
    cancel: &AtomicBool,
    limits: Limits,
    prefs: DriveScanPrefs,
    covered: &CoveredPaths,
    progress: impl Fn(f32, &Path),
) -> Scan {
    Search {
        guard,
        cancel,
        limits,
        prefs,
        covered,
        hints: &Hints::default(),
    }
    .run(roots, progress)
}

/// How many folders are opened between two words to the progress bar.
const PROGRESS_EVERY: u64 = 64;
/// Files whose identity is asked for together: enough to keep the disk busy, few enough for «Cancel» to be heard.
const CHECK_BATCH: usize = 512;

/// One search of the drives: what is looked for, what is left alone, and what is known beforehand.
pub(crate) struct Search<'a> {
    pub guard: &'a Guard,
    pub cancel: &'a AtomicBool,
    pub limits: Limits,
    pub prefs: DriveScanPrefs,
    /// What Cleanup's categories and rules already claim.
    pub covered: &'a CoveredPaths,
    /// The folders worth opening, for the roots whose file table could be read.
    pub hints: &'a Hints,
}

impl Search<'_> {
    /// Walk `roots` for the files the preferences name. `progress` hears the share done (0 to 1, exact only for
    /// the roots with an index) and the folder being read.
    pub(crate) fn run(&self, roots: &[PathBuf], progress: impl Fn(f32, &Path)) -> Scan {
        let mut result = Scan::default();
        if !self.prefs.active() {
            return result;
        }
        let started = Instant::now();
        result.effort.index = self.hints.elapsed();
        result.effort.roots = roots.len();
        let mut groups = BTreeMap::<(PathBuf, Kind), Group>::new();
        for (index, root) in roots.iter().enumerate() {
            let ways = self.hints.of(root);
            if let Some(ways) = ways {
                result.effort.indexed += 1;
                result.effort.folders += ways.folders() as u64;
            }
            let share = |on_the_way: u64| {
                let within = ways.map_or(0.0, |ways| on_the_way as f32 / ways.len().max(1) as f32);
                (index as f32 + within.min(1.0)) / roots.len() as f32
            };
            progress(share(0), root);
            self.walk(root, ways, &mut groups, &mut result, |on_the_way, folder| {
                progress(share(on_the_way), folder)
            });
            if self.cancel.load(Ordering::Relaxed) {
                result.cancelled = true;
                break;
            }
        }
        result.groups = groups.into_values().collect();
        if !self.prefs.review_only {
            result.groups.retain(|group| group.visible(false));
        }
        result.groups.sort_by(|a, b| {
            b.bytes
                .cmp(&a.bytes)
                .then_with(|| a.folder.cmp(&b.folder))
                .then_with(|| a.kind.cmp(&b.kind))
        });
        result.effort.walk = started.elapsed();
        result
    }

    /// One root, depth first. With `ways` a folder outside every scope is opened only if it leads to something
    /// wanted; `told` hears how many of those were opened, and the folder being read.
    fn walk(
        &self,
        root: &Path,
        ways: Option<&xiox_disktree::Waypoints>,
        groups: &mut BTreeMap<(PathBuf, Kind), Group>,
        result: &mut Scan,
        told: impl Fn(u64, &Path),
    ) {
        let mut previews_left = self.limits.files_per_root;
        let mut batch = Vec::new();
        let mut on_the_way = 0u64;
        let Ok(start) = Directory::open(root.to_path_buf(), None) else {
            result.unreadable += 1;
            return;
        };
        result.effort.opened += 1;
        let mut pending = vec![start];
        while let Some(dir) = pending.last_mut() {
            if self.cancel.load(Ordering::Relaxed) {
                break;
            }
            let Some(entry) = dir.entries.next() else {
                if let Some(done) = pending.pop() {
                    result.candidates.consider(done.path, done.sample);
                }
                continue;
            };
            let info = entry.and_then(|entry| entry.file_type().map(|kind| (entry, kind)));
            let Ok((entry, file_type)) = info else {
                result.unreadable += 1;
                dir.sample.exclude();
                continue;
            };
            let path = entry.path();
            let leaf = name(&path);
            if self.prefs.disk_sage && dir.scope.is_none() {
                dir.sample.observe_name(&leaf);
            }
            if file_type.is_dir() {
                let asked = dir.scope.is_none();
                if skip_directory(&leaf)
                    || (dir.path == *root && leaf == "windows")
                    || self.covered.contains(&path)
                    || (asked && ways.is_some_and(|ways| !ways.contains(&path)))
                {
                    continue;
                }
                let scope = folder_scope(&path, dir.scope.as_ref());
                if scope
                    .as_ref()
                    .is_some_and(|s| s.kind.review_only().is_some())
                    && !self.prefs.review_only
                {
                    continue;
                }
                match Directory::open(path, scope) {
                    Ok(mut child) => {
                        if self.prefs.disk_sage && child.scope.is_none() {
                            child.sample.folder = disksage::folder_hint(&leaf);
                        }
                        result.effort.opened += 1;
                        on_the_way += u64::from(asked);
                        if result.effort.opened.is_multiple_of(PROGRESS_EVERY) {
                            told(on_the_way, &child.path);
                        }
                        pending.push(child);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {}
                    Err(_) => result.unreadable += 1,
                }
                continue;
            }
            let extension_kind = file_kind(&leaf);
            if dir.scope.is_none() && extension_kind.is_none() {
                if self.prefs.disk_sage && file_type.is_file() {
                    self.sample_unknown(&mut dir.sample, &entry, &path, &leaf);
                }
                continue;
            }
            if extension_kind == Some(Kind::Logs) && journal_name(&leaf) {
                if dir.database.is_none() {
                    dir.database = Some(dir.has_database(self.cancel).unwrap_or_else(|_| {
                        result.unreadable += 1;
                        true
                    }));
                }
                if dir.database == Some(true) {
                    continue;
                }
            }
            let classification = dir
                .scope
                .as_ref()
                .filter(|scope| {
                    scope.kind.review_only().is_some()
                        || (self.prefs.includes(scope.kind) && extension_kind != Some(Kind::Backup))
                })
                .map(|scope| (&scope.folder, scope.kind))
                .or_else(|| extension_kind.map(|kind| (&dir.path, kind)));
            let Some((group_folder, kind)) = classification.filter(|_| file_type.is_file()) else {
                continue;
            };
            if !self.prefs.includes(kind)
                || extension_kind.is_some_and(|ext| !self.prefs.includes(ext))
                || self.covered.contains(&path)
            {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                result.unreadable += 1;
                continue;
            };
            if !local_entry(&metadata)
                || !metadata.is_file()
                || path.to_str().is_none()
                || self.guard.protected(&path).is_some()
            {
                continue;
            }
            if previews_left == 0 && !batch.is_empty() {
                // The budget is spent only by the files waiting: those that fail give their place back.
                self.check(&mut batch, groups, result, &mut previews_left);
            }
            let generated = dir
                .scope
                .as_ref()
                .is_some_and(|scope| scope.generated_cache);
            // Outside a generated cache the extension is the whole claim: a `.dmp` has to be a crash dump.
            if !generated && dump_name(&leaf) && !starts_as_crash_dump(&path) {
                continue;
            }
            let removable_name = extension_kind.is_some()
                || (kind == Kind::Cache && removable_cache_file(&path, &leaf, generated));
            if !removable_name && !self.prefs.review_only {
                continue;
            }
            let group = groups
                .entry((group_folder.clone(), kind))
                .or_insert_with(|| Group {
                    review: None,
                    folder: group_folder.clone(),
                    kind,
                    count: 0,
                    bytes: 0,
                    files: Vec::new(),
                    system_area: false,
                    unverified: 0,
                    limited_bytes: None,
                });
            group.count += 1;
            group.bytes = group.bytes.saturating_add(metadata.len());
            if removable_name && kind.review_only().is_none() {
                if xiox_cleaner::guard::in_system_area(&path) {
                    group.system_area = true;
                } else if previews_left == 0 {
                    result.limited = true;
                    group.limited_bytes = Some(group.limited_bytes.unwrap_or(0).saturating_add(metadata.len()));
                } else {
                    previews_left -= 1;
                    batch.push(((group_folder.clone(), kind), path));
                    if batch.len() == CHECK_BATCH {
                        self.check(&mut batch, groups, result, &mut previews_left);
                    }
                }
            }
        }
        self.check(&mut batch, groups, result, &mut previews_left);
    }

    fn sample_unknown(&self, sample: &mut disksage::Sample, entry: &fs::DirEntry, path: &Path, leaf: &str) {
        let Some(hint) = sample.match_file(leaf) else { return };
        if self.covered.contains(path)
            || path.to_str().is_none()
            || xiox_cleaner::guard::in_system_area(path)
            || self.guard.protected(path).is_some()
        {
            return;
        }
        match entry.metadata() {
            Ok(meta) if local_entry(&meta) && meta.is_file() => sample.observe_file(hint, path, &meta),
            _ => sample.exclude(),
        }
    }

    /// Takes the identity of the files in `batch`, side by side, and files each one in its group in the order the
    /// walk met them. A file that cannot be checked counts as unverified and frees its place in the budget; a file
    /// reached after «Cancel» is dropped, as the walk would have stopped before it.
    fn check(
        &self,
        batch: &mut Vec<((PathBuf, Kind), PathBuf)>,
        groups: &mut BTreeMap<(PathBuf, Kind), Group>,
        result: &mut Scan,
        previews_left: &mut usize,
    ) {
        if batch.is_empty() {
            return;
        }
        let asked = Instant::now();
        let previews = checked_in_order(batch, self.cancel, |(_, path)| preview_regular_file(path, self.guard));
        result.effort.verify += asked.elapsed();
        for ((key, path), preview) in batch.drain(..).zip(previews) {
            let Some(preview) = preview else { continue };
            result.effort.checked += 1;
            let Some(group) = groups.get_mut(&key) else { continue };
            match preview {
                Ok((identity, bytes)) => group.files.push(File { path, identity, bytes }),
                Err(_) => {
                    *previews_left += 1;
                    result.unverified += 1;
                    group.unverified += 1;
                }
            }
        }
    }
}

use crate::view::DriveScanKind;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Storage::FileSystem::{
    QueryDosDeviceW, FILE_ATTRIBUTE_OFFLINE, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE,
};
use xiox_rules::{preview_regular_file, Guard};

use super::super::cache_files::ordinary;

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
}

impl Default for DriveScanPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            temporary: true,
            logs: true,
            caches: true,
            review_only: false,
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
        }
    }

    pub(crate) fn includes(self, kind: Kind) -> bool {
        match kind {
            Kind::Temporary => self.temporary,
            Kind::Logs => self.logs,
            Kind::Cache => self.caches,
            Kind::AppData | Kind::History | Kind::WebData | Kind::Backup | Kind::Updater => {
                self.review_only
            }
        }
    }

    pub(crate) fn active(self) -> bool {
        self.enabled && (self.temporary || self.logs || self.caches || self.review_only)
    }

    pub(crate) fn set_kind(&mut self, target: DriveScanKind, on: bool) {
        match target {
            DriveScanKind::Temporary => self.temporary = on,
            DriveScanKind::Logs => self.logs = on,
            DriveScanKind::Caches => self.caches = on,
            DriveScanKind::ReviewOnly => self.review_only = on,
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

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Kind {
    Temporary,
    Logs,
    Cache,
    AppData,
    History,
    WebData,
    Backup,
    Updater,
}

pub(crate) const KIND_ORDER: &[Kind] = &[
    Kind::Temporary,
    Kind::Logs,
    Kind::Cache,
    Kind::AppData,
    Kind::History,
    Kind::WebData,
    Kind::Backup,
    Kind::Updater,
];

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Logs => "Logs and diagnostics",
            Self::Temporary => "Temporary files",
            Self::Cache => "Cache files",
            Self::AppData => "Antigravity session data",
            Self::History => "Session history",
            Self::WebData => "Web app offline data",
            Self::Backup => "Backups",
            Self::Updater => "Update downloads",
        }
    }

    pub(crate) fn matches(self, query: &str) -> bool {
        let extensions = match self {
            Self::Logs => ".log .dmp .etl",
            Self::Temporary => ".tmp .temp",
            Self::Cache => ".cache",
            Self::AppData => "conversations brain",
            Self::History => "sessions conversations history",
            Self::WebData => "cachestorage service worker",
            Self::Backup => "backup .bak .old",
            Self::Updater => "installer updater",
        };
        self.label().to_lowercase().contains(query) || extensions.contains(query)
    }

    pub(crate) fn review_only(self) -> Option<&'static str> {
        match self {
            Self::AppData => Some("Open Antigravity to manage these conversations or artifacts."),
            Self::History => Some("Manage the session history in the owning app."),
            Self::WebData => {
                Some("This storage may contain data for offline use. Manage it in the owning app.")
            }
            Self::Backup => Some("Inspect the backup before removing it."),
            Self::Updater => Some("Use the owning app to manage its updates."),
            Self::Logs | Self::Temporary | Self::Cache => None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub folder: PathBuf,
    pub kind: Kind,
    pub count: u64,
    pub bytes: u64,
    pub files: Vec<File>,
    pub system_area: bool,
    pub unverified: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct File {
    pub path: PathBuf,
    pub identity: String,
    pub bytes: u64,
}

#[derive(Default, Debug)]
pub struct Scan {
    pub(crate) groups: Vec<Group>,
    pub(crate) unreadable: u64,
    pub(crate) unverified: u64,
    pub(crate) limited: bool,
    pub(crate) cancelled: bool,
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

#[derive(Clone)]
struct Scope {
    folder: PathBuf,
    kind: Kind,
    split_children: bool,
    generated_cache: bool,
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn antigravity_data(path: &Path, leaf: &str) -> bool {
    matches!(leaf, "conversations" | "conversations_precompact" | "brain")
        && path.parent().is_some_and(|parent| {
            matches!(
                name(parent).as_str(),
                "antigravity" | "antigravity-cli" | "antigravity-ide"
            ) && parent.parent().is_some_and(|home| name(home) == ".gemini")
        })
}

// Plain labels like "Cache" and "tmp" are discovery hints, not proof about their contents.
fn teams_web_cache(path: &Path) -> bool {
    let tail: Vec<_> = path.ancestors().skip(1).take(7).map(name).collect();
    matches!(
        tail.iter().map(String::as_str).collect::<Vec<_>>().as_slice(),
        ["service worker", profile, "ebwebview", "msteams", "microsoft", "localcache", "msteams_8wekyb3d8bbwe"]
            if profile.starts_with("wv2profile_") || *profile == "default"
    )
}

fn generated_cache(path: &Path, leaf: &str) -> bool {
    matches!(
        leaf,
        "code cache"
            | "gpucache"
            | "shadercache"
            | "dawnwebgpucache"
            | "dawngraphitecache"
            | "grshadercache"
            | "d3dscache"
            | "dxcache"
            | "glcache"
            | "cacheddata"
            | "_cacache"
            | ".pytest_cache"
    ) || (leaf == "cachestorage" && teams_web_cache(path))
        || path.parent().is_some_and(|p| {
            matches!(
                (name(p).as_str(), leaf),
                ("cache", "cache_data") | ("cache2", "entries")
            )
        })
}

fn folder_scope(path: &Path, parent: Option<&Scope>) -> Option<Scope> {
    let leaf = name(path);
    let explicit = if antigravity_data(path, &leaf) {
        Some(Kind::AppData)
    } else if matches!(
        leaf.as_str(),
        "sessions" | "archived_sessions" | "conversations" | "history"
    ) {
        Some(Kind::History)
    } else if leaf == "cachestorage" && !teams_web_cache(path) {
        Some(Kind::WebData)
    } else if matches!(leaf.as_str(), "backup" | "backups")
        || ["-backup", "_backup", ".backup"]
            .iter()
            .any(|&suffix| leaf.ends_with(suffix))
    {
        Some(Kind::Backup)
    } else if leaf.ends_with("-updater") || leaf == "crx_cache" {
        Some(Kind::Updater)
    } else {
        None
    };
    if let Some(parent) =
        parent.filter(|parent| parent.kind.review_only().is_some() || explicit.is_none())
    {
        let trusted = parent.generated_cache
            || (parent.kind.review_only().is_none() && generated_cache(path, &leaf));
        return Some(if parent.split_children {
            Scope {
                folder: path.to_path_buf(),
                kind: parent.kind,
                split_children: false,
                generated_cache: trusted,
            }
        } else {
            Scope {
                generated_cache: trusted,
                ..parent.clone()
            }
        });
    }
    let kind = if let Some(kind) = explicit {
        kind
    } else if matches!(
        leaf.as_str(),
        "tmp" | ".tmp" | "temp" | "temporary" | "temporary files"
    ) || leaf.ends_with("-tmp")
        || leaf.starts_with("pytest-of-")
    {
        Kind::Temporary
    } else if matches!(
        leaf.as_str(),
        "cache"
            | ".cache"
            | "caches"
            | "cache2"
            | "cacheddata"
            | "code cache"
            | "gpucache"
            | "shadercache"
            | "dawnwebgpucache"
            | "dawngraphitecache"
            | "cachestorage"
            | "__pycache__"
            | ".pytest_cache"
            | "grshadercache"
            | "d3dscache"
            | "dxcache"
            | "glcache"
    ) || leaf.ends_with("-cache")
        || leaf.ends_with("_cache")
    {
        Kind::Cache
    } else {
        return None;
    };
    Some(Scope {
        folder: path.to_path_buf(),
        kind,
        split_children: kind == Kind::Temporary || leaf == ".cache",
        generated_cache: kind == Kind::Cache && generated_cache(path, &leaf),
    })
}

fn file_kind(file: &str) -> Option<Kind> {
    if [".bak", ".backup", ".bkp", ".old"]
        .iter()
        .any(|&suffix| file.ends_with(suffix))
    {
        Some(Kind::Backup)
    } else if [".log", ".log.gz", ".dmp", ".mdmp", ".etl"]
        .iter()
        .any(|&suffix| file.ends_with(suffix))
        || file
            .rsplit_once(".log.")
            .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    {
        Some(Kind::Logs)
    } else if file.ends_with(".tmp") || file.ends_with(".temp") {
        Some(Kind::Temporary)
    } else {
        None
    }
}

fn skip_directory(leaf: &str) -> bool {
    matches!(
        leaf,
        ".git"
            | ".hg"
            | ".svn"
            | ".ssh"
            | ".gnupg"
            | ".aws"
            | ".kube"
            | "$recycle.bin"
            | "system volume information"
            | "dropbox"
            | "google drive"
            | "my drive"
            | "il mio drive"
            | "iclouddrive"
            | "icloud drive"
            | "shared drives"
            | "drive condivisi"
    ) || leaf.starts_with("onedrive")
}

fn local_entry(metadata: &fs::Metadata) -> bool {
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    ordinary(metadata)
        && metadata.file_attributes()
            & (FILE_ATTRIBUTE_OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS)
            == 0
}

/// Holding each ancestor without FILE_SHARE_DELETE keeps the path used by read_dir from
/// being renamed or exchanged for a junction while its descendants are visited.
struct Directory {
    _hold: fs::File,
    path: PathBuf,
    scope: Option<Scope>,
    entries: fs::ReadDir,
}

impl Directory {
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
        let entries = fs::read_dir(&path)?;
        Ok(Self {
            _hold: hold,
            path,
            scope,
            entries,
        })
    }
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
    progress: impl Fn(usize, &Path),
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

/// Walk `roots` for files matching `prefs`, skipping anything already claimed by Cleanup rules (`covered`).
pub(crate) fn scan_filtered(
    roots: &[PathBuf],
    guard: &Guard,
    cancel: &AtomicBool,
    limits: Limits,
    prefs: DriveScanPrefs,
    covered: &CoveredPaths,
    progress: impl Fn(usize, &Path),
) -> Scan {
    let mut result = Scan::default();
    if !prefs.active() {
        return result;
    }
    let mut groups = BTreeMap::<(PathBuf, Kind), Group>::new();
    for (index, root) in roots.iter().enumerate() {
        progress(index, root);
        let mut previews_left = limits.files_per_root;
        let Ok(start) = Directory::open(root.clone(), None) else {
            result.unreadable += 1;
            continue;
        };
        let mut pending = vec![start];
        while let Some(dir) = pending.last_mut() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let Some(entry) = dir.entries.next() else {
                pending.pop();
                continue;
            };
            let info = entry.and_then(|entry| entry.file_type().map(|kind| (entry, kind)));
            let Ok((entry, file_type)) = info else {
                result.unreadable += 1;
                continue;
            };
            let path = entry.path();
            let leaf = name(&path);
            if file_type.is_dir() {
                if !skip_directory(&leaf)
                    && !(dir.path == *root && leaf == "windows")
                    && !covered.contains(&path)
                {
                    let scope = folder_scope(&path, dir.scope.as_ref());
                    if scope
                        .as_ref()
                        .is_some_and(|s| s.kind.review_only().is_some())
                        && !prefs.review_only
                    {
                        continue;
                    }
                    match Directory::open(path, scope) {
                        Ok(child) => pending.push(child),
                        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {}
                        Err(_) => result.unreadable += 1,
                    }
                }
                continue;
            }
            let extension_kind = file_kind(&leaf);
            let classification = dir
                .scope
                .as_ref()
                .filter(|scope| {
                    extension_kind != Some(Kind::Backup) || scope.kind.review_only().is_some()
                })
                .map(|scope| (&scope.folder, scope.kind))
                .or_else(|| extension_kind.map(|kind| (&dir.path, kind)));
            let Some((group_folder, kind)) = classification.filter(|_| file_type.is_file()) else {
                continue;
            };
            if !prefs.includes(kind)
                || extension_kind.is_some_and(|ext| !prefs.includes(ext))
                || covered.contains(&path)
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
                || guard.protected(&path).is_some()
            {
                continue;
            }
            let group = groups
                .entry((group_folder.clone(), kind))
                .or_insert_with(|| Group {
                    folder: group_folder.clone(),
                    kind,
                    count: 0,
                    bytes: 0,
                    files: Vec::new(),
                    system_area: false,
                    unverified: 0,
                });
            group.count += 1;
            group.bytes = group.bytes.saturating_add(metadata.len());
            let removable_name = extension_kind.is_some()
                || (leaf != "cachedir.tag"
                    && dir
                        .scope
                        .as_ref()
                        .is_some_and(|scope| scope.generated_cache));
            if removable_name && kind.review_only().is_none() {
                if xiox_cleaner::guard::in_system_area(&path) {
                    group.system_area = true;
                } else if previews_left == 0 {
                    result.limited = true;
                } else {
                    match preview_regular_file(&path, guard) {
                        Ok((identity, bytes)) => {
                            previews_left -= 1;
                            group.files.push(File {
                                path,
                                identity,
                                bytes,
                            });
                        }
                        Err(_) => {
                            result.unverified += 1;
                            group.unverified += 1;
                        }
                    }
                }
            }
        }
        if cancel.load(Ordering::Relaxed) {
            result.cancelled = true;
            break;
        }
    }
    result.groups = groups.into_values().collect();
    if !prefs.review_only {
        result.groups.retain(|group| !group.files.is_empty());
    }
    result.groups.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| a.folder.cmp(&b.folder))
            .then_with(|| a.kind.cmp(&b.kind))
    });
    result
}

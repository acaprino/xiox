//! What the drives' file tables say before the walk: for each root whose MFT can be read (an NTFS drive, with
//! administrator rights), the folders that hold something the search looks for. The walk then opens those and
//! skips the rest of the disk. A root with no hint is walked whole, as before.

use super::disksage;
use super::names::{file_kind, scope_leaf};
use super::scan::DriveScanPrefs;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use xiox_disktree::{Interest, Progress, Waypoints};
use xiox_model::path_key;

/// The names the walker acts on, asked without their place: the answer is yes wherever the place would decide.
struct Names(DriveScanPrefs);

impl Interest for Names {
    fn file(&self, name: &str) -> bool {
        let leaf = name.to_ascii_lowercase();
        file_kind(&leaf).is_some_and(|kind| self.0.includes(kind))
            || (self.0.disk_sage && disksage::file_hint(&leaf).is_some())
    }

    fn folder(&self, name: &str) -> bool {
        let leaf = name.to_ascii_lowercase();
        scope_leaf(&leaf, |kind| self.0.includes(kind))
            || (self.0.disk_sage && disksage::folder_hint(&leaf).is_some())
    }
}

#[derive(Default)]
pub(crate) struct Hints {
    by_root: HashMap<String, Waypoints>,
    elapsed: Duration,
}

impl Hints {
    /// Reads the table of every root that is a whole drive. A drive that cannot be read (no administrator rights,
    /// not NTFS) gets no hint; a cancelled read leaves the rest without one, and the walk stops by itself.
    pub(crate) fn read(roots: &[PathBuf], prefs: DriveScanPrefs, cancel: &std::sync::Arc<AtomicBool>) -> Hints {
        let started = Instant::now();
        let names = Names(prefs);
        let progress = Progress { cancel: cancel.clone(), ..Progress::default() };
        let mut by_root = HashMap::new();
        for root in roots {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let Some(letter) = whole_drive(root) else { continue };
            if let Ok(ways) = xiox_disktree::volume_waypoints(letter, &names, &progress) {
                by_root.insert(path_key(root), ways);
            }
        }
        Hints { by_root, elapsed: started.elapsed() }
    }

    pub(crate) fn of(&self, root: &Path) -> Option<&Waypoints> {
        self.by_root.get(&path_key(root))
    }

    /// How long the tables took to read.
    pub(crate) fn elapsed(&self) -> Duration {
        self.elapsed
    }

    /// The hints a table holding `nodes` would give for `root`: a test's stand-in for a drive.
    #[cfg(test)]
    pub(crate) fn of_nodes(root: &Path, nodes: &[xiox_disktree::Node], holders: &[u32], prefs: DriveScanPrefs) -> Hints {
        let ways = Waypoints::from_nodes(&root.to_string_lossy(), nodes, holders, &Names(prefs));
        Hints { by_root: HashMap::from([(path_key(root), ways)]), elapsed: Duration::ZERO }
    }
}

/// The letter of `root` when it is a drive taken whole (`X:\`): only then the drive's table describes it.
fn whole_drive(root: &Path) -> Option<char> {
    let mut components = root.components();
    let Some(Component::Prefix(prefix)) = components.next() else { return None };
    let Prefix::Disk(letter) = prefix.kind() else { return None };
    (components.next() == Some(Component::RootDir) && components.next().is_none()).then(|| char::from(letter).to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_drive_has_a_table() {
        for (root, letter) in [(r"C:\", Some('C')), (r"d:\", Some('D')), (r"C:\Users", None), (r"C:", None), (r"\\server\share\", None), ("", None)] {
            assert_eq!(whole_drive(Path::new(root)), letter, "{root}");
        }
    }

    #[test]
    fn the_table_is_asked_what_the_walker_looks_for() {
        let logs_only = Names(DriveScanPrefs { temporary: false, caches: false, review_only: false, ..DriveScanPrefs::default() });
        assert!(logs_only.file("Setup.LOG") && logs_only.file("crash.dmp"));
        assert!(!logs_only.file("x.tmp") && !logs_only.file("notes.bak") && !logs_only.file("setup.exe.crdownload"));
        assert!(!logs_only.folder("Cache") && !logs_only.folder("Temp") && !logs_only.folder("Backups"));
        let all = Names(DriveScanPrefs::all());
        assert!(all.file("x.TMP") && all.file("notes.bak") && all.file("setup.exe.crdownload"));
        assert!(all.folder("GPUCache") && all.folder("Temp") && all.folder("Backups") && all.folder("CacheStorage"));
        assert!(!all.folder("Documents"));
        let ai = Names(DriveScanPrefs { disk_sage: true, ..DriveScanPrefs::default() });
        assert!(ai.file("old.cache") && ai.folder("VendorStaging"));
        assert!(!all.file("old.cache") && !all.folder("VendorStaging"));
    }
}

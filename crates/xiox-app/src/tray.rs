//! What the window and the sentinel (the tray program) share: the sentinel's settings in `pref.json` and the names of
//! the objects they find each other by. One writer per file: the window writes the settings, the sentinel only reads.

use crate::prefs::{SENTINEL, Store};
use std::path::Path;
use xiox_model::path_key;

pub use xiox_model::SentinelSettings;

/// The tray program, beside the window's.
pub const SENTINEL_EXE: &str = "xiox-sentinel.exe";
/// The window's program.
pub const WINDOW_EXE: &str = "xiox-ui.exe";

/// The settings of `store`; the defaults without a file, without the section, or with a broken one.
pub fn load(store: &Store) -> SentinelSettings {
    store.read(SENTINEL).unwrap_or_default()
}

/// Writes the section, keeping the others.
pub fn save(store: &Store, settings: SentinelSettings) -> Result<(), String> {
    store.write(SENTINEL, &settings)
}

/// The names of one install folder's objects: a portable copy and an installed one do not see each other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Names {
    /// Held by the running sentinel.
    pub mutex: String,
    /// Set by the sentinel to bring the open window to the front.
    pub raise: String,
    /// The window class of the sentinel's hidden window.
    pub class: String,
}

/// The names for the programs in `program_dir`.
pub fn names(program_dir: &Path) -> Names {
    // FNV-1a: the same in every build, which `DefaultHasher` does not promise.
    let hash = path_key(program_dir)
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3));
    Names {
        mutex: format!(r"Local\xiox-sentinel-{hash:016x}"),
        raise: format!(r"Local\xiox-raise-{hash:016x}"),
        class: format!("XioxSentinel-{hash:016x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::CLEANUP;

    fn store(dir: &tempfile::TempDir) -> Store {
        Store::at(dir.path().join("pref.json"))
    }

    #[test]
    fn defaults_keep_the_tray_and_do_not_start_with_windows() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(&store(&dir)), SentinelSettings { in_tray: true, start_with_windows: false });
    }

    #[test]
    fn start_with_windows_needs_the_tray() {
        assert!(!SentinelSettings { in_tray: false, start_with_windows: true }.starts_with_windows());
        assert!(SentinelSettings { in_tray: true, start_with_windows: true }.starts_with_windows());
        assert!(!SentinelSettings::default().starts_with_windows());
    }

    #[test]
    fn a_broken_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pref.json"), "{nonsense").unwrap();
        assert_eq!(load(&store(&dir)), SentinelSettings::default());
    }

    #[test]
    fn saving_keeps_the_other_sections() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        store.write(CLEANUP, &serde_json::json!({ "kept": 1 })).unwrap();
        let chosen = SentinelSettings { in_tray: false, start_with_windows: true };
        save(&store, chosen).unwrap();
        assert_eq!(load(&store), chosen);
        assert_eq!(store.read::<serde_json::Value>(CLEANUP), Some(serde_json::json!({ "kept": 1 })));
    }

    #[test]
    fn names_are_stable_and_per_folder() {
        assert_eq!(names(Path::new(r"C:\A")), names(Path::new(r"c:\a\")));
        assert_ne!(names(Path::new(r"C:\A")), names(Path::new(r"C:\B")));
        assert_eq!(names(Path::new(r"C:\A")).mutex, r"Local\xiox-sentinel-7f89de91ebb8dc77");
    }
}

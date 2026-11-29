//! What the window and the sentinel (the tray program) share: the sentinel's settings in `pref.json` and the names of
//! the objects they find each other by. One writer per file: the window writes the settings, the sentinel only reads.

use crate::prefs::{AUTOCLEAN, SENTINEL, Store};
use serde::Deserialize;
use std::path::Path;
use xiox_model::path_key;

pub use xiox_model::{Alert, AutoClean, SentinelSettings};

/// Automatic cleaning as chosen; off with nothing chosen without a file that reads.
pub fn load_autoclean(store: &Store) -> AutoClean {
    store.read(AUTOCLEAN).unwrap_or_default()
}

pub fn save_autoclean(store: &Store, chosen: &AutoClean) -> Result<(), String> {
    store.write(AUTOCLEAN, chosen)
}

/// The tray program's state beside the programs: the tray program alone writes it.
pub const STATE_FILE: &str = "sentinel.json";
/// The largest state file the window reads.
const STATE_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// How many notices are kept.
pub const ALERTS_KEPT: usize = 50;

/// The notices in the state file of the programs in `dir`, newest first. The file is written by a program without
/// administrator rights: it is text to show, cut to size, never anything to act on. None without a readable file.
pub fn recent_alerts(dir: &Path) -> Vec<Alert> {
    #[derive(Deserialize)]
    struct Only {
        #[serde(default)]
        alerts: Vec<Alert>,
    }
    let path = dir.join(STATE_FILE);
    // Fifty notices and the baselines are far below this: a larger file is not read.
    if !std::fs::metadata(&path).is_ok_and(|m| m.len() <= STATE_MAX_BYTES) {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let Ok(Only { alerts }) = serde_json::from_str(&text) else { return Vec::new() };
    let clip = |s: &str, max: usize| s.chars().take(max).collect::<String>();
    alerts.iter().rev().take(ALERTS_KEPT).map(|a| Alert { at_ms: a.at_ms, title: clip(&a.title, 100), text: clip(&a.text, 300) }).collect()
}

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
        assert_eq!(load(&store(&dir)), SentinelSettings { in_tray: true, start_with_windows: false, watch: false });
    }

    #[test]
    fn start_with_windows_needs_the_tray() {
        assert!(!SentinelSettings { in_tray: false, start_with_windows: true, watch: false }.starts_with_windows());
        assert!(SentinelSettings { in_tray: true, start_with_windows: true, watch: false }.starts_with_windows());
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
        let chosen = SentinelSettings { in_tray: false, start_with_windows: true, watch: true };
        save(&store, chosen).unwrap();
        assert_eq!(load(&store), chosen);
        assert_eq!(store.read::<serde_json::Value>(CLEANUP), Some(serde_json::json!({ "kept": 1 })));
    }

    #[test]
    fn watching_is_off_by_default_and_needs_the_tray() {
        assert!(!SentinelSettings::default().watch);
        assert!(!SentinelSettings { in_tray: false, start_with_windows: false, watch: true }.watches());
        assert!(SentinelSettings { watch: true, ..Default::default() }.watches());
    }

    #[test]
    fn recent_alerts_are_capped_and_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let alerts: Vec<serde_json::Value> =
            (0..60).map(|n| serde_json::json!({ "atMs": n, "title": "t".repeat(200), "text": "x".repeat(400) })).collect();
        std::fs::write(dir.path().join(STATE_FILE), serde_json::json!({ "alerts": alerts, "other": 1 }).to_string()).unwrap();
        let read = recent_alerts(dir.path());
        assert_eq!(read.len(), ALERTS_KEPT);
        assert_eq!((read[0].at_ms, read[49].at_ms), (59, 10));
        assert_eq!((read[0].title.len(), read[0].text.len()), (100, 300));
    }

    #[test]
    fn a_broken_state_file_has_no_alerts() {
        let dir = tempfile::tempdir().unwrap();
        assert!(recent_alerts(dir.path()).is_empty(), "no file");
        std::fs::write(dir.path().join(STATE_FILE), "{nonsense").unwrap();
        assert!(recent_alerts(dir.path()).is_empty());
        let huge = format!(r#"{{"alerts":[],"pad":"{}"}}"#, "x".repeat(STATE_MAX_BYTES as usize));
        std::fs::write(dir.path().join(STATE_FILE), huge.replace(r#""alerts":[]"#, r#""alerts":[{"atMs":1,"title":"t","text":"x"}]"#)).unwrap();
        assert!(recent_alerts(dir.path()).is_empty(), "too large to read");
    }

    #[test]
    fn automatic_cleaning_is_off_with_nothing_chosen_until_saved() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        assert_eq!(load_autoclean(&store), AutoClean { enabled: false, every_days: 7, entries: Vec::new() });
        let chosen = AutoClean { enabled: true, every_days: 1, entries: vec!["cat:User temporary files".into()] };
        save_autoclean(&store, &chosen).unwrap();
        assert_eq!(load_autoclean(&store), chosen);
    }

    #[test]
    fn names_are_stable_and_per_folder() {
        assert_eq!(names(Path::new(r"C:\A")), names(Path::new(r"c:\a\")));
        assert_ne!(names(Path::new(r"C:\A")), names(Path::new(r"C:\B")));
        assert_eq!(names(Path::new(r"C:\A")).mutex, r"Local\xiox-sentinel-7f89de91ebb8dc77");
    }
}

//! What the window and the sentinel (the tray program) share: the sentinel's settings in `pref.json` and the names of
//! the objects they find each other by. One writer per file: the window writes the settings, the sentinel only reads.

use crate::prefs::{AUTOCLEAN, SENTINEL, Store};
use serde::{Deserialize, Serialize};
use std::path::Path;
use xiox_model::path_key;

pub use xiox_model::{Alert, AutoClean, SentinelSettings};

/// Automatic cleaning schedule. Unreadable settings default to off.
pub fn load_autoclean(store: &Store) -> AutoClean {
    load_autoclean_schedule(store).settings
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AutoCleanSchedule {
    #[serde(flatten)]
    pub settings: AutoClean,
    /// The start of the first-run delay. Never sent to the Settings page.
    pub enabled_at_ms: Option<i64>,
}

pub fn load_autoclean_schedule(store: &Store) -> AutoCleanSchedule {
    let Some(saved) = store.read::<serde_json::Value>(AUTOCLEAN) else { return AutoCleanSchedule::default() };
    // The old switch authorized its own list. Keep the interval so enabling
    // the new schedule only changes which selection the user has authorized.
    let legacy = saved.get("entries").is_some();
    let mut schedule: AutoCleanSchedule = serde_json::from_value(saved).unwrap_or_default();
    schedule.settings.enabled &= !legacy;
    if !schedule.settings.enabled {
        schedule.enabled_at_ms = None;
    }
    schedule
}

pub fn save_autoclean(store: &Store, chosen: &AutoClean) -> Result<(), String> {
    let previous = load_autoclean_schedule(store);
    let enabled_at_ms = chosen.enabled.then(|| previous.enabled_at_ms.unwrap_or_else(crate::now_ms));
    store.write(AUTOCLEAN, &AutoCleanSchedule { settings: chosen.clone(), enabled_at_ms })
}

/// Only portable copies keep the tray state beside the executable.
pub fn state_path(dir: &Path) -> std::path::PathBuf {
    crate::prefs::installed_profile().map_or(dir, |p| p.tray_state.as_path()).join(STATE_FILE)
}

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
    let path = state_path(dir);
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
        assert_eq!(load(&store(&dir)), SentinelSettings { in_tray: true, start_with_windows: false, watch: false, record_installs: true });
    }

    #[test]
    fn start_with_windows_needs_the_tray() {
        assert!(!SentinelSettings { in_tray: false, start_with_windows: true, watch: false, record_installs: false }.starts_with_windows());
        assert!(SentinelSettings { in_tray: true, start_with_windows: true, watch: false, record_installs: false }.starts_with_windows());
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
        let chosen = SentinelSettings { in_tray: false, start_with_windows: true, watch: true, record_installs: false };
        save(&store, chosen).unwrap();
        assert_eq!(load(&store), chosen);
        assert_eq!(store.read::<serde_json::Value>(CLEANUP), Some(serde_json::json!({ "kept": 1 })));
    }

    #[test]
    fn recording_defaults_on_and_respects_the_switch_and_the_tray() {
        assert!(!SentinelSettings::default().watch);
        assert!(!SentinelSettings { in_tray: false, start_with_windows: false, watch: true, record_installs: false }.watches());
        assert!(SentinelSettings { watch: true, ..Default::default() }.watches());
        assert!(!SentinelSettings { in_tray: false, record_installs: true, ..Default::default() }.records_installs());
        assert!(SentinelSettings { record_installs: true, ..Default::default() }.records_installs());
        assert!(SentinelSettings::default().records_installs());
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        store.write(SENTINEL, &serde_json::json!({"inTray": true})).unwrap();
        assert!(load(&store).records_installs());
        save(&store, SentinelSettings { record_installs: false, ..Default::default() }).unwrap();
        assert!(!load(&store).records_installs());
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
    fn automatic_cleaning_stores_only_the_schedule_and_reads_legacy_settings() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        assert_eq!(load_autoclean(&store), AutoClean { enabled: false, every_days: 7 });
        let chosen = AutoClean { enabled: true, every_days: 1 };
        let legacy = serde_json::json!({"enabled": true, "everyDays": 1, "entries": ["cat:User temporary files"]});
        store.write(AUTOCLEAN, &legacy).unwrap();
        assert_eq!(load_autoclean(&store), AutoClean { enabled: false, every_days: 1 });
        save_autoclean(&store, &chosen).unwrap();
        assert_eq!(load_autoclean(&store), chosen);
        let saved = store.read::<serde_json::Value>(AUTOCLEAN).unwrap();
        assert!(saved.get("entries").is_none());
        let first = load_autoclean_schedule(&store).enabled_at_ms.unwrap();
        save_autoclean(&store, &AutoClean { enabled: true, every_days: 7 }).unwrap();
        assert_eq!(load_autoclean_schedule(&store).enabled_at_ms, Some(first));
    }

    #[test]
    fn names_are_stable_and_per_folder() {
        assert_eq!(names(Path::new(r"C:\A")), names(Path::new(r"c:\a\")));
        assert_ne!(names(Path::new(r"C:\A")), names(Path::new(r"C:\B")));
        assert_eq!(names(Path::new(r"C:\A")).mutex, r"Local\xiox-sentinel-7f89de91ebb8dc77");
    }
}

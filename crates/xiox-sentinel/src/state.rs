//! `sentinel.json`: what the watcher remembers. The tray program alone writes it; the window reads
//! its notices (`xiox_app::tray::recent_alerts`).

use crate::disks::DiskState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use xiox_app::tray::ALERTS_KEPT;
use xiox_model::{Alert, path_key};
use xiox_observer::Baseline;

/// How long the baseline of a project no longer a candidate is kept.
const KEPT_MS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct State {
    pub disks_at: i64,
    pub discovered_at: i64,
    pub checked_at: i64,
    /// The last automatic cleaning; `0` while it was never switched on.
    pub cleaned_at: i64,
    /// By drive letter.
    pub disks: BTreeMap<String, DiskState>,
    /// The projects to watch, as the last discovery found them.
    pub candidates: Vec<PathBuf>,
    /// By `path_key`.
    pub projects: BTreeMap<String, Watched>,
    /// Oldest first.
    pub alerts: Vec<Alert>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Watched {
    /// When it was last checked, or tried.
    pub at: i64,
    pub baseline: Option<Baseline>,
    /// The worktrees of the project when the baseline was taken.
    pub trees: Option<u32>,
}

impl State {
    /// Empty without a file that reads.
    pub fn load(path: &Path) -> State {
        std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    /// Written beside and renamed over: a crash halfway leaves the old file whole.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, serde_json::to_string(self)?)?;
        std::fs::rename(&temp, path)
    }

    pub fn push(&mut self, alerts: impl IntoIterator<Item = Alert>) {
        self.alerts.extend(alerts);
        let extra = self.alerts.len().saturating_sub(ALERTS_KEPT);
        self.alerts.drain(..extra);
    }

    /// The projects found by a discovery. An empty one changes nothing: it is what a failed session listing gives. A
    /// project no longer a candidate (deleted, moved, not used lately) keeps its baseline for a week, then is forgotten.
    pub fn set_candidates(&mut self, candidates: Vec<PathBuf>, now_ms: i64) {
        if candidates.is_empty() {
            return;
        }
        let keys: HashSet<String> = candidates.iter().map(|c| path_key(c)).collect();
        self.projects.retain(|key, watched| keys.contains(key) || now_ms.saturating_sub(watched.at) <= KEPT_MS);
        self.candidates = candidates;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(n: i64) -> Alert {
        Alert { at_ms: n, title: "t".into(), text: "x".into() }
    }

    #[test]
    fn a_broken_or_missing_file_is_an_empty_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sentinel.json");
        assert_eq!(State::load(&path), State::default());
        std::fs::write(&path, "{nonsense").unwrap();
        assert_eq!(State::load(&path), State::default());
    }

    #[test]
    fn the_state_comes_back_and_the_window_reads_its_notices() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("local").join("Xiox");
        let path = user.join(xiox_app::tray::STATE_FILE);
        let mut state = State { disks_at: 7, ..Default::default() };
        state.set_candidates(vec![PathBuf::from(r"D:\p")], 0);
        state.projects.insert(r"d:\p".into(), Watched { at: 3, baseline: Some(Baseline::from([("k".into(), Some(1))])), trees: Some(1) });
        state.push([alert(1), alert(2)]);
        state.save(&path).unwrap();
        assert_eq!(State::load(&path), state);
        assert_eq!(xiox_app::tray::recent_alerts(&user), [alert(2), alert(1)]);
    }

    #[test]
    fn only_the_last_fifty_notices_stay() {
        let mut state = State::default();
        state.push((0..60).map(alert));
        assert_eq!((state.alerts.len(), state.alerts[0].at_ms), (50, 10));
    }

    #[test]
    fn a_project_no_longer_a_candidate_is_forgotten_after_a_week() {
        let mut state = State::default();
        state.projects.insert(r"d:\gone".into(), Watched::default());
        state.projects.insert(r"d:\kept".into(), Watched::default());
        state.set_candidates(vec![PathBuf::from(r"D:\Kept")], KEPT_MS);
        assert_eq!(state.projects.len(), 2, "not yet a week");
        state.set_candidates(vec![PathBuf::from(r"D:\Kept")], KEPT_MS + 1);
        assert_eq!(state.projects.keys().collect::<Vec<_>>(), [r"d:\kept"]);
    }

    #[test]
    fn an_empty_discovery_changes_nothing() {
        let mut state = State::default();
        state.set_candidates(vec![PathBuf::from(r"D:\p")], 0);
        state.projects.insert(r"d:\p".into(), Watched::default());
        state.set_candidates(Vec::new(), 2 * KEPT_MS);
        assert_eq!((state.candidates.len(), state.projects.len()), (1, 1));
    }
}

//! The backend of the debug window on fixtures (`XIOX_UI_FAKE=1`, debug builds only): a Rust port of
//! the state machine in the header of `apps/desktop/src/mockmodel.ts`, served over
//! `apps/desktop/fixtures/views.json`. It never reaches the engine: no state of the engine, no
//! worker, no file, no system call. `apps/desktop/fixtures/intent-script.json` is replayed against it
//! by the tests, as the TypeScript mock replays it.
//!
//! A VIEW is a fixture state (`cleanup:analyzed`...). The model holds, per section, the name of the
//! current state, a revision counter and a few memories. Fixture states are fixed copies: a toggle,
//! a `selectAll` or an ack changes the view it was made in and nothing else (but the check of the
//! box rows, `group` and `header`, which are counted again from the rows they cover).

use crate::backend::Backend;
use crate::error::CmdResult;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;
use xiox_app::tray::{AutoClean, SentinelSettings};
use xiox_core::notify::SectionId;
use xiox_core::pump::ViewSink;
use xiox_core::view::*;

/// The fixture file the page's mock serves too.
const FIXTURE: &str = include_str!("../../fixtures/views.json");

/// How often a running fake job moves (the real engine wakes the page when its worker speaks).
const TICK_MS: u64 = 200;
/// Ticks a fake job shows its fraction for before it lands (`TICKS` of the mock).
const TICKS: u32 = 3;

const SECTIONS: [SectionId; 5] = [
    SectionId::Cleanup,
    SectionId::Registry,
    SectionId::Developers,
    SectionId::Storage,
    SectionId::Programs,
];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    pub app: AppInfo,
    pub about: AboutView,
    pub sentinel: SentinelView,
    pub views: BTreeMap<SectionId, BTreeMap<String, SectionView>>,
}

// ---------- the tables of the machine (mockmodel.ts header) ----------

fn initial(s: SectionId) -> &'static str {
    match s {
        SectionId::Cleanup
        | SectionId::Registry
        | SectionId::Developers
        | SectionId::Storage
        | SectionId::Programs => "idle",
    }
}

/// Where `cancel` and `closeDialog` fall back when nothing was recorded.
fn home(s: SectionId) -> &'static str {
    match s {
        SectionId::Cleanup | SectionId::Registry => "analyzed",
        SectionId::Developers => "projects",
        SectionId::Storage => "highlights",
        SectionId::Programs => "desktop",
    }
}

/// The states a dialog can be opened from.
fn analyzed(s: SectionId) -> &'static [&'static str] {
    match s {
        SectionId::Cleanup | SectionId::Registry => &["analyzed"],
        SectionId::Developers => &["projects", "worktrees", "copies", "sessions"],
        SectionId::Storage => &[],
        SectionId::Programs => &["desktop", "store"],
    }
}

const DEV_CATEGORIES: [&str; 4] = ["projects", "worktrees", "copies", "sessions"];
const STORAGE_VIEWS: [&str; 4] = ["highlights", "drive", "drive-d", "highlight-folder"];
/// The lists of Programs, and the states its Analyze starts from.
const PROGRAM_LISTS: [&str; 3] = ["desktop", "store", "installs"];

/// The state a busy state lands on after its ticks; `None`: the state is not busy.
fn lands(s: SectionId, state: &str) -> Option<&'static str> {
    match (s, state) {
        (SectionId::Cleanup, "analyzing") => Some("analyzed"),
        (SectionId::Cleanup, "cleaning") => Some("report"),
        (SectionId::Registry, "scanning") => Some("analyzed"),
        (SectionId::Registry, "fixing") => Some("fixed"),
        (SectionId::Developers, "analyzing") => Some("projects"),
        (SectionId::Developers, "cleaning") => Some("report"),
        (SectionId::Storage, "analyzing") => Some("highlights"),
        (SectionId::Programs, "listing") => Some("desktop"),
        (SectionId::Programs, "checking" | "uninstalling") => Some("review"),
        (SectionId::Programs, "removing") => Some("report"),
        _ => None,
    }
}

fn analyze_busy(s: SectionId) -> &'static str {
    match s {
        SectionId::Cleanup | SectionId::Developers | SectionId::Storage => "analyzing",
        SectionId::Registry => "scanning",
        SectionId::Programs => "listing",
    }
}

/// The intent that starts the section's analysis.
fn analyze_kind(s: SectionId) -> &'static str {
    match s {
        SectionId::Cleanup | SectionId::Developers | SectionId::Storage | SectionId::Programs => {
            "analyze"
        }
        SectionId::Registry => "scan",
    }
}

/// Where a report is closed to (the section is released): `None` = Home.
fn empty(s: SectionId) -> Option<&'static str> {
    match s {
        SectionId::Cleanup | SectionId::Developers => Some("idle"),
        _ => None,
    }
}

/// A cancelled analysis drops its selection. Other jobs can return to their previous page.
fn cancel_to(s: SectionId, state: &str) -> Option<&'static str> {
    match (s, state) {
        (SectionId::Cleanup, "analyzing") => Some("interrupted"),
        (SectionId::Developers, "analyzing") => Some("idle"),
        (SectionId::Cleanup | SectionId::Developers, "cleaning") => Some("cancelled"),
        _ => None,
    }
}

fn open_kind(s: SectionId) -> &'static str {
    match s {
        SectionId::Registry => "openFix",
        _ => "openConfirm",
    }
}

fn dialog_state(s: SectionId) -> &'static str {
    match s {
        SectionId::Registry => "backup",
        _ => "confirm",
    }
}

/// What it takes to run: the dialog state, the dialog button and the busy state it starts.
struct Run {
    from: &'static str,
    button: &'static str,
    busy: &'static str,
}

fn run_rule(s: SectionId, kind: &str, intent: &Value) -> Option<Run> {
    match (s, kind) {
        (SectionId::Cleanup, "confirm") => Some(Run {
            from: "confirm",
            button: "continue",
            busy: "cleaning",
        }),
        (SectionId::Registry, "fix") => {
            let backup = intent["backup"].as_bool().unwrap_or(false);
            Some(Run {
                from: "backup",
                button: if backup { "backup" } else { "nobackup" },
                busy: "fixing",
            })
        }
        (SectionId::Developers, "confirm") => Some(Run {
            from: "confirm",
            button: "clean",
            busy: "cleaning",
        }),
        (SectionId::Developers, "permanent") => Some(Run {
            from: "shortfall",
            button: "permanent",
            busy: "cleaning",
        }),
        _ => None,
    }
}

/// A row that a group box or «select all» may change: an item or a child, enabled, with a check, and not a
/// `caution` one (a blocked row is not enabled).
fn eligible(r: &RowView) -> bool {
    matches!(r.kind, RowKind::Item | RowKind::Child)
        && r.enabled
        && r.check != Check::None
        && !matches!(r.level, Some(LevelView::Caution | LevelView::Danger))
}

/// A row with a box over other rows: a category (`group`) or a sub-heading (`header`).
fn is_box(r: &RowView) -> bool {
    matches!(r.kind, RowKind::Group | RowKind::Header)
}

/// The indexes of the rows the box row at `at` may change: after it, up to the next group row (a sub-heading: also
/// the next sub-heading that is not inside it, as a folder of the projects' tree is inside the folder its `parent` names).
fn box_rows(rows: &[RowView], at: usize) -> Vec<usize> {
    let header = rows[at].kind == RowKind::Header;
    let mut inside = vec![rows[at].id.as_str()];
    let after = &rows[at + 1..];
    let end = after
        .iter()
        .position(|r| {
            if r.kind == RowKind::Group {
                return true;
            }
            if !(header && r.kind == RowKind::Header) {
                return false;
            }
            let nested = r.parent.as_deref().is_some_and(|p| inside.contains(&p));
            if nested {
                inside.push(&r.id);
            }
            !nested
        })
        .unwrap_or(after.len());
    (at + 1..at + 1 + end)
        .filter(|&i| eligible(&rows[i]))
        .collect()
}

fn tally(checks: &[Check]) -> Check {
    if checks.is_empty() {
        Check::None
    } else if checks.iter().all(|c| *c == Check::On) {
        Check::On
    } else if checks.iter().all(|c| *c == Check::Off) {
        Check::Off
    } else {
        Check::Mixed
    }
}

/// The check of every box row, counted again from the rows it covers (a parent row is not recounted:
/// the engine's own figures stay).
fn recount(view: &mut SectionView) {
    let rows = &mut view.rows;
    for at in 0..rows.len() {
        if is_box(&rows[at]) {
            let checks: Vec<Check> = box_rows(rows, at).iter().map(|&i| rows[i].check).collect();
            rows[at].check = tally(&checks);
        }
    }
    if let Some(direct) = view.actions.iter_mut().find(|a| a.id == "analyzeAndClean") {
        direct.enabled = rows.iter().any(|r| r.check == Check::On && eligible(r))
            && !rows.iter().any(|r| {
                r.check == Check::On && matches!(r.level, Some(LevelView::Caution | LevelView::Danger))
            });
    }
}

// ---------- the model ----------

pub struct FakeModel {
    app: AppInfo,
    about: AboutView,
    sentinel: SentinelView,
    remembered: usize,
    /// A working copy: toggles and acks change it, the fixture stays as loaded.
    work: BTreeMap<SectionId, BTreeMap<String, SectionView>>,
    state: BTreeMap<SectionId, String>,
    revs: BTreeMap<SectionId, u64>,
    /// Where `closeDialog` and `cancel` go back to; none = Home.
    back: BTreeMap<SectionId, String>,
    ticks: BTreeMap<SectionId, u32>,
    clean_after_analysis: bool,
    storage_branches: BTreeSet<String>,
    developer_drive: Option<char>,
}

impl FakeModel {
    pub fn new(f: Fixture) -> Result<FakeModel, String> {
        let mut state = BTreeMap::new();
        for s in SECTIONS {
            let name = initial(s);
            if !f.views.get(&s).is_some_and(|v| v.contains_key(name)) {
                return Err(format!("the fixture has no {s:?}:{name}"));
            }
            state.insert(s, name.to_string());
        }
        Ok(FakeModel {
            app: f.app,
            about: f.about,
            sentinel: f.sentinel,
            remembered: 0,
            work: f.views,
            state,
            revs: SECTIONS.iter().map(|s| (*s, 0)).collect(),
            back: BTreeMap::new(),
            ticks: SECTIONS.iter().map(|s| (*s, 0)).collect(),
            clean_after_analysis: false,
            storage_branches: BTreeSet::new(),
            developer_drive: None,
        })
    }

    /// The embedded fixture.
    pub fn load() -> Result<FakeModel, String> {
        let fixture: Fixture =
            serde_json::from_str(FIXTURE).map_err(|e| format!("the fixture does not read: {e}"))?;
        FakeModel::new(fixture)
    }

    pub fn app_info(&self) -> AppInfo {
        self.app.clone()
    }

    pub fn about(&self) -> AboutView {
        self.about.clone()
    }

    pub fn sentinel(&self) -> SentinelView {
        self.sentinel.clone()
    }

    pub fn set_autoclean(&mut self, chosen: AutoClean) -> SentinelView {
        self.sentinel.auto = chosen;
        self.sentinel.clone()
    }

    /// The fake keeps the choice in memory: no file, no process.
    pub fn set_sentinel(&mut self, settings: SentinelSettings) -> SentinelView {
        self.sentinel.in_tray = settings.in_tray;
        self.sentinel.start_with_windows = settings.start_with_windows;
        self.sentinel.watch = settings.watch;
        self.sentinel.record_installs = settings.record_installs;
        self.sentinel.clone()
    }

    pub fn confirmations(&self) -> ConfirmationsView {
        ConfirmationsView {
            remembered: self.remembered,
        }
    }

    pub fn reset_confirmations(&mut self) -> ConfirmationsView {
        self.remembered = 0;
        self.confirmations()
    }

    /// Opens a section: its current view.
    pub fn show(&mut self, s: SectionId) -> SectionView {
        self.stamp(s)
    }

    pub fn view(&mut self, s: SectionId) -> SectionView {
        self.stamp(s)
    }

    /// The name of the fixture state a section is in.
    #[cfg(test)]
    pub fn state_of(&self, s: SectionId) -> &str {
        &self.state[&s]
    }

    /// Applies one intent by the transition table and returns the section's new view. An intent that
    /// is refused or does not apply is IGNORED: same state, new rev. `intent` is the JSON the page
    /// sends (the typed intents of the contract, serialized).
    pub fn intent(&mut self, s: SectionId, intent: &Value) -> SectionView {
        self.apply(s, intent);
        self.stamp(s)
    }

    /// What a worker would push on its own: one view for every section whose job moved.
    pub fn tick(&mut self) -> Vec<SectionView> {
        let mut pushed = Vec::new();
        for s in SECTIONS {
            let Some(landing) = lands(s, &self.state[&s]) else {
                continue;
            };
            let ticks = self.ticks.entry(s).or_insert(0);
            *ticks += 1;
            if *ticks > TICKS {
                let landing = if s == SectionId::Cleanup && self.clean_after_analysis {
                    "cleaning"
                } else {
                    landing
                };
                self.go_to(s, landing);
            }
            pushed.push(self.stamp(s));
        }
        pushed
    }

    /// Jumps a section to one of its fixture states (the replay's lever, as the mock's `go`).
    #[cfg(test)]
    pub fn go(&mut self, s: SectionId, state: &str) -> SectionView {
        self.go_to(s, state);
        self.back.remove(&s);
        self.stamp(s)
    }

    /// The text `Save as text…` would write: the report on screen, when it can be saved.
    pub fn report_text(&self, s: SectionId) -> Option<String> {
        let report = self.current(s).report.as_ref().filter(|r| r.can_save)?;
        Some(format!(
            "{}\nSample report for the window on fixtures.\n",
            report.title
        ))
    }

    /// `Save as text…` came to `text`: the report on screen says so (the working copy keeps it until
    /// the report goes).
    pub fn set_saved(&mut self, s: SectionId, text: String, ok: bool) -> SectionView {
        if let Some(report) = self.current_mut(s).report.as_mut().filter(|r| r.can_save) {
            report.saved = Some(SavedView { text, ok });
        }
        self.stamp(s)
    }

    /// [`FakeModel::set_saved`] only if the report on screen is still `serialized`.
    pub fn set_saved_if(
        &mut self,
        s: SectionId,
        serialized: &str,
        text: String,
        ok: bool,
    ) -> SectionView {
        if self.report_text(s).as_deref() == Some(serialized) {
            self.set_saved(s, text, ok)
        } else {
            self.view(s)
        }
    }

    fn current(&self, s: SectionId) -> &SectionView {
        &self.work[&s][&self.state[&s]]
    }

    fn current_mut(&mut self, s: SectionId) -> &mut SectionView {
        let name = self.state[&s].clone();
        self.work
            .get_mut(&s)
            .and_then(|v| v.get_mut(&name))
            .expect("the current state is in the fixture")
    }

    fn stamp(&mut self, s: SectionId) -> SectionView {
        let rev = self.revs.entry(s).or_insert(0);
        *rev += 1;
        let rev = *rev;
        let state = self.state[&s].clone();
        let mut view = self.current(s).clone();
        view.rev = rev;
        if let Some(job) = view.job.as_mut().filter(|_| lands(s, &state).is_some()) {
            job.fraction = self.ticks[&s].min(TICKS) as f32 / TICKS as f32;
        }
        if s == SectionId::Developers {
            // The fixture places every project on D: and keeps the session store on C:.
            view.drive = self.developer_drive;
            if self
                .developer_drive
                .is_some_and(|drive| drive != self.fixture_developer_drive())
                && !view.rows.is_empty()
            {
                view.rows.clear();
                view.bulk = false;
                if let Some(clean) = view.actions.iter_mut().find(|action| action.id == "clean") {
                    clean.enabled = false;
                }
                view.empty = Some(EmptyView {
                    title: view.title.clone(),
                    text: "No results on this drive. Choose another drive or All drives.".into(),
                });
                view.status.text.clear();
                view.footer = None;
            }
        }
        if s == SectionId::Storage && state == "drive" {
            let parents: BTreeSet<_> = view
                .rows
                .iter()
                .filter_map(|row| row.parent.clone())
                .collect();
            let mut open = BTreeSet::new();
            view.rows.retain_mut(|row| {
                if row
                    .parent
                    .as_ref()
                    .is_some_and(|parent| !open.contains(parent))
                {
                    return false;
                }
                if parents.contains(&row.id) {
                    let expanded = self.storage_branches.contains(&row.id);
                    row.expanded = Some(expanded);
                    if expanded {
                        open.insert(row.id.clone());
                    }
                }
                true
            });
        }
        view
    }

    fn is_busy(&self, s: SectionId) -> bool {
        lands(s, &self.state[&s]).is_some()
    }

    /// A job runs, a dialog is open or a report is on screen: selection and new jobs are refused.
    fn frozen(&self, s: SectionId) -> bool {
        let view = self.current(s);
        self.is_busy(s) || view.dialog.is_some() || view.report.is_some()
    }

    fn go_to(&mut self, s: SectionId, state: &str) {
        assert!(
            self.work[&s].contains_key(state),
            "no state {state} for {s:?}"
        );
        self.state.insert(s, state.to_string());
        if s == SectionId::Cleanup {
            self.clean_after_analysis = false;
        }
        self.ticks.insert(s, 0);
        // Arriving on a report: it starts unsaved.
        if let Some(report) = self.current_mut(s).report.as_mut() {
            report.saved = None;
        }
    }

    fn action_enabled(&self, s: SectionId, id: &str) -> bool {
        self.current(s)
            .actions
            .iter()
            .any(|a| a.id == id && a.enabled)
    }

    fn fixture_developer_drive(&self) -> char {
        if self.state[&SectionId::Developers] == "sessions" {
            'C'
        } else {
            'D'
        }
    }

    fn apply(&mut self, s: SectionId, intent: &Value) {
        let here = self.state[&s].clone();
        let kind = intent["kind"].as_str().unwrap_or("");
        if s == SectionId::Programs {
            self.apply_programs(&here, kind, intent);
            return;
        }
        if s == SectionId::Developers && matches!(kind, "toggle" | "selectAll" | "openConfirm") {
            let expected = intent["drive"]
                .as_str()
                .and_then(|letter| letter.parse::<char>().ok());
            if expected != self.developer_drive
                || expected.is_some_and(|drive| drive != self.fixture_developer_drive())
            {
                return;
            }
        }
        if s == SectionId::Cleanup && kind == "analyzeAndClean" {
            if !self.frozen(s) && self.action_enabled(s, kind) {
                self.go_to(s, "analyzing");
                self.clean_after_analysis = true;
            }
        } else if kind == analyze_kind(s) {
            if self.is_busy(s) || self.current(s).dialog.is_some() {
                return; // a report does not stop it
            }
            self.back.insert(s, here);
            self.go_to(s, analyze_busy(s));
        } else if kind == "setDrive" && s == SectionId::Developers {
            if !self.frozen(s) {
                self.developer_drive = intent["letter"]
                    .as_str()
                    .and_then(|letter| letter.parse().ok());
            }
        } else if kind == "select" && s == SectionId::Developers {
            if self.frozen(s) {
                return;
            }
            let category = intent["category"].as_str().unwrap_or("");
            if DEV_CATEGORIES.contains(&here.as_str()) && DEV_CATEGORIES.contains(&category) {
                self.go_to(s, category);
            }
        } else if kind == "select" && s == SectionId::Storage {
            if self.frozen(s) {
                return;
            }
            let next = match intent["target"].as_str() {
                Some("highlights") => "highlights",
                Some("drive:C") => "drive",
                Some("drive:D") => "drive-d",
                _ => return,
            };
            if STORAGE_VIEWS.contains(&here.as_str()) {
                self.go_to(s, next);
            }
        } else if s == SectionId::Storage
            && here == "highlights"
            && kind == "explore"
            && intent["row"] == "hl:downloads"
        {
            self.go_to(s, "highlight-folder");
        } else if s == SectionId::Storage && here == "highlight-folder" && kind == "up" {
            self.go_to(s, "highlights");
        } else if kind == "setExpanded" && s == SectionId::Storage && here == "drive" {
            let Some(id) = intent["row"].as_str() else {
                return;
            };
            if !self
                .current(s)
                .rows
                .iter()
                .any(|row| row.parent.as_deref() == Some(id))
            {
                return;
            }
            match intent["open"].as_bool() {
                Some(true) => {
                    self.storage_branches.insert(id.to_owned());
                }
                Some(false) => {
                    self.storage_branches.remove(id);
                }
                None => {}
            }
        } else if kind == "toggle" {
            if !self.frozen(s) {
                self.toggle(s, intent["row"].as_str().unwrap_or(""));
            }
        } else if kind == "selectAll" {
            if !self.frozen(s) && self.current(s).bulk {
                self.select_all(s, intent["on"].as_bool().unwrap_or(false));
            }
        } else if kind == open_kind(s) {
            let action = if s == SectionId::Registry {
                "fix"
            } else {
                "clean"
            };
            if !analyzed(s).contains(&here.as_str()) || !self.action_enabled(s, action) {
                return;
            }
            self.back.insert(s, here);
            self.go_to(s, dialog_state(s));
            self.reset_ack(s);
        } else if kind == "setAck" && (s == SectionId::Developers || s == SectionId::Cleanup) {
            self.set_ack(s, intent["on"].as_bool().unwrap_or(false));
        } else if kind == "setRemember" && (s == SectionId::Developers || s == SectionId::Cleanup) {
            self.set_remember(s, intent["on"].as_bool().unwrap_or(false));
        } else if run_rule(s, kind, intent).is_some() {
            self.run(s, kind, intent);
        } else if kind == "closeDialog" {
            let view = self.current(s);
            if view.dialog.is_none() && view.report.is_none() {
                return;
            }
            if view.report.is_some() {
                // A report is closed by releasing the section: the analysis is gone, the section is empty.
                self.back.remove(&s);
                self.go_to(s, empty(s).unwrap_or(home(s)));
                return;
            }
            let to = self
                .back
                .get(&s)
                .cloned()
                .unwrap_or_else(|| home(s).to_string());
            self.go_to(s, &to);
        } else if kind == "cancel" {
            if !self.is_busy(s) {
                return;
            }
            match cancel_to(s, &here) {
                Some(to) => {
                    self.back.remove(&s); // the analysis is dropped: nothing to go back to
                    self.go_to(s, to);
                }
                None => {
                    let to = self
                        .back
                        .get(&s)
                        .cloned()
                        .unwrap_or_else(|| home(s).to_string());
                    self.go_to(s, &to);
                }
            }
        }
    }

    /// The machine of Programs (`mockmodel.ts` header, PROGRAMS).
    fn apply_programs(&mut self, here: &str, kind: &str, intent: &Value) {
        let s = SectionId::Programs;
        let row = intent["row"].as_str().unwrap_or("");
        let listed = |m: &FakeModel| m.current(s).rows.iter().any(|r| r.id == row);
        let button = |m: &FakeModel, id: &str| {
            m.current(s)
                .dialog
                .as_ref()
                .is_some_and(|d| d.buttons.iter().any(|b| b.id == id && b.enabled))
        };
        match kind {
            "analyze" => {
                if here != "idle" && !PROGRAM_LISTS.contains(&here) {
                    return;
                }
                self.back.insert(s, here.to_string());
                self.go_to(s, "listing");
            }
            "select" => {
                let category = intent["category"].as_str().unwrap_or("");
                if PROGRAM_LISTS.contains(&here) && PROGRAM_LISTS.contains(&category) {
                    self.go_to(s, category);
                }
            }
            "openConfirm" => {
                let force = intent["force"].as_bool().unwrap_or(false);
                if !analyzed(s).contains(&here)
                    || !self.action_enabled(s, "uninstall")
                    || !listed(self)
                    || (force && here == "store")
                {
                    return;
                }
                self.back.insert(s, here.to_string());
                self.go_to(s, dialog_state(s));
            }
            "review" => {
                if here == "installs" && listed(self) {
                    self.go_to(s, "checking");
                }
            }
            "deleteLog" => {
                if here == "installs" && listed(self) {
                    self.current_mut(s).rows.retain(|r| r.id != row);
                }
            }
            "toggle" => {
                if here == "review" {
                    self.toggle(s, row);
                }
            }
            "selectAll" => {
                if here == "review" && self.current(s).bulk {
                    self.select_all(s, intent["on"].as_bool().unwrap_or(false));
                }
            }
            "openRemove" => {
                if here == "review" && self.action_enabled(s, "remove") {
                    self.go_to(s, "remove");
                }
            }
            "confirm" => {
                if here == "confirm" && button(self, "uninstall") {
                    self.go_to(s, "uninstalling");
                } else if here == "remove" && button(self, "remove") {
                    self.go_to(s, "removing");
                }
            }
            "closeDialog" => match here {
                "confirm" => {
                    let to = self.back.get(&s).cloned().unwrap_or_else(|| home(s).to_string());
                    self.go_to(s, &to);
                }
                "remove" => self.go_to(s, "review"),
                "review" | "report" => {
                    self.back.remove(&s);
                    self.go_to(s, "listing");
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// A row's check goes on <-> off (mixed -> on). A box row (`group`, `header`) ticks (or, when it was on, clears)
    /// the eligible rows it covers. Afterwards the box rows are counted again.
    fn toggle(&mut self, s: SectionId, id: &str) {
        let rows = &mut self.current_mut(s).rows;
        let Some(at) = rows.iter().position(|r| r.id == id) else {
            return;
        };
        if !rows[at].enabled || rows[at].check == Check::None {
            return;
        }
        if is_box(&rows[at]) {
            let to = if rows[at].check == Check::On {
                Check::Off
            } else {
                Check::On
            };
            for i in box_rows(rows, at) {
                rows[i].check = to;
            }
        } else {
            rows[at].check = if rows[at].check == Check::On {
                Check::Off
            } else {
                Check::On
            };
        }
        recount(self.current_mut(s));
    }

    /// Every eligible row of the view goes on when `on` is true (caution and blocked rows stay);
    /// when `on` is false every enabled ticked row goes off, including caution rows.
    fn select_all(&mut self, s: SectionId, on: bool) {
        let rows = &mut self.current_mut(s).rows;
        let to = if on { Check::On } else { Check::Off };
        for r in rows.iter_mut().filter(|r| {
            if on {
                eligible(r)
            } else {
                matches!(r.kind, RowKind::Item | RowKind::Child)
                    && r.enabled
                    && r.check != Check::None
            }
        }) {
            r.check = to;
        }
        recount(self.current_mut(s));
    }

    fn set_ack(&mut self, s: SectionId, on: bool) {
        let Some(dialog) = self.current_mut(s).dialog.as_mut() else {
            return;
        };
        if dialog.ack.is_none() {
            return;
        }
        dialog.ack = Some(on);
        if let Some(primary) = dialog.buttons.iter_mut().find(|b| b.primary) {
            primary.enabled = on;
        }
    }

    fn set_remember(&mut self, s: SectionId, on: bool) {
        let Some(dialog) = self.current_mut(s).dialog.as_mut() else {
            return;
        };
        if dialog.remember.is_none() {
            return;
        }
        dialog.remember = Some(on);
    }

    /// A dialog that opens again must not start pre-checked.
    fn reset_ack(&mut self, s: SectionId) {
        let Some(dialog) = self.current_mut(s).dialog.as_mut() else {
            return;
        };
        if dialog.remember.is_some() {
            dialog.remember = Some(false);
        }
        if dialog.ack.is_none() {
            return;
        }
        dialog.ack = Some(false);
        if let Some(primary) = dialog.buttons.iter_mut().find(|b| b.primary) {
            primary.enabled = false;
        }
    }

    fn run(&mut self, s: SectionId, kind: &str, intent: &Value) {
        let Some(rule) = run_rule(s, kind, intent) else {
            return;
        };
        if self.state[&s] != rule.from {
            return;
        }
        let remember_count = match self.current(s).dialog.as_ref() {
            Some(d)
                if d.buttons.iter().any(|b| b.id == rule.button && b.enabled)
                    && d.ack != Some(false) =>
            {
                if d.remember == Some(true) {
                    d.rows.len().max(1)
                } else {
                    0
                }
            }
            _ => return,
        };
        self.remembered += remember_count;
        // `back` stays what it was when the dialog opened; a cancelled clean forgets it.
        self.go_to(s, rule.busy);
    }
}

// ---------- the backend ----------

pub struct FakeBackend {
    model: Mutex<FakeModel>,
    sink: Arc<dyn ViewSink>,
}

impl FakeBackend {
    /// The fake backend, with its ticker: every 200 ms the running fake jobs move and the views are
    /// pushed to `sink`. The ticker stops when the backend is dropped.
    pub fn start(sink: Arc<dyn ViewSink>) -> Result<Arc<FakeBackend>, String> {
        let backend = Arc::new(FakeBackend {
            model: Mutex::new(FakeModel::load()?),
            sink,
        });
        let weak: Weak<FakeBackend> = Arc::downgrade(&backend);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(TICK_MS));
                let Some(b) = weak.upgrade() else { break };
                let views = b.model().tick();
                for v in views {
                    b.sink.send(&v);
                }
            }
        });
        Ok(backend)
    }

    fn model(&self) -> MutexGuard<'_, FakeModel> {
        self.model.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn intent(&self, s: SectionId, i: &impl Serialize) -> CmdResult<SectionView> {
        let json = serde_json::to_value(i).expect("an intent serializes");
        Ok(self.model().intent(s, &json))
    }
}

impl Backend for FakeBackend {
    fn app_info(&self) -> AppInfo {
        self.model().app_info()
    }

    fn about(&self) -> AboutView {
        self.model().about()
    }

    fn sentinel(&self) -> SentinelView {
        self.model().sentinel()
    }

    fn sentinel_set(&self, settings: SentinelSettings) -> CmdResult<SentinelView> {
        Ok(self.model().set_sentinel(settings))
    }

    fn autoclean_set(&self, chosen: AutoClean) -> CmdResult<SentinelView> {
        Ok(self.model().set_autoclean(chosen))
    }

    fn confirmations(&self) -> ConfirmationsView {
        self.model().confirmations()
    }

    fn confirmations_reset(&self) -> CmdResult<ConfirmationsView> {
        Ok(self.model().reset_confirmations())
    }

    fn show(&self, s: SectionId) -> SectionView {
        self.model().show(s)
    }

    fn view(&self, s: SectionId) -> SectionView {
        self.model().view(s)
    }

    fn cleanup(&self, i: CleanupIntent) -> CmdResult<SectionView> {
        self.intent(SectionId::Cleanup, &i)
    }

    fn registry(&self, i: RegistryIntent) -> CmdResult<SectionView> {
        self.intent(SectionId::Registry, &i)
    }

    fn developers(&self, i: DevIntent) -> CmdResult<SectionView> {
        self.intent(SectionId::Developers, &i)
    }

    fn storage(&self, i: StorageIntent) -> CmdResult<SectionView> {
        self.intent(SectionId::Storage, &i)
    }

    fn programs(&self, i: ProgramsIntent) -> CmdResult<SectionView> {
        self.intent(SectionId::Programs, &i)
    }

    /// The fixtures have no extra folder to add: the view stays as it is.
    fn add_root(&self, _dir: PathBuf) -> CmdResult<SectionView> {
        Ok(self.model().view(SectionId::Developers))
    }

    fn report_text(&self, s: SectionId) -> Option<String> {
        self.model().report_text(s)
    }

    fn set_saved_if(&self, s: SectionId, serialized: &str, text: String, ok: bool) -> SectionView {
        self.model().set_saved_if(s, serialized, text, ok)
    }

    fn is_fake(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn model() -> FakeModel {
        FakeModel::load().expect("the embedded fixture loads")
    }

    fn intent(m: &mut FakeModel, s: SectionId, v: Value) -> SectionView {
        m.intent(s, &v)
    }

    /// Every state of the table of `mockmodel.ts`.
    const STATES: [(SectionId, &[&str]); 5] = [
        (
            SectionId::Cleanup,
            &[
                "idle",
                "analyzing",
                "analyzed",
                "interrupted",
                "confirm",
                "cleaning",
                "report",
                "cancelled",
            ],
        ),
        (
            SectionId::Registry,
            &["idle", "scanning", "analyzed", "backup", "fixing", "fixed"],
        ),
        (
            SectionId::Developers,
            &[
                "idle",
                "analyzing",
                "projects",
                "worktrees",
                "copies",
                "sessions",
                "confirm",
                "shortfall",
                "cleaning",
                "report",
                "cancelled",
            ],
        ),
        (
            SectionId::Storage,
            &["idle", "analyzing", "highlights", "drive"],
        ),
        (
            SectionId::Programs,
            &[
                "idle",
                "listing",
                "desktop",
                "store",
                "installs",
                "checking",
                "confirm",
                "uninstalling",
                "review",
                "remove",
                "removing",
                "report",
            ],
        ),
    ];

    /// Where two JSON values first differ, as a path (the message of a failed round trip).
    fn first_difference(a: &Value, b: &Value, at: &str) -> Option<String> {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                for (k, v) in x {
                    match y.get(k) {
                        Some(w) => {
                            if let Some(d) = first_difference(v, w, &format!("{at}/{k}")) {
                                return Some(d);
                            }
                        }
                        None => return Some(format!("{at}/{k} is missing")),
                    }
                }
                y.keys()
                    .find(|k| !x.contains_key(*k))
                    .map(|k| format!("{at}/{k} is new"))
            }
            (Value::Array(x), Value::Array(y)) => {
                if x.len() != y.len() {
                    return Some(format!("{at}: {} items vs {}", x.len(), y.len()));
                }
                x.iter()
                    .zip(y)
                    .enumerate()
                    .find_map(|(i, (v, w))| first_difference(v, w, &format!("{at}/{i}")))
            }
            (Value::Number(x), Value::Number(y))
                if !(x.is_f64() && y.is_f64())
                    && !(x.is_u64() && y.is_u64())
                    && !(x.is_i64() && y.is_i64()) =>
            {
                // JavaScript writes `0` and `1` where Rust writes `0.0` and `1.0` (a fraction): the same
                // number. Integers (bytes, counts) never go through this: they are equal exactly.
                let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
                ((x - y).abs() > 1e-6).then(|| format!("{at}: {x} vs {y}"))
            }
            _ if a == b => None,
            _ => Some(format!("{at}: {a} vs {b}")),
        }
    }

    #[test]
    fn fixture_round_trips_and_holds_every_state() {
        let original: Value = serde_json::from_str(FIXTURE).unwrap();
        let fixture: Fixture = serde_json::from_value(original.clone())
            .expect("the fixture reads through the contract");
        let written = serde_json::to_value(&fixture).unwrap();
        let difference = first_difference(&original, &written, "");
        assert!(
            difference.is_none(),
            "the typed fixture writes back what it read; first difference: {}",
            difference.unwrap_or_default()
        );
        for (section, names) in STATES {
            for name in names {
                assert!(
                    fixture.views[&section].contains_key(*name),
                    "{section:?}:{name} is in the fixture"
                );
            }
            for (name, view) in &fixture.views[&section] {
                assert_eq!(view.section, section, "{section:?}:{name}");
            }
        }
        assert!(
            fixture.app.fake,
            "the fixture says the window runs on fixtures"
        );
    }

    #[test]
    fn direct_cleanup_skips_the_dialog_only_after_a_complete_analysis() {
        let mut m = model();
        let s = SectionId::Cleanup;
        let direct = json!({ "kind": "analyzeAndClean" });
        intent(&mut m, s, direct.clone());
        assert_eq!(m.state_of(s), "idle", "Cookies needs review");
        intent(&mut m, s, json!({ "kind": "toggle", "row": "native:cookies" }));
        intent(&mut m, s, direct);
        assert_eq!(m.state_of(s), "analyzing");
        for expected in ["cleaning", "report"] {
            for _ in 0..=TICKS {
                m.tick();
            }
            assert_eq!(m.state_of(s), expected);
        }
    }

    #[test]
    fn fake_analyze_ticks_then_lands_on_analyzed() {
        let mut m = model();
        let started = intent(&mut m, SectionId::Cleanup, json!({ "kind": "analyze" }));
        assert_eq!(m.state_of(SectionId::Cleanup), "analyzing");
        assert_eq!(started.job.as_ref().map(|j| j.fraction), Some(0.0));
        for third in [1.0_f32 / 3.0, 2.0 / 3.0, 1.0] {
            let pushed = m.tick();
            assert_eq!(
                pushed.iter().map(|v| v.section).collect::<Vec<_>>(),
                vec![SectionId::Cleanup]
            );
            let fraction = pushed[0].job.as_ref().expect("still busy").fraction;
            assert!((fraction - third).abs() < 1e-6, "{fraction} vs {third}");
            assert_eq!(m.state_of(SectionId::Cleanup), "analyzing");
        }
        let landed = m.tick();
        assert_eq!(m.state_of(SectionId::Cleanup), "analyzed");
        assert!(landed[0].job.is_none());
        assert!(m.tick().is_empty(), "nothing runs: nothing is pushed");
    }

    #[test]
    fn fake_cancel_returns_to_the_state_before_the_job() {
        let mut m = model();
        // A job with no state of its own to land on goes back to where it started (the page never sends a
        // `cancel` for Registry: its intent type has none; the table still holds it).
        intent(&mut m, SectionId::Registry, json!({ "kind": "scan" }));
        assert_eq!(m.state_of(SectionId::Registry), "scanning");
        intent(&mut m, SectionId::Registry, json!({ "kind": "cancel" }));
        assert_eq!(m.state_of(SectionId::Registry), "idle");
        // A cleaning ends in the cancelled report, an analysis keeps what it had, a Developers scan drops the list.
        m.go(SectionId::Developers, "cleaning");
        intent(&mut m, SectionId::Developers, json!({ "kind": "cancel" }));
        assert_eq!(m.state_of(SectionId::Developers), "cancelled");
        intent(&mut m, SectionId::Cleanup, json!({ "kind": "analyze" }));
        intent(&mut m, SectionId::Cleanup, json!({ "kind": "cancel" }));
        assert_eq!(m.state_of(SectionId::Cleanup), "interrupted");
        let refused = intent(&mut m, SectionId::Cleanup, json!({ "kind": "openConfirm" }));
        assert!(refused.dialog.is_none());
        assert!(refused.actions.iter().any(|a| a.id == "clean" && !a.enabled));
        intent(
            &mut m,
            SectionId::Developers,
            json!({ "kind": "closeDialog" }),
        );
        intent(&mut m, SectionId::Developers, json!({ "kind": "analyze" }));
        intent(&mut m, SectionId::Developers, json!({ "kind": "cancel" }));
        assert_eq!(
            m.state_of(SectionId::Developers),
            "idle",
            "a stopped Developers scan cannot be cleaned"
        );
        // Nothing busy: nothing to cancel.
        m.go(SectionId::Cleanup, "analyzed");
        intent(&mut m, SectionId::Cleanup, json!({ "kind": "cancel" }));
        assert_eq!(m.state_of(SectionId::Cleanup), "analyzed");
    }

    /// The safety rules of the table, on a fixture whose flags are loosened: the MODEL refuses, not
    /// the fixture's buttons (Review Focus 1).
    #[test]
    fn fake_confirm_needs_its_dialog_its_enabled_button_and_the_ack() {
        let mut m = model();
        // No dialog: nothing runs.
        m.go(SectionId::Cleanup, "analyzed");
        intent(&mut m, SectionId::Cleanup, json!({ "kind": "confirm" }));
        assert_eq!(m.state_of(SectionId::Cleanup), "analyzed");
        // The Developers confirmation stays while its ack box is off, even with the button forced on.
        m.go(SectionId::Developers, "projects");
        intent(
            &mut m,
            SectionId::Developers,
            json!({ "kind": "openConfirm" }),
        );
        assert_eq!(m.state_of(SectionId::Developers), "confirm");
        m.current_mut(SectionId::Developers)
            .dialog
            .as_mut()
            .unwrap()
            .buttons
            .iter_mut()
            .for_each(|b| b.enabled = true);
        intent(&mut m, SectionId::Developers, json!({ "kind": "confirm" }));
        assert_eq!(
            m.state_of(SectionId::Developers),
            "confirm",
            "the ack box is off"
        );
        intent(
            &mut m,
            SectionId::Developers,
            json!({ "kind": "permanent" }),
        );
        assert_eq!(
            m.state_of(SectionId::Developers),
            "confirm",
            "`permanent` belongs to the shortfall dialog"
        );
        intent(
            &mut m,
            SectionId::Developers,
            json!({ "kind": "setAck", "on": true }),
        );
        intent(&mut m, SectionId::Developers, json!({ "kind": "confirm" }));
        assert_eq!(m.state_of(SectionId::Developers), "cleaning");
        // A selection is frozen while it runs; the frozen section answers a toggle with the same view.
        let before = m.view(SectionId::Developers);
        let after = intent(
            &mut m,
            SectionId::Developers,
            json!({ "kind": "toggle", "row": "p:1" }),
        );
        assert_eq!(before.rows, after.rows);
    }

    #[test]
    fn fake_save_puts_the_outcome_on_the_report_and_only_there() {
        let mut m = model();
        assert_eq!(m.report_text(SectionId::Cleanup), None);
        m.go(SectionId::Cleanup, "report");
        assert!(m.report_text(SectionId::Cleanup).is_some());
        let v = m.set_saved(SectionId::Cleanup, "Report saved.".into(), true);
        assert_eq!(
            v.report.unwrap().saved,
            Some(SavedView {
                text: "Report saved.".into(),
                ok: true
            })
        );
        // Not a report: unchanged.
        m.go(SectionId::Registry, "analyzed");
        assert_eq!(m.report_text(SectionId::Registry), None);
        assert!(
            m.set_saved(SectionId::Registry, "x".into(), true)
                .report
                .is_none()
        );
    }

    /// The save notice lands only if the report on screen is the one that was written.
    #[test]
    fn fake_save_if_needs_the_same_report() {
        let mut m = model();
        m.go(SectionId::Cleanup, "report");
        let written = m.report_text(SectionId::Cleanup).unwrap();
        let v = m.set_saved_if(
            SectionId::Cleanup,
            "another report",
            "Report saved.".into(),
            true,
        );
        assert!(
            v.report.unwrap().saved.is_none(),
            "a notice for another report is dropped"
        );
        let v = m.set_saved_if(SectionId::Cleanup, &written, "Report saved.".into(), true);
        assert_eq!(
            v.report.unwrap().saved,
            Some(SavedView {
                text: "Report saved.".into(),
                ok: true
            })
        );
    }

    #[test]
    fn the_fixture_sentinel_changes_only_the_fake() {
        let mut m = model();
        let first = m.sentinel();
        assert_eq!(
            (
                first.available,
                first.in_tray,
                first.start_with_windows,
                first.watch
            ),
            (true, true, false, false)
        );
        let changed = m.set_sentinel(SentinelSettings {
            in_tray: false,
            start_with_windows: true,
            watch: true,
            record_installs: true,
        });
        assert_eq!(
            (
                changed.in_tray,
                changed.start_with_windows,
                changed.watch,
                changed.record_installs,
                changed.available
            ),
            (false, true, true, true, true)
        );
        assert_eq!(changed.alerts, first.alerts);
        assert_eq!(m.sentinel(), changed);
    }

    /// The fake is a stand-in: nothing in this file may name the engine.
    #[test]
    fn fake_never_reaches_the_engine() {
        let source = include_str!("fake.rs");
        for forbidden in [
            ["xiox_core::", "cleaner"].concat(),
            ["xiox_core::dev::", "DevState"].concat(),
            ["Co", "re::"].concat(),
        ] {
            assert!(!source.contains(&forbidden), "fake.rs names `{forbidden}`");
        }
    }

    // ---- The shared script: the same file the TypeScript mock replays.

    fn expect_matches(view: &SectionView, state: &str, want: &Value, where_: &str) {
        let obj = want.as_object().expect("expect is an object");
        for (key, v) in obj {
            match key.as_str() {
                "state" => assert_eq!(state, v.as_str().unwrap(), "{where_}: state"),
                "rev" => assert_eq!(view.rev, v.as_u64().unwrap(), "{where_}: rev"),
                "fraction" => match v.as_f64() {
                    None => assert!(view.job.is_none(), "{where_}: no job"),
                    Some(f) => {
                        let got = view
                            .job
                            .as_ref()
                            .unwrap_or_else(|| panic!("{where_}: a job"))
                            .fraction;
                        assert!(
                            (f64::from(got) - f).abs() < 1e-6,
                            "{where_}: fraction {got}"
                        );
                    }
                },
                "checks" => {
                    for (id, check) in v.as_object().unwrap() {
                        let row = view
                            .rows
                            .iter()
                            .find(|r| &r.id == id)
                            .unwrap_or_else(|| panic!("{where_}: row {id}"));
                        assert_eq!(
                            &serde_json::to_value(row.check).unwrap(),
                            check,
                            "{where_}: check {id}"
                        );
                    }
                }
                "active" => {
                    let active: Vec<&str> = view
                        .nav
                        .iter()
                        .filter(|n| n.active)
                        .map(|n| n.id.as_str())
                        .collect();
                    assert_eq!(active, vec![v.as_str().unwrap()], "{where_}: active");
                }
                "ack" => assert_eq!(
                    view.dialog.as_ref().and_then(|d| d.ack),
                    v.as_bool(),
                    "{where_}: ack"
                ),
                "primaryEnabled" => {
                    let primary = view
                        .dialog
                        .as_ref()
                        .and_then(|d| d.buttons.iter().find(|b| b.primary))
                        .map(|b| b.enabled);
                    assert_eq!(primary, v.as_bool(), "{where_}: primary");
                }
                "notices" => {
                    let texts: Vec<&str> = view.notices.iter().map(|n| n.text.as_str()).collect();
                    let want: Vec<&str> = v
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|t| t.as_str().unwrap())
                        .collect();
                    assert_eq!(texts, want, "{where_}: notices");
                }
                "dialog" => assert_eq!(
                    view.dialog.is_some(),
                    v.as_bool().unwrap(),
                    "{where_}: dialog"
                ),
                "report" => assert_eq!(
                    view.report.is_some(),
                    v.as_bool().unwrap(),
                    "{where_}: report"
                ),
                "saved" => assert_eq!(
                    view.report.as_ref().is_some_and(|r| r.saved.is_some()),
                    v.as_bool().unwrap(),
                    "{where_}: saved"
                ),
                other => panic!(
                    "{where_}: the script has an expectation this replay does not know: {other}"
                ),
            }
        }
    }

    fn section_of(v: &Value) -> SectionId {
        serde_json::from_value(v.clone()).expect("a section of the contract")
    }

    /// An intent of the script has to be one the contract has: the page can send it.
    fn check_typed(section: SectionId, intent: &Value) {
        let ok = match section {
            SectionId::Cleanup => serde_json::from_value::<CleanupIntent>(intent.clone()).is_ok(),
            SectionId::Registry => serde_json::from_value::<RegistryIntent>(intent.clone()).is_ok(),
            SectionId::Developers => serde_json::from_value::<DevIntent>(intent.clone()).is_ok(),
            SectionId::Storage => serde_json::from_value::<StorageIntent>(intent.clone()).is_ok(),
            SectionId::Programs => serde_json::from_value::<ProgramsIntent>(intent.clone()).is_ok(),
        };
        assert!(
            ok,
            "{section:?}: `{intent}` is not an intent of the contract"
        );
    }

    #[test]
    fn fake_replays_the_shared_script() {
        let script: Value =
            serde_json::from_str(include_str!("../../fixtures/intent-script.json")).unwrap();
        let mut m = model();
        let steps = script["steps"].as_array().unwrap();
        assert!(steps.len() > 100, "the script is short");
        let mut checked = 0;
        for (index, step) in steps.iter().enumerate() {
            let where_ = format!(
                "step {} ({})",
                index + 1,
                step["note"].as_str().unwrap_or("")
            );
            let op = step["op"].as_str().unwrap();
            if op == "tick" {
                let pushed = m.tick();
                let want = step["pushed"].as_array().unwrap();
                assert_eq!(
                    pushed.iter().map(|v| v.section).collect::<Vec<_>>(),
                    want.iter()
                        .map(|p| section_of(&p["section"]))
                        .collect::<Vec<_>>(),
                    "{where_}: sections pushed"
                );
                for (view, w) in pushed.iter().zip(want) {
                    let mut expect = w.clone();
                    expect.as_object_mut().unwrap().remove("section");
                    expect_matches(view, m.state_of(view.section), &expect, &where_);
                    checked += 1;
                }
                continue;
            }
            let section = section_of(&step["section"]);
            let view = match op {
                "go" => m.go(section, step["state"].as_str().unwrap()),
                "show" => m.show(section),
                "view" => m.view(section),
                // `Save as text…`: the dialog is Rust's; the model is told it went well.
                "save" => m.set_saved(section, "Report saved.".into(), true),
                "intent" => {
                    check_typed(section, &step["intent"]);
                    m.intent(section, &step["intent"])
                }
                other => panic!("{where_}: unknown op {other}"),
            };
            expect_matches(&view, m.state_of(section), &step["expect"], &where_);
            checked += 1;
        }
        assert!(checked > 100, "{checked} views checked");
    }

    /// The tauri commands go through the trait: the fake answers the same typed intents.
    #[test]
    fn the_fake_backend_answers_typed_intents() {
        struct Nowhere;
        impl ViewSink for Nowhere {
            fn send(&self, _: &SectionView) {}
        }
        let b = FakeBackend::start(Arc::new(Nowhere)).unwrap();
        assert!(b.is_fake());
        let v = b.cleanup(CleanupIntent::Analyze).unwrap();
        assert_eq!((v.section, v.job.is_some()), (SectionId::Cleanup, true));
        assert!(b.view(SectionId::Cleanup).rev > v.rev);
        assert_eq!(b.report_text(SectionId::Cleanup), None);
        assert!(b.app_info().fake);
    }

    #[test]
    fn fake_remembers_and_resets_confirmations() {
        let mut m = model();
        assert_eq!(m.confirmations(), ConfirmationsView { remembered: 0 });
        m.go(SectionId::Cleanup, "analyzed");
        let opened = intent(&mut m, SectionId::Cleanup, json!({ "kind": "openConfirm" }));
        assert_eq!(opened.dialog.as_ref().and_then(|d| d.remember), Some(false));
        let ticked = intent(
            &mut m,
            SectionId::Cleanup,
            json!({ "kind": "setRemember", "on": true }),
        );
        assert_eq!(ticked.dialog.as_ref().and_then(|d| d.remember), Some(true));
        intent(
            &mut m,
            SectionId::Cleanup,
            json!({ "kind": "setAck", "on": true }),
        );
        intent(&mut m, SectionId::Cleanup, json!({ "kind": "confirm" }));
        assert_eq!(m.state_of(SectionId::Cleanup), "cleaning");
        assert!(m.confirmations().remembered > 0);
        assert_eq!(m.reset_confirmations(), ConfirmationsView { remembered: 0 });
        m.go(SectionId::Cleanup, "analyzed");
        let reopened = intent(&mut m, SectionId::Cleanup, json!({ "kind": "openConfirm" }));
        assert_eq!(
            reopened.dialog.as_ref().and_then(|d| d.remember),
            Some(false)
        );
    }
}

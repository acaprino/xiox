//! The Programs section without a window: the programs installed on the PC (desktop programs and
//! Store apps), the installations the tray's monitor recorded, the removal of a program with its
//! own uninstaller followed by the scan of what it left behind, the review of those leftovers and
//! their removal, with an optional backup. The work is `xiox_uninstall`'s; this file is the
//! section's state, its intents and its view, with the three jobs behind a worker seam.
//!
//! The section has three stages: the LIST (one of three categories), the REVIEW of the leftovers
//! of a removal or of a recorded installation, and the REPORT of what was removed. A question
//! (before a removal, before the leftovers go) freezes what it describes, as in every section.

use crate::dev::{BUSY, DIALOG_OPEN, NOTHING_SELECTED, NO_DIALOG};
use crate::notify::{Outbox, SectionId, SharedNotifier};
use crate::sys::{fmt_count, fmt_size, plural};
use crate::view::*;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use xiox_uninstall::clean::{Cleaned, Removal};
use xiox_uninstall::leftover::Group;
use xiox_uninstall::monitor::InstallLog;
use xiox_uninstall::{Kind, Leftover, Program, Source};

// Why an intent is refused (English: the page shows them as they are).
pub const IN_REVIEW: &str = "Finish the review of the leftovers first: remove them or keep them.";
pub const NOT_IN_REVIEW: &str = "There are no leftovers to choose from.";
pub const UNKNOWN_ROW: &str = "That item is not in the list.";
pub const NOT_LISTED: &str = "Press “Find programs” first.";
pub const NO_FORCE_FOR_STORE: &str =
    "A Store app is always removed by Windows: there is no uninstaller to skip.";
pub const NOT_A_LOG: &str = "That is not a recorded installation.";

/// What the workers tell the state.
pub enum ProgMsg {
    Progress(String, f32),
    Listed(Listed),
    Review(Review),
    /// The program is still installed (its uninstaller was cancelled or failed): nothing else was done.
    Kept(String),
    Failed(String),
    Cleaned(Finished),
}

/// What is installed, and what the monitor recorded.
#[derive(Clone, Debug)]
pub struct Listed {
    pub desktop: Vec<Program>,
    /// The Store apps, or why Windows could not list them.
    pub store: Result<Vec<Program>, String>,
    pub logs: Vec<InstallLog>,
}

/// Leftovers to review: of a program just removed, or of a recorded installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub title: String,
    /// The program they are of (its name and publisher go to the history).
    pub program: Option<Program>,
    pub items: Vec<Leftover>,
    /// Why the scan stopped early, or what to know.
    pub notes: Vec<String>,
    /// The log reviewed, deleted once everything it recorded is gone.
    pub log: Option<String>,
}

/// What a removal of leftovers came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Finished {
    pub title: String,
    pub cleaned: Cleaned,
    /// Where the backup is, if one was made.
    pub backup: Option<String>,
    /// The backup was asked for and could not be made: nothing was removed.
    pub refused: Option<String>,
    /// Items that had no copy in the backup, and so were not removed.
    pub unsaved: Vec<Leftover>,
    /// Files and folders went to the Recycle Bin.
    pub recycle: bool,
    pub elapsed_ms: u64,
}

/// A removal of a program, as its worker gets it.
pub struct UninstallJob {
    pub program: Program,
    /// The programs installed now (for the shared-folder rule).
    pub all: Vec<Program>,
    pub force: bool,
    pub quiet: bool,
}

/// A removal of leftovers, as its worker gets it.
pub struct CleanJob {
    pub title: String,
    pub program: Option<Program>,
    pub items: Vec<Leftover>,
    pub backup: bool,
    pub recycle: bool,
    pub log: Option<String>,
}

/// The jobs as plain function pointers: the real ones by default, fake ones in tests.
#[derive(Clone, Copy)]
pub struct ProgramsWorkers {
    /// The lists (`true`: system components and system apps too).
    pub list: fn(bool, Outbox<ProgMsg>),
    pub uninstall: fn(UninstallJob, Outbox<ProgMsg>),
    pub review_log: fn(InstallLog, Outbox<ProgMsg>),
    pub clean: fn(CleanJob, Outbox<ProgMsg>),
    /// Forgets a recorded installation (deletes its log).
    pub forget: fn(&str) -> Result<(), String>,
}

impl ProgramsWorkers {
    pub const REAL: ProgramsWorkers = ProgramsWorkers {
        list: real::list,
        uninstall: real::uninstall,
        review_log: real::review_log,
        clean: real::clean,
        forget: real::forget,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    Listing,
    Uninstalling,
    Reviewing,
    Cleaning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Dialog {
    Uninstall { id: String, force: bool },
    Remove,
}

/// The switches of the section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switches {
    pub show_system: bool,
    pub quiet: bool,
    pub backup: bool,
    pub recycle: bool,
}

impl Default for Switches {
    fn default() -> Self {
        Switches {
            show_system: false,
            quiet: false,
            backup: true,
            recycle: true,
        }
    }
}

const PROGRAM_ROW: &str = "p:";
const LOG_ROW: &str = "l:";
const ITEM_ROW: &str = "x:";
const GROUP_ROW: &str = "g:";

pub struct ProgramsState {
    category: ProgramsCategory,
    pub switches: Switches,
    search: String,
    listed: bool,
    desktop: Vec<Program>,
    store: Vec<Program>,
    store_error: Option<String>,
    logs: Vec<InstallLog>,
    review: Option<Review>,
    report: Option<Finished>,
    dialog: Option<Dialog>,
    job: Option<(Receiver<ProgMsg>, Job)>,
    text: String,
    progress: f32,
    notice: Option<NoticeView>,
    workers: ProgramsWorkers,
}

impl Default for ProgramsState {
    fn default() -> Self {
        Self::new()
    }
}

impl ProgramsState {
    pub fn new() -> Self {
        ProgramsState {
            category: ProgramsCategory::Desktop,
            switches: Switches::default(),
            search: String::new(),
            listed: false,
            desktop: Vec::new(),
            store: Vec::new(),
            store_error: None,
            logs: Vec::new(),
            review: None,
            report: None,
            dialog: None,
            job: None,
            text: String::new(),
            progress: 0.0,
            notice: None,
            workers: ProgramsWorkers::REAL,
        }
    }

    /// The same state with other workers (tests).
    pub fn with_workers(mut self, w: ProgramsWorkers) -> Self {
        self.workers = w;
        self
    }

    /// The state with these lists, as if a listing had just ended (tests, fixtures).
    pub fn with_listed(mut self, listed: Listed) -> Self {
        self.take_listed(listed);
        self
    }

    /// The state in the review of these leftovers (tests, fixtures).
    pub fn with_review(mut self, review: Review) -> Self {
        self.review = Some(review);
        self
    }

    /// The state on this report (tests, fixtures).
    pub fn with_report(mut self, report: Finished) -> Self {
        self.report = Some(report);
        self
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn job_kind(&self) -> Option<Job> {
        self.job.as_ref().map(|(_, k)| *k)
    }

    fn take_listed(&mut self, l: Listed) {
        self.desktop = l.desktop;
        match l.store {
            Ok(store) => {
                self.store = store;
                self.store_error = None;
            }
            Err(why) => {
                self.store.clear();
                self.store_error = Some(why);
            }
        }
        self.logs = l.logs;
        self.listed = true;
    }

    fn start(
        &mut self,
        kind: Job,
        n: SharedNotifier,
        work: impl FnOnce(Outbox<ProgMsg>) + Send + 'static,
    ) {
        let (tx, rx) = channel();
        self.job = Some((rx, kind));
        self.text.clear();
        self.progress = 0.0;
        self.notice = None;
        std::thread::spawn(move || work(Outbox::new(tx, n, SectionId::Programs)));
    }

    fn start_list(&mut self, n: SharedNotifier) {
        let (work, system) = (self.workers.list, self.switches.show_system);
        self.start(Job::Listing, n, move |out| work(system, out));
    }

    /// Lists the programs the first time the section is shown.
    pub fn list_if_never(&mut self, n: SharedNotifier) {
        if !self.listed && !self.busy() && self.review.is_none() && self.report.is_none() {
            self.start_list(n);
        }
    }

    /// Drains what the worker has said so far. A worker that ends without a result ends the job
    /// with a message, never a spinner that does not stop.
    pub fn poll(&mut self) {
        let Some((rx, kind)) = &self.job else { return };
        let kind = *kind;
        let mut done = false;
        let mut gone = false;
        let mut msgs = Vec::new();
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
        for m in msgs {
            match m {
                ProgMsg::Progress(t, p) => {
                    self.text = t;
                    self.progress = p.clamp(0.0, 1.0);
                }
                ProgMsg::Listed(l) => {
                    self.take_listed(l);
                    done = true;
                }
                ProgMsg::Review(r) => {
                    self.review = Some(r);
                    done = true;
                }
                ProgMsg::Kept(why) => {
                    self.notice = Some(NoticeView {
                        tone: Tone::Warn,
                        text: why,
                        more: Vec::new(),
                    });
                    done = true;
                }
                ProgMsg::Failed(why) => {
                    self.notice = Some(NoticeView {
                        tone: Tone::Error,
                        text: why,
                        more: Vec::new(),
                    });
                    done = true;
                }
                ProgMsg::Cleaned(f) => {
                    self.review = None;
                    self.report = Some(f);
                    done = true;
                }
            }
        }
        if gone && !done {
            let text = if kind == Job::Cleaning {
                "The removal stopped: some leftovers may already be gone. Find programs again to see what is left."
            } else {
                JOB_DIED
            };
            self.notice = Some(NoticeView {
                tone: Tone::Error,
                text: text.into(),
                more: Vec::new(),
            });
            done = true;
        }
        if done {
            self.job = None;
        }
    }

    // ---------- intents (page -> Rust) ----------

    /// No job, no question open.
    fn free(&self) -> Result<(), String> {
        if self.busy() {
            return Err(BUSY.into());
        }
        if self.dialog.is_some() {
            return Err(DIALOG_OPEN.into());
        }
        Ok(())
    }

    /// The list is on screen (not a review nor a report) and free.
    fn in_list(&self) -> Result<(), String> {
        self.free()?;
        if self.review.is_some() || self.report.is_some() {
            return Err(IN_REVIEW.into());
        }
        Ok(())
    }

    pub fn select(&mut self, c: ProgramsCategory) -> Result<(), String> {
        self.in_list()?;
        self.category = c;
        Ok(())
    }

    pub fn analyze(&mut self, n: SharedNotifier) -> Result<(), String> {
        self.in_list()?;
        self.start_list(n);
        Ok(())
    }

    pub fn set_search(&mut self, text: &str) -> Result<(), String> {
        self.in_list()?;
        self.search = text.trim().chars().take(200).collect();
        Ok(())
    }

    /// Shows or hides the system components: the lists are read again.
    pub fn set_show_system(&mut self, on: bool, n: SharedNotifier) -> Result<(), String> {
        self.in_list()?;
        self.switches.show_system = on;
        if self.listed {
            self.start_list(n);
        }
        Ok(())
    }

    pub fn set_quiet(&mut self, on: bool) -> Result<(), String> {
        self.in_list()?;
        self.switches.quiet = on;
        Ok(())
    }

    pub fn set_backup(&mut self, on: bool) -> Result<(), String> {
        self.free()?;
        self.switches.backup = on;
        Ok(())
    }

    pub fn set_recycle(&mut self, on: bool) -> Result<(), String> {
        self.free()?;
        self.switches.recycle = on;
        Ok(())
    }

    fn program(&self, row: &str) -> Option<&Program> {
        let id = row.strip_prefix(PROGRAM_ROW)?;
        let list = match self.category {
            ProgramsCategory::Desktop => &self.desktop,
            ProgramsCategory::Store => &self.store,
            ProgramsCategory::Installs => return None,
        };
        list.iter().find(|p| p.id() == id)
    }

    fn log(&self, row: &str) -> Option<&InstallLog> {
        let id = row.strip_prefix(LOG_ROW)?;
        if self.category != ProgramsCategory::Installs {
            return None;
        }
        self.logs.iter().find(|l| l.id == id)
    }

    /// Opens the question before `row`'s program is removed.
    pub fn open_confirm(&mut self, row: &str, force: bool) -> Result<(), String> {
        self.in_list()?;
        if !self.listed {
            return Err(NOT_LISTED.into());
        }
        let p = self.program(row).ok_or(UNKNOWN_ROW)?;
        if force && p.is_store() {
            return Err(NO_FORCE_FOR_STORE.into());
        }
        self.dialog = Some(Dialog::Uninstall { id: p.id(), force });
        Ok(())
    }

    /// The leftovers of a recorded installation, for review.
    pub fn review_log(&mut self, row: &str, n: SharedNotifier) -> Result<(), String> {
        self.in_list()?;
        let log = self.log(row).ok_or(NOT_A_LOG)?.clone();
        let work = self.workers.review_log;
        self.start(Job::Reviewing, n, move |out| work(log, out));
        Ok(())
    }

    pub fn delete_log(&mut self, row: &str) -> Result<(), String> {
        self.in_list()?;
        let id = self.log(row).ok_or(NOT_A_LOG)?.id.clone();
        (self.workers.forget)(&id)?;
        self.logs.retain(|l| l.id != id);
        Ok(())
    }

    fn review_mut(&mut self) -> Result<&mut Review, String> {
        self.free()?;
        if self.report.is_some() {
            return Err(NOT_IN_REVIEW.into());
        }
        self.review
            .as_mut()
            .ok_or_else(|| NOT_IN_REVIEW.to_string())
    }

    /// `row` is `x:<n>` (a leftover) or `g:<n>` (the box of a group), as in the view.
    pub fn toggle(&mut self, row: &str) -> Result<(), String> {
        self.review_mut()?;
        if row.starts_with(GROUP_ROW) {
            let rows = self.rows();
            let (ids, on) = header_toggle(&rows, row).ok_or(UNKNOWN_ROW)?;
            let review = self.review.as_mut().expect("in review");
            for i in ids.iter().filter_map(|id| item_index(id)) {
                review.items[i].checked = on;
            }
            return Ok(());
        }
        let review = self.review_mut()?;
        let i = item_index(row)
            .filter(|&i| i < review.items.len())
            .ok_or(UNKNOWN_ROW)?;
        review.items[i].checked = !review.items[i].checked;
        Ok(())
    }

    pub fn select_all(&mut self, on: bool) -> Result<(), String> {
        let review = self.review_mut()?;
        if review.items.is_empty() {
            return Err(NOT_IN_REVIEW.into());
        }
        review.items.iter_mut().for_each(|l| l.checked = on);
        Ok(())
    }

    fn ticked(&self) -> Vec<Leftover> {
        self.review
            .as_ref()
            .map(|r| r.items.iter().filter(|l| l.checked).cloned().collect())
            .unwrap_or_default()
    }

    pub fn open_remove(&mut self) -> Result<(), String> {
        self.review_mut()?;
        if self.ticked().is_empty() {
            return Err(NOTHING_SELECTED.into());
        }
        self.dialog = Some(Dialog::Remove);
        Ok(())
    }

    /// The answer to the open question: the removal of the program, or of the ticked leftovers.
    pub fn confirm(&mut self, n: SharedNotifier) -> Result<(), String> {
        if self.busy() {
            return Err(BUSY.into());
        }
        match self.dialog.clone() {
            None => Err(NO_DIALOG.into()),
            Some(Dialog::Uninstall { id, force }) => {
                let program = self
                    .desktop
                    .iter()
                    .chain(&self.store)
                    .find(|p| p.id() == id)
                    .cloned()
                    .ok_or(UNKNOWN_ROW)?;
                self.dialog = None;
                let job = UninstallJob {
                    program,
                    all: self.desktop.clone(),
                    force,
                    quiet: self.switches.quiet,
                };
                let work = self.workers.uninstall;
                self.start(Job::Uninstalling, n, move |out| work(job, out));
                Ok(())
            }
            Some(Dialog::Remove) => {
                let items = self.ticked();
                if items.is_empty() {
                    return Err(NOTHING_SELECTED.into());
                }
                let review = self.review.as_ref().ok_or(NOT_IN_REVIEW)?;
                let job = CleanJob {
                    title: review.title.clone(),
                    program: review.program.clone(),
                    items,
                    backup: self.switches.backup,
                    recycle: self.switches.recycle,
                    log: review.log.clone(),
                };
                self.dialog = None;
                let work = self.workers.clean;
                self.start(Job::Cleaning, n, move |out| work(job, out));
                Ok(())
            }
        }
    }

    /// Closes the question; over a review keeps the leftovers and goes back to the list; over a
    /// report goes back to the list, which is read again (the removal changed it).
    pub fn close(&mut self, n: SharedNotifier) -> Result<(), String> {
        if self.busy() {
            return Err(BUSY.into());
        }
        if self.dialog.take().is_some() {
            return Ok(());
        }
        if self.report.take().is_some() || self.review.take().is_some() {
            self.start_list(n);
            return Ok(());
        }
        Err(NO_DIALOG.into())
    }

    // ---------- the view ----------

    pub fn view(&self) -> SectionView {
        let mut v = if let Some(f) = &self.report {
            self.report_view(f)
        } else if let Some(r) = &self.review {
            self.review_view(r)
        } else {
            self.list_view()
        };
        v.job = self.job_view();
        v.options = self.options_view();
        v.dialog = self.dialog_view();
        v.notices.extend(self.notice.clone());
        v
    }

    fn base(&self, title: String, subtitle: String) -> SectionView {
        SectionView {
            section: SectionId::Programs,
            rev: 0,
            job: None,
            status: StatusView {
                badge: String::new(),
                text: String::new(),
            },
            nav: Vec::new(),
            options: Vec::new(),
            title,
            subtitle,
            columns: Vec::new(),
            rows: Vec::new(),
            bulk: false,
            empty: None,
            notices: Vec::new(),
            warnings: Vec::new(),
            actions: Vec::new(),
            search: None,
            drive: None,
            drives: Vec::new(),
            share_of: None,
            dialog: None,
            report: None,
            footer: None,
        }
    }

    fn job_view(&self) -> Option<JobView> {
        let kind = self.job_kind()?;
        let label = if !self.text.is_empty() {
            self.text.clone()
        } else {
            match kind {
                Job::Listing => "Reading the installed programs…",
                Job::Uninstalling => "Removing the program…",
                Job::Reviewing => "Checking what the installation left…",
                Job::Cleaning => "Removing the leftovers…",
            }
            .into()
        };
        Some(JobView {
            label,
            fraction: self.progress,
            detail: None,
        })
    }

    fn badge(&self) -> String {
        match self.job_kind() {
            Some(Job::Listing) => "Reading",
            Some(Job::Uninstalling) => "Uninstalling",
            Some(Job::Reviewing) => "Checking",
            Some(Job::Cleaning) => "Removing",
            None if self.report.is_some() => "Done",
            None if self.review.is_some() => "Review",
            None if self.listed => "Ready",
            None => "Ready",
        }
        .into()
    }

    fn options_view(&self) -> Vec<OptionView> {
        let list = self.in_list().is_ok();
        let free = self.free().is_ok();
        let toggle = |id: &str, label: &str, on: bool, enabled: bool, hint: Option<&str>| {
            OptionView::Toggle {
                id: id.into(),
                label: label.into(),
                on,
                enabled,
                hint: hint.map(str::to_string),
            }
        };
        vec![
            toggle(
                "showSystem",
                "Show system components and apps",
                self.switches.show_system,
                list,
                None,
            ),
            toggle(
                "quiet",
                "Use the quiet uninstaller when there is one",
                self.switches.quiet,
                list,
                Some("The program is removed without its questions, with its own default answers."),
            ),
            toggle(
                "backup",
                "Back up the leftovers before removing them",
                self.switches.backup,
                free,
                None,
            ),
            toggle(
                "recycle",
                "Move files to the Recycle Bin",
                self.switches.recycle,
                free,
                None,
            ),
        ]
    }

    fn matches(&self, p: &Program) -> bool {
        let s = self.search.to_lowercase();
        s.is_empty()
            || p.name.to_lowercase().contains(&s)
            || p.publisher.to_lowercase().contains(&s)
    }

    fn nav(&self) -> Vec<NavItem> {
        let note = |n: usize, one: &str, many: &str| self.listed.then(|| plural(n, one, many));
        let item = |id: &str, name: &str, note: Option<String>, c: ProgramsCategory| NavItem {
            id: id.into(),
            name: name.into(),
            note,
            bytes: None,
            active: self.category == c,
        };
        vec![
            item(
                "desktop",
                "Programs",
                note(self.desktop.len(), "program", "programs"),
                ProgramsCategory::Desktop,
            ),
            item(
                "store",
                "Store apps",
                note(self.store.len(), "app", "apps"),
                ProgramsCategory::Store,
            ),
            item(
                "installs",
                "Recorded installs",
                note(self.logs.len(), "install", "installs"),
                ProgramsCategory::Installs,
            ),
        ]
    }

    fn list_view(&self) -> SectionView {
        let free = self.in_list().is_ok();
        let (title, mut v) = match self.category {
            ProgramsCategory::Desktop => ("Installed programs", self.programs_view(&self.desktop)),
            ProgramsCategory::Store => ("Store apps", self.programs_view(&self.store)),
            ProgramsCategory::Installs => ("Recorded installs", self.logs_view()),
        };
        v.title = title.into();
        v.nav = self.nav();
        v.status = StatusView {
            badge: self.badge(),
            text: if self.listed {
                format!(
                    "{} · {} · {}",
                    plural(self.desktop.len(), "program", "programs"),
                    plural(self.store.len(), "Store app", "Store apps"),
                    plural(self.logs.len(), "recorded install", "recorded installs")
                )
            } else {
                "Not read yet".into()
            },
        };
        let has_rows = !v.rows.is_empty();
        let mut actions = vec![ActionView {
            id: "analyze".into(),
            label: "Find programs".into(),
            key: Some("a".into()),
            enabled: free,
            primary: false,
        }];
        match self.category {
            ProgramsCategory::Desktop | ProgramsCategory::Store => {
                actions.push(ActionView {
                    id: "uninstall".into(),
                    label: "Uninstall".into(),
                    key: Some("Enter".into()),
                    enabled: free && has_rows,
                    primary: true,
                });
                if self.category == ProgramsCategory::Desktop {
                    actions.push(ActionView {
                        id: "force".into(),
                        label: "Remove without uninstaller".into(),
                        key: None,
                        enabled: free && has_rows,
                        primary: false,
                    });
                }
                v.search = Some(SearchView {
                    placeholder: "Search by name or publisher".into(),
                    value: self.search.clone(),
                });
            }
            ProgramsCategory::Installs => {
                actions.push(ActionView {
                    id: "review".into(),
                    label: "Clean up after it".into(),
                    key: Some("Enter".into()),
                    enabled: free && has_rows,
                    primary: true,
                });
                actions.push(ActionView {
                    id: "deleteLog".into(),
                    label: "Forget this install".into(),
                    key: None,
                    enabled: free && has_rows,
                    primary: false,
                });
            }
        }
        v.actions = actions;
        if self.category == ProgramsCategory::Store {
            if let Some(why) = &self.store_error {
                v.notices.push(NoticeView {
                    tone: Tone::Warn,
                    text: format!("The Store apps could not be listed: {why}"),
                    more: Vec::new(),
                });
            }
        }
        v
    }

    fn programs_view(&self, list: &[Program]) -> SectionView {
        let shown: Vec<&Program> = list.iter().filter(|p| self.matches(p)).collect();
        let total: u64 = shown.iter().map(|p| p.size).sum();
        let mut v = self.base(
            String::new(),
            if self.listed {
                plural(shown.len(), "program", "programs")
            } else {
                String::new()
            },
        );
        v.columns = vec![
            ColumnView {
                title: "Name".into(),
                kind: ColumnKind::Name,
            },
            ColumnView {
                title: "Publisher".into(),
                kind: ColumnKind::Cell,
            },
            ColumnView {
                title: "Version".into(),
                kind: ColumnKind::Cell,
            },
            ColumnView {
                title: "Installed".into(),
                kind: ColumnKind::Cell,
            },
            ColumnView {
                title: "Size".into(),
                kind: ColumnKind::Size,
            },
        ];
        v.rows = shown.iter().map(|p| program_row(p)).collect();
        v.share_of = (total > 0).then_some(total);
        v.empty = (v.rows.is_empty() && !self.busy()).then(|| {
            if !self.listed {
                EmptyView {
                    title: "Programs".into(),
                    text: "Press “Find programs” to list what is installed on this PC.".into(),
                }
            } else if !self.search.is_empty() {
                EmptyView {
                    title: "Nothing matches".into(),
                    text: format!("No program has “{}” in its name or publisher.", self.search),
                }
            } else {
                EmptyView {
                    title: "Nothing here".into(),
                    text: "No program of this kind is installed.".into(),
                }
            }
        });
        v
    }

    fn logs_view(&self) -> SectionView {
        let mut v = self.base(
            String::new(),
            if self.listed {
                plural(self.logs.len(), "install", "installs")
            } else {
                String::new()
            },
        );
        v.columns = vec![
            ColumnView {
                title: "Installation".into(),
                kind: ColumnKind::Name,
            },
            ColumnView {
                title: "Recorded".into(),
                kind: ColumnKind::Cell,
            },
            ColumnView {
                title: "Items".into(),
                kind: ColumnKind::Count,
            },
            ColumnView {
                title: "Size".into(),
                kind: ColumnKind::Size,
            },
        ];
        v.rows = self
            .logs
            .iter()
            .map(|l| {
                let bytes = l.bytes();
                let programs: Vec<String> = l.programs.iter().map(|p| p.name.clone()).collect();
                RowView {
                    name: l.title(),
                    sub: (!l.label.is_empty()).then(|| l.label.clone()),
                    cells: vec![l.when(), fmt_count(l.items.len() as u64)],
                    bytes: Some(bytes),
                    detail: vec![
                        ("installation".into(), l.title()),
                        ("recorded".into(), l.when()),
                        (
                            "installer".into(),
                            if l.label.is_empty() {
                                "—".into()
                            } else {
                                l.label.clone()
                            },
                        ),
                        (
                            "programs".into(),
                            if programs.is_empty() {
                                "—".into()
                            } else {
                                programs.join(", ")
                            },
                        ),
                        ("items".into(), plural(l.items.len(), "item", "items")),
                    ],
                    lines: l.items.iter().take(50).map(Leftover::display).collect(),
                    ..blank_row(format!("{LOG_ROW}{}", l.id), RowKind::Item)
                }
            })
            .collect();
        v.empty = (v.rows.is_empty() && !self.busy()).then(|| EmptyView {
            title: "No installs recorded".into(),
            text: "Switch on “Record installations” in Settings → Sentinel: the tray then notes what each installation creates, so it can all be removed later.".into(),
        });
        v
    }

    fn rows(&self) -> Vec<RowView> {
        let Some(r) = &self.review else {
            return Vec::new();
        };
        let busy = self.busy() || self.dialog.is_some();
        let mut rows = Vec::new();
        for (g, group) in Group::ALL.iter().enumerate() {
            let items: Vec<(usize, &Leftover)> = r
                .items
                .iter()
                .enumerate()
                .filter(|(_, l)| l.kind.group() == *group)
                .collect();
            if items.is_empty() {
                continue;
            }
            let bytes: u64 = items.iter().map(|(_, l)| l.size).sum();
            rows.push(RowView {
                name: format!("{} ({})", group.name(), fmt_count(items.len() as u64)),
                bytes: (bytes > 0).then_some(bytes),
                ..blank_row(format!("{GROUP_ROW}{g}"), RowKind::Header)
            });
            rows.extend(items.into_iter().map(|(i, l)| leftover_row(i, l, busy)));
        }
        box_headers(&mut rows, busy);
        rows
    }

    fn review_view(&self, r: &Review) -> SectionView {
        let ticked = self.ticked();
        let bytes: u64 = ticked.iter().map(|l| l.size).sum();
        let mut v = self.base(
            r.title.clone(),
            plural(r.items.len(), "leftover", "leftovers"),
        );
        v.status = StatusView {
            badge: self.badge(),
            text: format!(
                "{} ticked · {}",
                fmt_count(ticked.len() as u64),
                fmt_size(bytes)
            ),
        };
        v.columns = vec![
            ColumnView {
                title: "Leftover".into(),
                kind: ColumnKind::Name,
            },
            ColumnView {
                title: "Found as".into(),
                kind: ColumnKind::Cell,
            },
            ColumnView {
                title: "Size".into(),
                kind: ColumnKind::Size,
            },
        ];
        v.rows = self.rows();
        let free = self.free().is_ok();
        v.bulk = !r.items.is_empty() && free;
        v.notices = r
            .notes
            .iter()
            .map(|t| NoticeView {
                tone: Tone::Warn,
                text: t.clone(),
                more: Vec::new(),
            })
            .collect();
        v.empty = (r.items.is_empty() && !self.busy()).then(|| EmptyView {
            title: "Nothing was left behind".into(),
            text: "No file, folder, key, service or task of it was found.".into(),
        });
        v.actions = vec![
            ActionView {
                id: "remove".into(),
                label: if ticked.is_empty() {
                    "Remove".into()
                } else {
                    format!("Remove {}", plural(ticked.len(), "item", "items"))
                },
                key: Some("Enter".into()),
                enabled: free && !ticked.is_empty(),
                primary: true,
            },
            ActionView {
                id: "close".into(),
                label: if r.items.is_empty() {
                    "Done".into()
                } else {
                    "Keep them".into()
                },
                key: Some("Escape".into()),
                enabled: free,
                primary: false,
            },
        ];
        v
    }

    fn report_view(&self, f: &Finished) -> SectionView {
        let mut v = self.base(f.title.clone(), String::new());
        v.status = StatusView {
            badge: self.badge(),
            text: format!("{} freed", fmt_size(f.cleaned.freed())),
        };
        let mut notes = Vec::new();
        if let Some(why) = &f.refused {
            notes.push(NoticeView {
                tone: Tone::Error,
                text: format!("The backup could not be made ({why}): nothing was removed."),
                more: Vec::new(),
            });
        }
        if !f.cleaned.at_restart.is_empty() {
            notes.push(NoticeView {
                tone: Tone::Info,
                text: format!(
                    "{} in use: Windows removes them at the next restart.",
                    plural(f.cleaned.at_restart.len(), "item is", "items are")
                ),
                more: f.cleaned.at_restart.iter().map(Leftover::display).collect(),
            });
        }
        if let Some(b) = &f.backup {
            notes.push(NoticeView {
                tone: Tone::Ok,
                text: "A backup of what was removed is kept.".into(),
                more: vec![b.clone()],
            });
        }
        if !f.cleaned.failed.is_empty() {
            notes.push(NoticeView {
                tone: Tone::Warn,
                text: format!(
                    "{} not removed: some need administrator rights.",
                    plural(f.cleaned.failed.len(), "item was", "items were")
                ),
                more: Vec::new(),
            });
        }
        let done: Vec<&Leftover> = f
            .cleaned
            .removed
            .iter()
            .chain(&f.cleaned.at_restart)
            .collect();
        let mut by_category = Vec::new();
        let mut items = Vec::new();
        for group in Group::ALL {
            let removed: Vec<&&Leftover> =
                done.iter().filter(|l| l.kind.group() == group).collect();
            let left = f
                .cleaned
                .failed
                .iter()
                .filter(|(l, _)| l.kind.group() == group)
                .count();
            if removed.is_empty() && left == 0 {
                continue;
            }
            let freed: u64 = removed.iter().map(|l| l.size).sum();
            by_category.push((group.name().to_string(), freed));
            items.push(ReportItem {
                name: group.name().into(),
                freed_bytes: freed,
                removed: removed.len() as u64,
                left: left as u64,
                note: None,
                lines: removed.iter().map(|l| l.display()).collect(),
            });
        }
        let line = |l: &Leftover, why: &str| ReportLine {
            item: l.display(),
            why: why.to_string(),
            path: l.path.clone(),
        };
        let files = done.iter().filter(|l| l.kind == Kind::File).count() as u64;
        let dirs = done.iter().filter(|l| l.kind == Kind::Folder).count() as u64;
        let recycled = if f.refused.is_none() && f.recycle {
            f.cleaned
                .removed
                .iter()
                .filter(|l| matches!(l.kind, Kind::File | Kind::Folder))
                .map(|l| l.size)
                .sum()
        } else {
            0
        };
        v.report = Some(ReportView {
            title: f.title.clone(),
            freed_bytes: f.cleaned.freed(),
            recycled_bytes: recycled,
            files,
            dirs,
            elapsed_ms: f.elapsed_ms,
            cancelled: false,
            notes,
            by_category,
            skipped: f
                .unsaved
                .iter()
                .map(|l| line(l, "no copy could be saved in the backup"))
                .collect(),
            failed: f
                .cleaned
                .failed
                .iter()
                .map(|(l, why)| line(l, why))
                .collect(),
            items,
            can_save: false,
            saved: None,
        });
        v.actions = vec![ActionView {
            id: "close".into(),
            label: "Close".into(),
            key: Some("Escape".into()),
            enabled: !self.busy(),
            primary: false,
        }];
        v
    }

    fn dialog_view(&self) -> Option<DialogView> {
        let button = |id: &str, label: String, primary: bool| ButtonView {
            id: id.into(),
            label,
            enabled: true,
            primary,
        };
        let blank =
            |id: &str, title: String, text: Vec<String>, buttons: Vec<ButtonView>| DialogView {
                id: id.into(),
                title,
                text,
                summary: Vec::new(),
                permanent: false,
                rows: Vec::new(),
                warnings_title: None,
                warnings: Vec::new(),
                caution_title: None,
                cautions: Vec::new(),
                ack: None,
                remember: None,
                error: None,
                buttons,
            };
        match self.dialog.as_ref()? {
            Dialog::Uninstall { id, force } => {
                let p = self
                    .desktop
                    .iter()
                    .chain(&self.store)
                    .find(|p| p.id() == *id)?;
                let after = "Then Xiox looks for what it left behind and shows it to you: nothing else is removed before you choose.";
                let (title, first, label) = if *force {
                    (
                        format!("Remove {} without its uninstaller?", p.name),
                        "Use this only when its uninstaller is missing or broken: the uninstaller does not run, and the program's folder, keys and Uninstall entry are found with the rest.",
                        format!("Look for {}'s files", p.name),
                    )
                } else if p.is_store() {
                    (
                        format!("Uninstall {}?", p.name),
                        "Windows removes the app for your account.",
                        format!("Uninstall {}", p.name),
                    )
                } else {
                    (
                        format!("Uninstall {}?", p.name),
                        "Xiox starts the program's own uninstaller: answer its questions in its window.",
                        format!("Uninstall {}", p.name),
                    )
                };
                let mut d = blank(
                    "uninstall",
                    title,
                    vec![first.into(), after.into()],
                    vec![
                        button("uninstall", label, true),
                        button("cancel", "Cancel".into(), false),
                    ],
                );
                d.rows = vec![
                    ("program".into(), p.name.clone()),
                    ("publisher".into(), or_dash(&p.publisher)),
                    ("version".into(), or_dash(&p.version)),
                ];
                if let Some(f) = p.folder() {
                    d.rows.push(("folder".into(), f));
                }
                Some(d)
            }
            Dialog::Remove => {
                let ticked = self.ticked();
                let bytes: u64 = ticked.iter().map(|l| l.size).sum();
                let items = plural(ticked.len(), "item", "items");
                let mut text = Vec::new();
                text.push(if self.switches.recycle {
                    "Files and folders go to the Recycle Bin; registry entries, services and tasks are deleted.".to_string()
                } else {
                    "Files and folders are deleted for good, as are registry entries, services and tasks.".to_string()
                });
                text.push(if self.switches.backup {
                    "A backup is saved first and can be restored; an item that cannot be copied stays where it is.".to_string()
                } else {
                    "No backup is saved.".to_string()
                });
                let mut d = blank(
                    "remove",
                    format!("Remove {items}?"),
                    text,
                    vec![
                        button("remove", format!("Remove {items}"), true),
                        button("cancel", "Cancel".into(), false),
                    ],
                );
                d.summary = vec![format!("{items} · {}", fmt_size(bytes))];
                d.permanent = !self.switches.recycle && !self.switches.backup;
                let logged: Vec<&Leftover> = ticked.iter().filter(|l| l.logged).collect();
                if !logged.is_empty() {
                    d.caution_title = Some("Recorded at install".into());
                    d.cautions = logged
                        .iter()
                        .map(|l| {
                            (
                                l.display(),
                                "created while it was installed: check it is the program's"
                                    .to_string(),
                            )
                        })
                        .take(20)
                        .collect();
                }
                Some(d)
            }
        }
    }
}

fn or_dash(s: &str) -> String {
    if s.trim().is_empty() {
        "—".into()
    } else {
        s.trim().to_string()
    }
}

fn item_index(row: &str) -> Option<usize> {
    row.strip_prefix(ITEM_ROW)?.parse().ok()
}

fn program_row(p: &Program) -> RowView {
    let (source, location) = match &p.source {
        Source::Desktop {
            hive,
            key_path,
            msi,
            ..
        } => (
            if *msi {
                "Windows Installer (MSI)".to_string()
            } else {
                "Desktop program".to_string()
            },
            format!("{}\\{key_path}", hive.name()),
        ),
        Source::Store { full_name, .. } => ("Microsoft Store app".to_string(), full_name.clone()),
    };
    let folder = p.folder().unwrap_or_default();
    let mut detail = vec![
        ("program".into(), p.name.clone()),
        ("publisher".into(), or_dash(&p.publisher)),
        ("version".into(), or_dash(&p.version)),
        ("kind".into(), source),
    ];
    if !folder.is_empty() {
        detail.push(("folder".into(), folder.clone()));
    }
    detail.push(("entry".into(), location));
    RowView {
        name: p.name.clone(),
        sub: (!folder.is_empty()).then_some(folder),
        cells: vec![p.publisher.clone(), p.version.clone(), p.date_display()],
        bytes: (p.size > 0).then_some(p.size),
        muted: p.system,
        why: p
            .system
            .then(|| "A system component: remove it only if you know what it is for.".to_string()),
        detail,
        ..blank_row(format!("{PROGRAM_ROW}{}", p.id()), RowKind::Item)
    }
}

fn leftover_row(i: usize, l: &Leftover, frozen: bool) -> RowView {
    RowView {
        check: if l.checked { Check::On } else { Check::Off },
        enabled: !frozen,
        name: l.display(),
        cells: vec![l.note.clone()],
        bytes: (l.size > 0).then_some(l.size),
        level: Some(if l.checked {
            LevelView::Recommended
        } else {
            LevelView::Optional
        }),
        detail: vec![
            ("item".into(), l.display()),
            ("found as".into(), l.note.clone()),
        ],
        ..blank_row(format!("{ITEM_ROW}{i}"), RowKind::Item)
    }
}

/// The real jobs, over `xiox_uninstall`.
mod real {
    use super::*;
    use xiox_uninstall::clean::{add_history, clean as remove_items, make_backup, HistoryEntry};
    use xiox_uninstall::monitor::{delete_log, installed, load_logs, logged_for};
    use xiox_uninstall::names::{path_names_any, search_names};
    use xiox_uninstall::program::desktop_programs;
    use xiox_uninstall::scan::{exists, fingerprint, scan, Context};
    use xiox_uninstall::{registry, store, uninstaller, Places};

    pub fn forget(id: &str) -> Result<(), String> {
        delete_log(&Places::from_env(), id)
    }

    pub fn list(system: bool, out: Outbox<ProgMsg>) {
        let places = Places::from_env();
        let reg = registry::system();
        out.send(ProgMsg::Progress(
            "Reading the installed programs…".into(),
            0.1,
        ));
        let desktop = desktop_programs(reg, system);
        out.send(ProgMsg::Progress(
            "Asking Windows for the Store apps…".into(),
            0.4,
        ));
        let store = store::store_programs(reg, system);
        out.send(ProgMsg::Listed(Listed {
            desktop,
            store,
            logs: load_logs(&places),
        }));
    }

    pub fn uninstall(job: UninstallJob, out: Outbox<ProgMsg>) {
        let places = Places::from_env();
        let reg = registry::system();
        let ctx = Context {
            reg,
            places: &places,
        };
        let name = job.program.name.clone();
        out.send(ProgMsg::Progress(
            format!("Reading what {name} installed…"),
            0.02,
        ));
        let fp = fingerprint(ctx, &job.program, &job.all);
        if !job.force {
            let step = &mut |t: &str| out.send(ProgMsg::Progress(t.to_string(), 0.1));
            if let Err(why) = uninstaller::run(&job.program, job.quiet, step) {
                out.send(ProgMsg::Failed(format!("{name} was not removed: {why}")));
                return;
            }
            match uninstaller::still_installed(reg, &job.program) {
                Ok(true) => {
                    out.send(ProgMsg::Kept(format!(
                        "{name} is still installed: its uninstaller was cancelled or did not finish. Nothing else was removed."
                    )));
                    return;
                }
                Ok(false) => {}
                Err(why) => {
                    out.send(ProgMsg::Failed(format!("Windows could not say whether {name} is gone ({why}): nothing else was removed.")));
                    return;
                }
            }
        }
        let now = desktop_programs(reg, true);
        let logged = logged_for(&places, &job.program);
        let found = scan(ctx, &fp, &now, &logged, job.force, &mut |t, f| {
            out.send(ProgMsg::Progress(t.to_string(), 0.3 + 0.7 * f));
        });
        let title = format!("What {name} left behind");
        out.send(ProgMsg::Review(Review {
            title,
            program: Some(job.program),
            items: found.leftovers,
            notes: found.notes,
            log: None,
        }));
    }

    pub fn review_log(log: InstallLog, out: Outbox<ProgMsg>) {
        let places = Places::from_env();
        let reg = registry::system();
        let ctx = Context {
            reg,
            places: &places,
        };
        out.send(ProgMsg::Progress(
            "Checking what the installation left…".into(),
            0.2,
        ));
        let now = installed(reg);
        let still: Vec<String> = log
            .programs
            .iter()
            .filter(|p| now.contains_key(&p.id))
            .map(|p| p.name.clone())
            .collect();
        if !still.is_empty() {
            let verb = if still.len() == 1 { "is" } else { "are" };
            out.send(ProgMsg::Kept(format!(
                "{} {verb} still installed: uninstall it in Programs, where what this installation created is offered with its leftovers.",
                still.join(", ")
            )));
            return;
        }
        let names = search_names(log.programs.iter().map(|p| p.name.as_str()));
        let items: Vec<Leftover> = log
            .items
            .iter()
            .filter(|l| exists(ctx, l))
            .map(|l| Leftover {
                checked: path_names_any(&l.path, &names) || path_names_any(&l.value, &names),
                logged: true,
                ..l.clone()
            })
            .collect();
        let notes = vec!["Everything here was created while the installation ran; other programs may have created some of it in those minutes. Only what carries the program's name is ticked.".to_string()];
        out.send(ProgMsg::Review(Review {
            title: format!("What {} created", log.title()),
            program: None,
            items,
            notes,
            log: Some(log.id),
        }));
    }

    pub fn clean(job: CleanJob, out: Outbox<ProgMsg>) {
        let started = std::time::Instant::now();
        let places = Places::from_env();
        let mut items = job.items.clone();
        let mut backup = None;
        let mut unsaved = Vec::new();
        if job.backup {
            out.send(ProgMsg::Progress("Saving the backup…".into(), 0.0));
            match make_backup(&places, &job.title, &items, &mut |t, f| {
                out.send(ProgMsg::Progress(t.to_string(), 0.4 * f))
            }) {
                Ok(b) => {
                    unsaved = b.unsaved();
                    items.retain(|l| !unsaved.iter().any(|u| u.same(l)));
                    backup = Some(
                        xiox_uninstall::clean::backups_dir(&places)
                            .join(&b.id)
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
                Err(why) => {
                    let f = Finished {
                        title: job.title,
                        refused: Some(why),
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        ..Finished::default()
                    };
                    out.send(ProgMsg::Cleaned(f));
                    return;
                }
            }
        }
        let how = if job.recycle {
            Removal::RecycleBin
        } else {
            Removal::Permanent
        };
        let base = if job.backup { 0.4 } else { 0.0 };
        let cleaned = remove_items(&places, &items, how, &mut |t, f| {
            out.send(ProgMsg::Progress(t.to_string(), base + (1.0 - base) * f))
        });
        if let Some(p) = &job.program {
            let _ = add_history(
                &places,
                HistoryEntry {
                    date: xiox_uninstall::clean::stamp(),
                    program: p.name.clone(),
                    version: p.version.clone(),
                    publisher: p.publisher.clone(),
                    store: p.is_store(),
                    removed: cleaned.removed.len(),
                    at_restart: cleaned.at_restart.len(),
                    failed: cleaned.failed.len(),
                    freed: cleaned.freed(),
                    backup: backup.clone(),
                },
            );
        }
        if let Some(id) = &job.log {
            if cleaned.failed.is_empty() && unsaved.is_empty() {
                let _ = delete_log(&places, id);
            }
        }
        let title = match &job.program {
            Some(p) => format!("{} removed", p.name),
            None => "Installation cleaned up".to_string(),
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;
        out.send(ProgMsg::Cleaned(Finished {
            title,
            cleaned,
            backup,
            refused: None,
            unsaved,
            recycle: job.recycle,
            elapsed_ms,
        }));
    }
}

#[cfg(test)]
mod tests;

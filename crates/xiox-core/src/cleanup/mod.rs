//! The Cleanup section without a window: choices, the jobs in a thread, analysis, cleaning, the
//! report and the dynamic options. The threads wake whoever shows the section with a
//! [`SharedNotifier`].
//!
//! On top of the state sit the page's intents (`toggle`, `select_all`, `analyze`,
//! `request_clean`, `confirm`...): each refuses, with a sentence in English, whatever the page
//! must not do now, and a refusal changes nothing. The real work runs behind [`CleanupWorkers`],
//! so the tests go from «Continue» to the start without touching the engine.

use crate::notify::{Outbox, SectionId, SharedNotifier};
use crate::{browserdb, cleaner, native, rules, sys};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Instant;

pub(crate) mod cache_files;
pub(crate) mod copies;
mod global;
pub(crate) mod python_bytecode;

pub use global::{DriveCleaned, DriveScanPrefs, Effort as DriveEffort, Scan as DriveScan};

#[cfg(test)]
mod intent_tests;
pub mod prefs;
#[cfg(test)]
mod script_tests;
#[cfg(test)]
mod tests;
mod timing;
pub(crate) mod verified;
mod view;

pub use timing::Timing;

// Why an intent is refused (English: the page shows them as they are). The first ones are
// Developers' own, so both sections say the same thing.
pub use crate::dev::{BUSY, DIALOG_OPEN, NOTHING_TO_CANCEL, NOT_READY, NO_DIALOG, NO_WARNINGS};
pub const NOTHING: &str = "Select something to clean first.";
/// «Clean» works on the analysis on screen: after a report, or with none, there is nothing to clean.
pub const NO_ANALYSIS: &str = "Analyze first: Clean works on the analysis on screen.";
pub const REPORT_OPEN: &str = "Close the report first.";
pub const NO_KEEP_LIST: &str = "There is no cookie keep list in this build.";
/// A category box or «select all» that has nothing to tick: whatever is in reach is blocked or at the
/// Caution level, and those are chosen one by one.
pub const NOTHING_TO_TICK: &str =
    "Nothing here can be ticked in one go: blocked and caution items are chosen one by one.";
/// The box of a category the search hides.
pub const CATEGORY_HIDDEN: &str = "That category is hidden by the search.";

/// Prefix of unified category nav/group ids (`group:Windows`, `group:Browser`, ...).
pub const GROUP_PREFIX: &str = "group:";
/// The nav id of the Winapp2 entries.
pub const WINAPP2: &str = "winapp2";
/// The nav id of the «All drives» full-disk discovery category.
pub const DRIVE_SCAN_GROUP: &str = "all-drives";
pub(crate) const DRIVE_ROW_PREFIX: &str = "drive:";
static NEXT_DRIVE_SCAN: AtomicU64 = AtomicU64::new(1);

/// A category of the list: what the page's menu names and its box ticks.
pub(crate) struct Group {
    /// `group:<name>`, `winapp2` or `all-drives`: the id of its `NavItem` and of its `Group` row.
    pub id: String,
    pub name: String,
    pub members: Members,
}

/// What a category holds.
pub(crate) enum Members {
    /// Unified category: built-in categories (`cleaner::CATEGORIES`), native items (`natives`),
    /// and embedded cleaners (`rs.cleaners`) that belong to the same group.
    Unified {
        builtin: Vec<usize>,
        natives: Vec<usize>,
        cleaners: Vec<usize>,
    },
    /// The sections of Winapp2 (`Community (Winapp2)`).
    Winapp2,
    /// Full-disk discovery results across local fixed drives (`All drives`).
    DriveScan,
}

pub enum CleanMsg {
    Progress(String, f32),
    Analyzed(usize, cleaner::Found),
    Cleaned(usize, cleaner::Found, cleaner::Cleaned),
    /// Opzione dinamica: chiave `"<cleaner>/<opzione>"`, etichetta, raccolta e (in pulizia) esito.
    Rule(String, String, rules::RuleFound, Option<rules::RuleCleaned>),
    /// Voce nativa: chiave `"native:<id>"`, etichetta, analisi e (in pulizia) esito.
    Native(
        String,
        String,
        native::NativeFound,
        Option<native::NativeCleaned>,
    ),
    /// Risultato della scansione sui dischi fissi, deduplicato dal catalogo.
    DriveScanned(DriveScan),
    /// Esito della pulizia delle cartelle scelte da «All drives».
    DriveCleaned(DriveCleaned),
    /// Where the analysis spent its time, sent at its end.
    Timed(Timing),
    Done,
}

/// Come è finita l'ultima analisi o pulizia di Pulizia file.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CleanEnd {
    Done,
    Cancelled,
    /// Il thread di lavoro è morto (panic) prima di mandare `CleanMsg::Done`.
    Died,
}

/// What a cleanup stopped by an internal error says (the same as in Developers).
pub const CLEAN_DIED: &str = "Cleanup stopped by an internal error: some items may already be gone. Press “Analyze” to see what is left.";

/// Le voci scelte all'avvio: le categorie, (chiave, etichetta) delle voci native e delle
/// opzioni dinamiche, e le cartelle «All drives», per elencare nel resoconto quelle che non hanno mai risposto.
#[derive(Default, Clone)]
pub struct Chosen {
    pub cats: Vec<usize>,
    pub others: Vec<(String, String)>,
    pub drive: Vec<String>,
}

#[derive(PartialEq, Debug)]
pub enum CleanView {
    Empty,
    Analyzed,
    Cleaned,
}

/// Lo stato di Pulizia file: tutto ciò che la sezione sa e i lavori in corso.
pub struct CleanupState {
    pub(crate) projects: crate::rustup_clean::KnownProjects,
    pub(crate) clean_sel: Vec<bool>,
    only_old: bool,
    hide_empty: bool,
    pub(crate) clean_job: Option<Receiver<CleanMsg>>,
    /// Only the analysis started by «Analyze & clean» may launch a second job.
    clean_after_analysis: Option<SharedNotifier>,
    clean_text: String,
    clean_progress: f32,
    found: Vec<Option<cleaner::Found>>,
    cleaned: Vec<Option<cleaner::Cleaned>>,
    pub(crate) clean_view: CleanView,
    /// «Annulla» della pulizia o dell'analisi in corso: lo stesso clic ferma le categorie
    /// (`xiox_cleaner::Cancel`) e le voci native e dinamiche (`AtomicBool`).
    clean_cancel: Option<(xiox_cleaner::Cancel, Arc<AtomicBool>)>,
    clean_started: Instant,
    /// Resoconto della pulizia, costruito quando tutte le voci hanno finito.
    clean_report: Option<xiox_model::CleanReport>,
    /// Voci scelte all'avvio dell'ultima analisi o pulizia.
    clean_chosen: Chosen,
    /// Come è finita l'ultima analisi o pulizia (`None` = in corso o mai partita).
    pub(crate) clean_end: Option<CleanEnd>,
    /// Esito di «Salva come testo…»: (testo, riuscito).
    clean_saved: Option<(String, bool)>,
    pub(crate) confirm_clean: bool,
    /// Preview notes shown in the confirmation dialog (computed once on open).
    confirm_warnings: Vec<String>,
    /// Itemized `(name, size)` list shown in the confirmation dialog.
    confirm_rows: Vec<(String, String)>,
    /// Caution items `(name, warning)` requiring explicit acknowledgement before cleaning.
    confirm_cautions: Vec<(String, String)>,
    /// Whether the user has ticked "I have read the warnings" in the open confirmation dialog.
    confirm_ack: bool,
    /// Whether the user has ticked "Don't ask again for these items" in the open confirmation dialog.
    confirm_remember: bool,
    /// Stable keys of the items shown in the open confirmation dialog (recorded on confirm when `confirm_remember` is on).
    confirm_keys: Vec<String>,
    /// Individual verified file paths from selected «All drives» groups in the open confirmation dialog.
    confirm_drive_files: Vec<(String, String)>,
    /// Current page index when the confirmation dialog paginates drive files.
    confirm_review_page: usize,

    pub(crate) rules: Option<rules::RuleSet>,
    /// Aperto finché il thread delle regole (caricamento e aggiornamento di Winapp2) vive.
    rules_rx: Option<Receiver<rules::RulesMsg>>,
    /// Esito dell'aggiornamento di Winapp2 di questo avvio (`None` = in corso o non partito).
    pub winapp2_update: Option<xiox_rules::updater::UpdateOutcome>,
    rule_sel: HashSet<String>,
    toolchains: HashSet<usize>,
    rule_found: HashMap<String, (String, rules::RuleFound)>,
    catalog_changed: bool,
    rule_cleaned: Vec<(String, String, rules::RuleCleaned)>,
    rule_search: String,
    /// The drive whose «All drives» folders the list shows (`None`: every drive's). Like the search, it only narrows what is shown.
    drive_filter: Option<char>,
    /// Voci native (Appunti, DNS…): selezione `native:<id>` in `rule_sel`.
    natives: Vec<native::NativeItem>,
    native_found: Vec<(String, String, native::NativeFound)>,
    native_cleaned: Vec<(String, String, native::NativeCleaned)>,
    /// Processi attivi: aggiornati a ogni «Analizza» e prima di ogni pulizia.
    processes: rules::Processes,
    /// Il lavoro del thread di analisi e pulizia (quello vero per default).
    workers: CleanupWorkers,
    /// Where the choices are kept between starts ([`prefs`]); `None` keeps them in memory (the tests,
    /// `--only-root`).
    store: Option<xiox_app::prefs::Store>,
    /// Why the last write of the choices failed, shown under the options.
    store_err: Option<String>,
    global_enabled: bool,
    pub(crate) drive_prefs: DriveScanPrefs,
    drive_scan_id: u64,
    drive_found: global::Scan,
    drive_ran: bool,
    /// Where the last analysis spent its time.
    analysis_timing: Option<Timing>,
    drive_selected: BTreeSet<usize>,
    drive_cleaned: Option<DriveCleaned>,
    drive_roots: Option<Vec<PathBuf>>,
}

/// Tutto ciò che il thread di analisi e pulizia riceve: la scelta fatta all'avvio e i segnali di
/// «Annulla». Il thread non legge più lo stato.
pub struct CleanJob {
    projects: crate::rustup_clean::KnownProjects,
    pub cats: Vec<usize>,
    pub natives: Vec<native::NativeItem>,
    pub natives_last: Vec<native::NativeItem>,
    pub dynamic: Vec<(xiox_rules::Cleaner, xiox_rules::Opt)>,
    pub env: Option<xiox_rules::Env>,
    pub previews: HashMap<String, native::NativeFound>,
    categories: Vec<Option<cleaner::Found>>,
    rule_previews: HashMap<String, (String, rules::RuleFound)>,
    pub only_old: bool,
    pub also_clean: bool,
    pub(crate) drive_scan: Option<global::DriveJob>,
    pub files_cancel: xiox_cleaner::Cancel,
    pub cancel: Arc<AtomicBool>,
}

/// Il lavoro di `CleanupState` come puntatore a funzione: quello vero per default, una funzione
/// finta nei test (così `confirm` arriva fino all'avvio senza toccare il motore).
#[derive(Clone, Copy)]
pub struct CleanupWorkers {
    pub job: fn(CleanJob, Outbox<CleanMsg>),
}

impl CleanupWorkers {
    pub const REAL: CleanupWorkers = CleanupWorkers { job: real_job };
}

impl Default for CleanupState {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct FolderMatch<'a> {
    pub(crate) label: &'a str,
    pub(crate) bytes: u64,
    pub(crate) files: u64,
}

impl CleanupState {
    pub fn new() -> Self {
        let mut state = Self::with(native::all(), vec![], CleanupWorkers::REAL);
        state.processes = rules::Processes::current();
        state
    }

    /// Lo stato con altre voci native, altri processi attivi e un altro lavoro (i test).
    pub fn with(
        natives: Vec<native::NativeItem>,
        processes: Vec<String>,
        workers: CleanupWorkers,
    ) -> Self {
        let n = cleaner::CATEGORIES.len();
        CleanupState {
            projects: Default::default(),
            clean_sel: cleaner::CATEGORIES.iter().map(|c| c.default_on).collect(),
            only_old: true,
            hide_empty: true,
            clean_job: None,
            clean_after_analysis: None,
            clean_text: String::new(),
            clean_progress: 0.0,
            found: vec![None; n],
            cleaned: vec![None; n],
            clean_view: CleanView::Empty,
            clean_cancel: None,
            clean_started: Instant::now(),
            clean_report: None,
            clean_chosen: Chosen::default(),
            clean_end: None,
            clean_saved: None,
            confirm_clean: false,
            confirm_warnings: vec![],
            confirm_rows: vec![],
            confirm_cautions: vec![],
            confirm_ack: false,
            confirm_remember: false,
            confirm_keys: vec![],
            confirm_drive_files: vec![],
            confirm_review_page: 0,
            rules: None,
            rules_rx: None,
            winapp2_update: None,
            rule_sel: rules::native_defaults(&natives),
            toolchains: HashSet::new(),
            rule_found: HashMap::new(),
            catalog_changed: false,
            rule_cleaned: vec![],
            rule_search: String::new(),
            drive_filter: None,
            natives,
            native_found: vec![],
            native_cleaned: vec![],
            processes: rules::Processes::new(&processes),
            workers,
            store: None,
            store_err: None,
            global_enabled: false,
            drive_prefs: DriveScanPrefs::default(),
            drive_scan_id: 0,
            drive_found: global::Scan::default(),
            drive_ran: false,
            analysis_timing: None,
            drive_selected: BTreeSet::new(),
            drive_cleaned: None,
            drive_roots: None,
        }
    }

    /// The same state with the choices kept in `store`: those saved there come back now, and every
    /// change of a choice is written there.
    pub fn persisted(mut self, store: xiox_app::prefs::Store) -> Self {
        let saved = match prefs::Prefs::load(&store) {
            Ok(saved) => saved,
            Err(err) => {
                self.store_err = Some(format!("Saved choices could not be loaded: {err}"));
                prefs::Prefs::default()
            }
        };
        saved.apply(
            &mut self.clean_sel,
            &mut self.rule_sel,
            &mut self.only_old,
            &mut self.hide_empty,
            &mut self.drive_prefs,
        );
        self.store = Some(store);
        self
    }

    /// Writes the choices to the store, if there is one.
    fn save(&mut self) {
        let Some(store) = &self.store else { return };
        let choices = prefs::Prefs::capture(
            &self.clean_sel,
            &self.rule_sel,
            &self.natives,
            self.only_old,
            self.hide_empty,
            self.drive_prefs,
        );
        self.store_err = store
            .write(xiox_app::prefs::CLEANUP, &choices)
            .err()
            .map(|e| format!("Choices not saved: {e}"));
    }

    /// Carica le regole esterne in un thread; finché non arrivano, i gruppi dinamici non ci sono.
    /// Poi, se `update`, aggiorna Winapp2 in sottofondo (nessun `join`:
    /// l'uscita non lo aspetta) e ricarica le regole se è arrivata una copia nuova.
    /// `from_process`: solo nella build di debug le regole usano l'ambiente del processo,
    /// così un profilo finto (USERPROFILE, LOCALAPPDATA…) vale anche per loro.
    pub fn start_rules(&mut self, notifier: SharedNotifier, from_process: bool, update: bool) {
        let (tx, rx) = channel();
        self.rules_rx = Some(rx);
        let update = update.then(rules::real_update);
        let outbox = Outbox::new(tx, notifier, SectionId::Cleanup);
        rules::start(
            xiox_rules::updater::data_dir(),
            rules::own_folders,
            move || {
                if from_process {
                    xiox_rules::Env::from_process()
                } else {
                    xiox_rules::Env::for_rules()
                }
            },
            rules::load,
            update,
            move |m| outbox.send(m),
        );
    }

    fn toolchain_row(&self, index: usize) -> String {
        format!("rustup:{}:{index}", self.drive_scan_id)
    }

    fn set_toolchain(&mut self, index: usize, on: bool) {
        if on {
            self.toolchains.insert(index);
            self.rule_sel.insert(crate::rustup_clean::KEY.into());
        } else {
            self.toolchains.remove(&index);
            if self.toolchains.is_empty() {
                self.rule_sel.remove(crate::rustup_clean::KEY);
            }
        }
    }

    fn selected_natives(&self) -> impl Iterator<Item = &native::NativeItem> {
        self.natives
            .iter()
            .filter(|item| self.rule_sel.contains(&rules::native_key(item)))
    }

    fn selected_rule_options(
        &self,
    ) -> impl Iterator<Item = (&xiox_rules::Cleaner, &xiox_rules::Opt)> {
        self.rules
            .iter()
            .flat_map(|rs| &rs.cleaners)
            .flat_map(|c| c.options.iter().map(move |o| (c, o)))
            .filter(|(c, o)| self.rule_sel.contains(&rules::key(c, o)))
    }

    /// Opzioni dinamiche spuntate (cleaner e opzione clonati per il job).
    pub fn chosen_rules(&self) -> Vec<(xiox_rules::Cleaner, xiox_rules::Opt)> {
        self.selected_rule_options()
            .filter(|(c, o)| self.processes.blocked(c, o).is_none())
            .map(|(c, o)| (c.clone(), o.clone()))
            .collect()
    }

    /// Options that may run during cleanup. The worker checks for open apps before each item.
    fn confirm_rule_options(
        &self,
    ) -> impl Iterator<Item = (&xiox_rules::Cleaner, &xiox_rules::Opt)> {
        self.selected_rule_options()
            .filter(|(_, o)| o.unsupported.is_none())
    }

    /// Every supported rule option present on this PC: analyzed read-only on «Analyze» regardless of ticks.
    fn all_analyzable_rules(&self) -> Vec<(xiox_rules::Cleaner, xiox_rules::Opt)> {
        let Some(rs) = &self.rules else { return vec![] };
        rs.cleaners
            .iter()
            .flat_map(|c| c.options.iter().map(move |o| (c, o)))
            .filter(|(_, o)| o.unsupported.is_none())
            .map(|(c, o)| (c.clone(), o.clone()))
            .collect()
    }

    /// Refreshes the running process snapshot (e.g. when returning to Cleanup or focusing the window)
    /// so items blocked by a closed app unlock automatically.
    pub fn refresh_processes(&mut self) {
        if !self.busy() && !self.confirm_clean {
            self.processes = rules::Processes::current();
        }
    }

    pub fn start(&mut self, also_clean: bool, notifier: SharedNotifier) {
        let (cats, dynamic, natives): (Vec<usize>, _, _) = if also_clean {
            (
                (0..self.clean_sel.len())
                    .filter(|&i| self.clean_sel[i])
                    .collect(),
                self.chosen_rules(),
                self.selected_natives().filter(|item| self.processes.native_blocked(item).is_none()).copied().collect(),
            )
        } else {
            (
                (0..self.clean_sel.len()).collect(),
                self.all_analyzable_rules(),
                self.natives.clone(),
            )
        };
        let env = self.rules.as_ref().map(|r| r.env.clone());
        let drive_scan = if also_clean {
            if self.clean_view == CleanView::Analyzed && !self.drive_selected.is_empty() {
                let groups = self.drive_selected.iter().filter_map(|&i| {
                    let group = self.drive_found.groups.get_mut(i)?;
                    group.selectable().then(|| global::CleanGroup {
                        folder: group.folder.clone(),
                        kind_label: group.kind.label(),
                        files: std::mem::take(&mut group.files),
                    })
                }).collect::<Vec<_>>();
                (!groups.is_empty()).then_some(global::DriveJob::Clean { groups })
            } else {
                None
            }
        } else if self.global_enabled && self.drive_prefs.active() {
            Some(global::DriveJob::Analyze {
                roots: self.drive_roots.clone(),
                prefs: self.drive_prefs,
                limits: global::Limits::DEFAULT,
            })
        } else {
            None
        };
        let chosen_drive = match &drive_scan {
            Some(global::DriveJob::Clean { groups }) => groups
                .iter()
                .map(|g| format!("{} ({})", g.folder.display(), g.kind_label))
                .collect(),
            _ => Vec::new(),
        };
        self.clean_chosen = Chosen {
            cats: cats.clone(),
            others: natives
                .iter()
                .map(|i| (rules::native_key(i), i.label.to_string()))
                .chain(
                    dynamic
                        .iter()
                        .map(|(c, o)| (rules::key(c, o), rules::row_label(c, o))),
                )
                .collect(),
            drive: chosen_drive,
        };
        self.clean_end = None;
        // «Clean free space» gira dopo tutto il resto (anche le opzioni
        // dinamiche), perché sovrascriva anche ciò che le altre voci cancellano.
        let (natives, natives_last) = native::split_last(natives);
        let (tx, rx) = channel();
        self.clean_job = Some(rx);
        let categories = std::mem::replace(&mut self.found, vec![None; self.clean_sel.len()]);
        let rule_previews = std::mem::take(&mut self.rule_found);
        self.catalog_changed = false;
        self.cleaned = vec![None; self.clean_sel.len()];
        self.rule_cleaned.clear();
        // A native cleaner only receives candidates from the displayed analysis.
        let previews = if also_clean && self.clean_view == CleanView::Analyzed {
            std::mem::take(&mut self.native_found).into_iter()
                .filter(|(k, _, _)| self.rule_sel.contains(k))
                .map(|(key, _, found)| {
                    let found = if key == crate::rustup_clean::KEY {
                        let indices = (0..found.items.len()).filter(|i| self.toolchains.contains(i));
                        crate::rustup_clean::selection(&found, indices)
                    } else {
                        found
                    };
                    (key, found)
                })
                .collect()
        } else {
            HashMap::new()
        };
        self.drive_scan_id = NEXT_DRIVE_SCAN.fetch_add(1, Ordering::Relaxed);
        self.drive_found = global::Scan::default();
        self.drive_ran = false;
        self.analysis_timing = None;
        self.drive_selected.clear();
        self.drive_cleaned = None;
        self.toolchains.clear();
        self.rule_sel.remove(crate::rustup_clean::KEY);
        self.native_found.clear();
        self.native_cleaned.clear();
        self.clean_view = if also_clean {
            CleanView::Cleaned
        } else {
            CleanView::Analyzed
        };
        self.clean_report = None;
        self.clean_saved = None;
        self.clean_started = Instant::now();
        let files_cancel = xiox_cleaner::Cancel::default();
        let cancel = Arc::new(AtomicBool::new(false));
        self.clean_cancel = Some((files_cancel.clone(), cancel.clone()));
        let only_old = self.only_old;
        // L'avanzamento riparte da zero: la barra non mostra quello del lavoro di prima.
        self.clean_progress = 0.0;
        self.clean_text.clear();
        let job = CleanJob {
            projects: self.projects.clone(),
            cats,
            natives,
            natives_last,
            dynamic,
            env,
            previews,
            categories: if also_clean { categories } else { Vec::new() },
            rule_previews: if also_clean { rule_previews } else { HashMap::new() },
            only_old,
            also_clean,
            drive_scan,
            files_cancel,
            cancel,
        };
        let work = self.workers.job;
        std::thread::spawn(move || work(job, Outbox::new(tx, notifier, SectionId::Cleanup)));
    }

    /// Fine dell'analisi o della pulizia (`died`: il thread è morto senza `Done`): dopo una
    /// pulizia, il resoconto di tutte le voci, anche di quelle che non hanno mai risposto.
    pub fn finish(&mut self, died: bool) {
        self.clean_job = None;
        let cancelled = self
            .clean_cancel
            .take()
            .is_some_and(|(f, a)| f.is_cancelled() || a.load(Ordering::SeqCst));
        let end = if died {
            CleanEnd::Died
        } else if cancelled {
            CleanEnd::Cancelled
        } else {
            CleanEnd::Done
        };
        self.clean_end = Some(end);
        if let Some(notifier) = self.clean_after_analysis.take() {
            if self.analysis_ready() && self.direct_selection().is_ok() {
                self.start(true, notifier);
                return;
            }
        }
        if self.catalog_changed && self.clean_view == CleanView::Analyzed {
            self.release();
            return;
        }
        if self.clean_view == CleanView::Cleaned {
            let elapsed = self.clean_started.elapsed().as_millis() as u64;
            let mut report = clean_report(
                &self.cleaned,
                &self.native_cleaned,
                &self.rule_cleaned,
                &self.clean_chosen,
                elapsed,
                end,
            );
            if let Some(dc) = &self.drive_cleaned {
                apply_drive_cleaned(&mut report, dc);
            } else if !self.clean_chosen.drive.is_empty() {
                let never = if end == CleanEnd::Died {
                    "Not run: cleanup stopped by an internal error"
                } else {
                    "Cancelled"
                };
                for label in &self.clean_chosen.drive {
                    report
                        .skipped
                        .push((PathBuf::from(label), never.to_string()));
                }
            }
            self.clean_report = Some(report);
        }
    }

    /// «Annulla»: ferma le categorie, le voci native e le opzioni dinamiche.
    pub fn cancel(&self) {
        if let Some((files, other)) = &self.clean_cancel {
            files.cancel();
            other.store(true, Ordering::SeqCst);
        }
    }

    pub fn cancelling(&self) -> bool {
        self.clean_cancel
            .as_ref()
            .is_some_and(|(f, a)| f.is_cancelled() || a.load(Ordering::SeqCst))
    }

    /// Un lavoro di pulizia o di analisi è in corso.
    pub fn busy(&self) -> bool {
        self.clean_job.is_some()
    }

    pub(crate) fn cleaning(&self) -> bool {
        self.clean_view == CleanView::Cleaned
    }

    pub(crate) fn will_clean(&self) -> bool {
        self.clean_after_analysis.is_some()
    }

    pub(crate) fn enable_global_search(mut self) -> Self {
        self.global_enabled = true;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_drive_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.global_enabled = true;
        self.drive_roots = Some(roots);
        self
    }

    /// Cleanup candidates inside a Storage folder, from the last completed preview.
    pub(crate) fn preview_in(&self, folder: &Path) -> Option<Vec<FolderMatch<'_>>> {
        if !self.analysis_ready() {
            return None;
        }
        let key = xiox_model::path_key(folder);
        let prefix = format!("{}\\", key.trim_end_matches('\\'));
        let inside = |path: &Path| {
            path.starts_with(folder) || {
                let path_key = xiox_model::path_key(path);
                path_key == key || path_key.starts_with(&prefix)
            }
        };
        let mut matches = Vec::new();
        let mut include_files = |label, entries: &[(PathBuf, u64)]| {
            let (mut bytes, mut files) = (0u64, 0u64);
            for (_, size) in entries.iter().filter(|(path, _)| inside(path)) {
                bytes = bytes.saturating_add(*size);
                files += 1;
            }
            if files > 0 {
                matches.push(FolderMatch {
                    label,
                    bytes,
                    files,
                });
            }
        };
        for (category, found) in cleaner::CATEGORIES.iter().zip(&self.found) {
            if let Some(found) = found {
                include_files(category.name, &found.files);
            }
        }
        for (label, found) in self.rule_found.values() {
            if !found.cancelled {
                include_files(label, &found.files);
            }
        }
        for (_, label, found) in &self.native_found {
            let mut candidates = found
                .candidates
                .iter()
                .filter(|candidate| inside(&candidate.path))
                .peekable();
            if candidates.peek().is_some() {
                let (bytes, files) = candidates.fold((0u64, 0u64), |(bytes, files), candidate| {
                    (
                        bytes.saturating_add(candidate.bytes),
                        files.saturating_add(candidate.files),
                    )
                });
                matches.push(FolderMatch {
                    label,
                    bytes,
                    files,
                });
            }
        }
        for group in &self.drive_found.groups {
            let mut files = 0;
            let mut bytes = 0u64;
            for file in group.files.iter().filter(|file| inside(&file.path)) {
                files += 1;
                bytes = bytes.saturating_add(file.bytes);
            }
            if files > 0 {
                matches.push(FolderMatch { label: group.kind.label(), files, bytes });
            }
        }
        matches.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.label.cmp(b.label)));
        Some(matches)
    }

    /// Almeno una voce da pulire è scelta (e non bloccata): abilita «Analizza» e «Avvia pulizia».
    pub fn any_selected(&self) -> bool {
        !self.drive_selected.is_empty()
            || self.clean_sel.iter().any(|&b| b)
            || !rules::active_natives(&self.natives, &self.rule_sel, &self.processes).is_empty()
            || self.rules.as_ref().is_some_and(|rs| {
                !rules::active_choices(&rs.cleaners, &self.rule_sel, &self.processes).is_empty()
            })
    }

    /// "<voce>: <avviso>" per ogni voce nativa e "<cleaner> – <opzione>: <avviso>"
    /// per ogni opzione dinamica spuntata, non bloccata, con un avviso.
    pub fn rule_warnings(&self) -> Vec<String> {
        // Solo le scelte che si pulirebbero davvero (non quelle bloccate).
        let active = rules::active_natives(&self.natives, &self.rule_sel, &self.processes);
        let mut out = rules::native_warnings(&active);
        // Le voci con anteprima usano l'ultima «Analisi» solo se la vista è ancora quella (vedi `start`).
        let analyzed = self.clean_view == CleanView::Analyzed;
        let shown = |i: &native::NativeItem| {
            let key = rules::native_key(i);
            analyzed
                .then(|| {
                    self.native_found
                        .iter()
                        .find(|(k, _, _)| *k == key)
                        .map(|(_, _, f)| if key == crate::rustup_clean::KEY {
                            self.toolchains.len() as u64
                        } else {
                            f.items.len() as u64
                        })
                })
                .flatten()
        };
        out.extend(rules::preview_notes(&active, &shown));
        if let Some(rs) = &self.rules {
            out.extend(rules::choice_warnings(&rules::active_choices(
                &rs.cleaners,
                &self.rule_sel,
                &self.processes,
            )));
        }
        out
    }

    /// Raccoglie ciò che i thread di lavoro hanno mandato (le regole e la pulizia).
    pub fn poll(&mut self) {
        if let Some(rx) = &self.rules_rx {
            let mut ended = false;
            loop {
                match rx.try_recv() {
                    Ok(rules::RulesMsg::Loaded(set)) => {
                        if self.clean_view == CleanView::Analyzed {
                            self.catalog_changed = true;
                        }
                        self.rules = Some(set);
                        // The warnings of an open confirmation describe the rules it was opened
                        // for: new ones close it, and «Clean» opens it again with theirs.
                        self.confirm_clean = false;
                        self.confirm_ack = false;
                        self.confirm_remember = false;
                        self.confirm_keys.clear();
                        self.confirm_drive_files.clear();
                        self.confirm_review_page = 0;
                    }
                    Ok(rules::RulesMsg::Updated(outcome)) => self.winapp2_update = Some(outcome),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        ended = true;
                        break;
                    }
                }
            }
            if ended {
                self.rules_rx = None;
            }
        }
        if self.catalog_changed && !self.busy() && self.clean_view == CleanView::Analyzed {
            self.release();
        }
        if let Some(rx) = &self.clean_job {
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
                    CleanMsg::Progress(t, p) => {
                        self.clean_text = t;
                        self.clean_progress = p;
                    }
                    CleanMsg::Analyzed(i, f) => self.found[i] = Some(f),
                    CleanMsg::Cleaned(i, f, c) => {
                        self.found[i] = Some(f);
                        self.cleaned[i] = Some(c);
                    }
                    CleanMsg::Rule(key, label, f, c) => {
                        if let Some(c) = c {
                            self.rule_cleaned.push((key.clone(), label.clone(), c));
                        }
                        self.rule_found.insert(key, (label, f));
                    }
                    CleanMsg::Native(key, label, f, c) => {
                        if let Some(c) = c {
                            self.native_cleaned.push((key.clone(), label.clone(), c));
                        }
                        self.native_found.push((key, label, f));
                    }
                    CleanMsg::DriveScanned(scan) => {
                        self.drive_found = scan;
                        self.drive_ran = true;
                    }
                    CleanMsg::DriveCleaned(cleaned) => {
                        self.drive_cleaned = Some(cleaned);
                    }
                    CleanMsg::Timed(timing) => self.analysis_timing = Some(timing),
                    CleanMsg::Done => done = true,
                }
            }
            // Thread morto senza `Done` (panic): il resoconto con quello che è arrivato.
            if done || gone {
                self.finish(!done);
            }
        }
    }
}

/// What the page asks of Cleanup (`CleanupIntent`). Each intent refuses, with a reason in English
/// (`Err`), whatever the page must not do now: the caller (the Tauri command) turns
/// it into a `CmdError { kind: "refused" }`. A refused intent changes nothing.
impl CleanupState {
    /// A job runs: nothing may change under it.
    fn idle(&self) -> Result<(), String> {
        if self.busy() {
            return Err(BUSY.into());
        }
        Ok(())
    }

    /// No job and no confirmation, whose warnings describe the choice.
    fn unlocked(&self) -> Result<(), String> {
        self.idle()?;
        if self.confirm_clean {
            return Err(DIALOG_OPEN.into());
        }
        Ok(())
    }

    /// Choices and settings: unlocked, and no report on screen (it is closed first, or replaced
    /// by a new analysis).
    fn editable(&self) -> Result<(), String> {
        self.unlocked()?;
        if self.clean_view == CleanView::Cleaned {
            return Err(REPORT_OPEN.into());
        }
        Ok(())
    }

    /// The unified categories of the list in `rules::GROUP_ORDER` order (`Windows`, `Browser`,
    /// `Development & AI`, `Apps`, any extra groups alphabetically) followed by `Community (Winapp2)`
    /// when Winapp2 sections are loaded.
    pub(crate) fn groups(&self) -> Vec<Group> {
        struct UnifiedGroup {
            name: String,
            builtin: Vec<usize>,
            natives: Vec<usize>,
            cleaners: Vec<usize>,
        }
        let mut unified: Vec<UnifiedGroup> = Vec::new();
        for (i, c) in cleaner::CATEGORIES.iter().enumerate() {
            match unified.iter_mut().find(|g| g.name == c.group) {
                Some(g) => g.builtin.push(i),
                None => unified.push(UnifiedGroup {
                    name: c.group.to_string(),
                    builtin: vec![i],
                    natives: Vec::new(),
                    cleaners: Vec::new(),
                }),
            }
        }
        for (g, nat, idx) in self.rule_groups() {
            match unified.iter_mut().find(|u| u.name == g) {
                Some(u) => {
                    u.natives.extend(nat);
                    u.cleaners.extend(idx);
                }
                None => unified.push(UnifiedGroup {
                    name: g,
                    builtin: Vec::new(),
                    natives: nat,
                    cleaners: idx,
                }),
            }
        }
        let rank = |g: &str| {
            rules::GROUP_ORDER
                .iter()
                .position(|o| *o == g)
                .unwrap_or(rules::GROUP_ORDER.len())
        };
        unified.sort_by_key(|g| (rank(&g.name), g.name.to_lowercase()));
        let mut groups: Vec<Group> = unified
            .into_iter()
            .map(|g| Group {
                id: format!("{GROUP_PREFIX}{}", g.name),
                name: g.name,
                members: Members::Unified {
                    builtin: g.builtin,
                    natives: g.natives,
                    cleaners: g.cleaners,
                },
            })
            .collect();
        if self
            .rules
            .as_ref()
            .is_some_and(|rs| !rs.sections.is_empty())
        {
            groups.push(Group {
                id: WINAPP2.into(),
                name: rules::WINAPP2_GROUP.into(),
                members: Members::Winapp2,
            });
        }
        if self.global_enabled {
            groups.push(Group {
                id: DRIVE_SCAN_GROUP.into(),
                name: "All drives".into(),
                members: Members::DriveScan,
            });
        }
        groups
    }

    /// The groups of the rules panel: (group, natives, cleaners) as `rules::panel_groups` has them.
    pub fn rule_groups(&self) -> Vec<(String, Vec<usize>, Vec<usize>)> {
        rules::panel_groups(
            self.rules.as_ref().map_or(&[][..], |rs| &rs.groups[..]),
            &self.natives,
        )
    }

    /// A row id of the contract: `cat:<index>` a built-in category, `native:<id>` a native item,
    /// `<cleaner>/<option>` a rule, the id of a category of the list (`builtin:<group>`,
    /// `rules:<group>`, `winapp2`: its box) or of a section of Winapp2 (`section:<name>`: its box).
    /// Anything unknown is not choosable, and neither is a row the list shows disabled (an
    /// unsupported option, a program that runs).
    pub fn toggle(&mut self, row: &str) -> Result<(), String> {
        self.editable()?;
        self.toggle_row(row)?;
        if !row.starts_with(DRIVE_ROW_PREFIX) {
            self.save();
        }
        Ok(())
    }

    pub(super) fn drive_row_prefix(&self) -> String {
        format!("{DRIVE_ROW_PREFIX}{}:", self.drive_scan_id)
    }

    fn parse_drive_row(&self, row: &str) -> Option<usize> {
        row.strip_prefix(&self.drive_row_prefix())
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&i| {
                self.clean_view == CleanView::Analyzed
                    && self.drive_prefs.enabled
                    && self
                        .drive_found
                        .groups
                        .get(i)
                        .is_some_and(|g| self.drive_prefs.includes(g.kind) && g.selectable())
            })
    }

    /// [`toggle`](Self::toggle) once the page may change its choices.
    fn toggle_row(&mut self, row: &str) -> Result<(), String> {
        if self.groups().iter().any(|g| g.id == row) {
            return self.toggle_group(row);
        }
        if row.starts_with(view::SECTION_ROW) {
            return self.toggle_section(row);
        }
        if row.starts_with(DRIVE_ROW_PREFIX) {
            let index = self
                .parse_drive_row(row)
                .ok_or("That result is unavailable. Use the rows from the current analysis.")?;
            if !self.drive_selected.remove(&index) {
                self.drive_selected.insert(index);
            }
            return Ok(());
        }
        let unknown = || format!("“{row}” is not a row that can be chosen.");
        if row == crate::rustup_clean::KEY {
            return Err("Choose individual toolchains after Analyze.".into());
        }
        if row.starts_with("rustup:") {
            let item = self.natives.iter().find(|it| it.id == crate::rustup_clean::ID).ok_or_else(unknown)?;
            if let Some(why) = self.processes.native_blocked(item) {
                return Err(why);
            }
            let found = self.native_found_of(crate::rustup_clean::KEY).ok_or_else(unknown)?;
            let index = (0..found.items.len()).find(|&i| self.toolchain_row(i) == row).ok_or_else(unknown)?;
            self.set_toolchain(index, !self.toolchains.contains(&index));
            return Ok(());
        }
        if let Some(n) = row.strip_prefix("cat:") {
            let i = n
                .parse::<usize>()
                .ok()
                .filter(|i| i.to_string() == n && *i < self.clean_sel.len())
                .ok_or_else(unknown)?;
            self.clean_sel[i] = !self.clean_sel[i];
            return Ok(());
        }
        let blocked = if row.starts_with(rules::NATIVE_PREFIX) {
            let item = self
                .natives
                .iter()
                .find(|i| rules::native_key(i) == row)
                .ok_or_else(unknown)?;
            self.processes.native_blocked(item)
        } else {
            let rs = self.rules.as_ref().ok_or_else(unknown)?;
            let (c, o) = rs
                .cleaners
                .iter()
                .flat_map(|c| c.options.iter().map(move |o| (c, o)))
                .find(|(c, o)| rules::key(c, o) == row)
                .ok_or_else(unknown)?;
            self.processes.blocked(c, o)
        };
        if let Some(why) = blocked {
            return Err(why);
        }
        if !self.rule_sel.remove(row) {
            self.rule_sel.insert(row.to_string());
        }
        Ok(())
    }

    /// The box of a category: when every row it can tick is ticked they all go off, otherwise they all
    /// go on. It acts on what the list shows (the search may hide some rows) and never on a row that
    /// is blocked or at the Caution level.
    fn toggle_group(&mut self, id: &str) -> Result<(), String> {
        let shown = self.shown_groups(false);
        let group = shown
            .iter()
            .find(|g| g.id == id)
            .ok_or_else(|| CATEGORY_HIDDEN.to_string())?;
        let ticks: Vec<&view::Entry> = group
            .entries
            .iter()
            .filter(|e| view::eligible(&e.row))
            .collect();
        if ticks.is_empty() {
            return Err(NOTHING_TO_TICK.into());
        }
        let on = !ticks.iter().all(|e| e.row.check == crate::view::Check::On);
        let ids: Vec<String> = ticks.iter().map(|e| e.row.id.clone()).collect();
        for row in &ids {
            self.set_chosen(row, on);
        }
        Ok(())
    }

    /// The box of a section of Winapp2: the same rule as a category's box, over the section's rows the list shows.
    fn toggle_section(&mut self, id: &str) -> Result<(), String> {
        let rows = self.list_rows(self.shown_groups(false), false);
        let (ids, on) =
            crate::view::header_toggle(&rows, id).ok_or_else(|| CATEGORY_HIDDEN.to_string())?;
        if ids.is_empty() {
            return Err(NOTHING_TO_TICK.into());
        }
        for row in &ids {
            self.set_chosen(row, on);
        }
        Ok(())
    }

    /// «Select all» / «None» of the list: `on == true` ticks every visible non-Caution row;
    /// `on == false` clears every visible ticked row, including Caution rows.
    pub fn select_all(&mut self, on: bool) -> Result<(), String> {
        self.editable()?;
        let ids: Vec<String> = self
            .shown_groups(false)
            .into_iter()
            .flat_map(|g| g.entries)
            .filter(|e| {
                if on {
                    view::eligible(&e.row)
                } else {
                    e.row.kind == crate::view::RowKind::Item
                        && e.row.enabled
                        && e.row.check != crate::view::Check::None
                }
            })
            .map(|e| e.row.id)
            .collect();
        if ids.is_empty() && (on || self.drive_selected.is_empty()) {
            return Err(NOTHING_TO_TICK.into());
        }
        for row in &ids {
            self.set_chosen(row, on);
        }
        if !on && self.rule_search.trim().is_empty() && self.drive_filter.is_none() {
            self.drive_selected.clear();
        }
        self.save();
        Ok(())
    }

    /// Sets the choice of a row of the list (`cat:<index>`, a native, an option key, or clearing a
    /// drive-discovered folder) without the checks of `toggle`: the ids come from rows the list shows
    /// ticked-able. Drive-discovered folders are never ticked in bulk.
    fn set_chosen(&mut self, row: &str, on: bool) {
        if row.starts_with("rustup:") {
            if !on {
                if let Some(i) = row.rsplit(':').next().and_then(|s| s.parse().ok()) {
                    self.set_toolchain(i, false);
                }
            }
            return;
        }
        if row.starts_with(DRIVE_ROW_PREFIX) {
            if !on {
                if let Some(i) = self.parse_drive_row(row) {
                    self.drive_selected.remove(&i);
                }
            }
            return;
        }
        if let Some(i) = row
            .strip_prefix("cat:")
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|&i| i < self.clean_sel.len())
        {
            self.clean_sel[i] = on;
        } else if on {
            self.rule_sel.insert(row.to_string());
        } else {
            self.rule_sel.remove(row);
        }
    }

    pub fn set_only_old(&mut self, on: bool) -> Result<(), String> {
        self.editable()?;
        if self.only_old != on && self.clean_view == CleanView::Analyzed {
            self.release();
        }
        self.only_old = on;
        self.save();
        Ok(())
    }

    pub fn set_hide_empty(&mut self, on: bool) -> Result<(), String> {
        self.editable()?;
        self.hide_empty = on;
        self.save();
        Ok(())
    }

    pub fn set_drive_scan(&mut self, on: bool) -> Result<(), String> {
        self.editable()?;
        if !self.global_enabled {
            return Err("Full-disk scan is unavailable in this window.".into());
        }
        self.drive_prefs.enabled = on;
        if !on {
            self.drive_selected.clear();
        }
        self.save();
        Ok(())
    }

    pub fn set_drive_type(
        &mut self,
        target: crate::view::DriveScanKind,
        on: bool,
    ) -> Result<(), String> {
        self.editable()?;
        if !self.global_enabled {
            return Err("Full-disk scan is unavailable in this window.".into());
        }
        self.drive_prefs.set_kind(target, on);
        if !on {
            let prefs = self.drive_prefs;
            self.drive_selected.retain(|&i| {
                self.drive_found
                    .groups
                    .get(i)
                    .is_some_and(|g| prefs.includes(g.kind))
            });
        }
        self.save();
        Ok(())
    }

    /// The search box: it filters every category of the list and only changes what is shown, so it is
    /// never refused.
    pub fn set_search(&mut self, text: &str) {
        self.rule_search = text.to_string();
    }

    /// The drive filter of the «All drives» folders: like the search it only changes what is shown, so it is
    /// never refused. Anything that is not a letter shows every drive.
    pub fn set_drive(&mut self, letter: Option<char>) {
        self.drive_filter = letter
            .filter(char::is_ascii_alphabetic)
            .map(|letter| letter.to_ascii_uppercase());
    }

    fn loading_rules(&self) -> bool {
        self.rules.is_none() && self.rules_rx.is_some()
    }

    fn check_analysis(&self) -> Result<(), String> {
        self.unlocked()?;
        if self.loading_rules() {
            return Err("Loading cleanup rules. Wait for Analyze to become available.".into());
        }
        Ok(())
    }

    /// «Analyze»: scans all present items read-only (including unticked, Caution, and running apps),
    /// nothing deleted. A report on screen is replaced.
    pub fn analyze(&mut self, notifier: SharedNotifier) -> Result<(), String> {
        self.check_analysis()?;
        self.refresh_processes();
        self.start(false, notifier);
        Ok(())
    }

    fn direct_selection(&self) -> Result<(), &'static str> {
        if !self.any_selected() {
            return Err(NOTHING);
        }
        if self.always_confirm()
            || self.selected_natives().any(|item| {
                (item.warning.is_some() || item.needs_preview) && self.processes.native_blocked(item).is_none()
            })
            || self.selected_rule_options().any(|(c, o)| {
                o.warning.is_some() && self.processes.blocked(c, o).is_none()
            })
        {
            return Err("Some selected items require review. Use Analyze, then Clean.");
        }
        Ok(())
    }

    pub(crate) fn analyze_and_clean(&mut self, notifier: SharedNotifier) -> Result<(), String> {
        self.check_analysis()?;
        if self.clean_view == CleanView::Cleaned {
            return Err(REPORT_OPEN.into());
        }
        self.direct_selection()?;
        // Keep the process snapshot that determined the visible ticks. Workers recheck before deletion.
        self.start(false, notifier.clone());
        self.clean_after_analysis = Some(notifier);
        Ok(())
    }

    /// Preview notes (for `needs_preview` items) shown in the confirmation dialog.
    fn preview_warnings(&self) -> Vec<String> {
        let selected: Vec<_> = self.selected_natives().collect();
        let analyzed = self.clean_view == CleanView::Analyzed;
        let shown = |i: &native::NativeItem| {
            let key = rules::native_key(i);
            analyzed
                .then(|| {
                    self.native_found
                        .iter()
                        .find(|(k, _, _)| *k == key)
                        .map(|(_, _, f)| if key == crate::rustup_clean::KEY {
                            self.toolchains.len() as u64
                        } else {
                            f.items.len() as u64
                        })
                })
                .flatten()
        };
        let mut notes = rules::preview_notes(&selected, &shown);
        for item in selected.into_iter().filter(|item| copies::manual(item.id)) {
            let key = rules::native_key(item);
            if let Some((_, _, found)) = self.native_found.iter().find(|(k, _, _)| *k == key) {
                notes.extend(found.candidates.iter().map(|copy| {
                    format!("{} ({})", copy.path.display(), sys::fmt_size(copy.bytes))
                }));
            }
        }
        notes
    }

    /// Caution items `(label, warning)` in the scope of the confirmation.
    fn selected_cautions(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for item in self.selected_natives() {
            if let Some(w) = item.warning {
                let text = match item.warning_extra {
                    Some(extra) => format!("{w} ({})", extra()),
                    None => w.to_string(),
                };
                out.push((item.label.to_string(), text));
            }
        }
        for (c, o) in self.confirm_rule_options() {
            if let Some(w) = &o.warning {
                out.push((rules::row_label(c, o), w.clone()));
            }
        }
        if !self.drive_selected.is_empty() {
            out.push((
                "All drives".into(),
                "Matched by folder or file name across local drives. Review the file paths below before deleting. Files that changed or are open for writing will be left in place."
                    .into(),
            ));
        }
        out
    }

    fn selected_drive_confirm_files(&self) -> Vec<(String, String)> {
        if self.clean_view != CleanView::Analyzed {
            return Vec::new();
        }
        self.drive_selected
            .iter()
            .filter_map(|&i| self.drive_found.groups.get(i))
            .flat_map(|g| &g.files)
            .map(|file| (file.path.display().to_string(), sys::fmt_size(file.bytes)))
            .collect()
    }

    /// Itemized `(label, size)` rows for the confirmation dialog, largest first.
    fn selected_confirm_rows(&self) -> Vec<(String, String)> {
        let mut entries: Vec<(u64, String, String)> = Vec::new();
        for (i, c) in cleaner::CATEGORIES.iter().enumerate() {
            if !self.clean_sel[i] {
                continue;
            }
            let found = self.found[i]
                .as_ref()
                .filter(|_| self.clean_view == CleanView::Analyzed);
            let bytes = found.map_or(0, |f| f.bytes);
            let size = found.map_or_else(|| "—".into(), |f| sys::fmt_size(f.bytes));
            entries.push((bytes, c.name.to_string(), size));
        }
        for item in self.selected_natives() {
            if let Some(why) = self.processes.native_blocked(item) {
                entries.push((0, item.label.to_string(), why));
                continue;
            }
            let key = rules::native_key(item);
            if key == crate::rustup_clean::KEY {
                if let Some(found) = self.native_found_of(&key) {
                    for (i, (name, c)) in found.items.iter().zip(&found.candidates).enumerate() {
                        if self.toolchains.contains(&i) {
                            entries.push((c.bytes, format!("Rust {name}"), sys::fmt_size(c.bytes)));
                        }
                    }
                }
                continue;
            }
            let found = self
                .native_found
                .iter()
                .find(|(k, _, _)| *k == key)
                .map(|(_, _, f)| f)
                .filter(|_| self.clean_view == CleanView::Analyzed);
            let bytes = found.map_or(0, |f| f.bytes);
            let size = match found {
                Some(f) => f
                    .size_text
                    .clone()
                    .unwrap_or_else(|| sys::fmt_size(f.bytes)),
                None => "—".into(),
            };
            entries.push((bytes, item.label.to_string(), size));
        }
        for (c, o) in self.confirm_rule_options() {
            let label = rules::row_label(c, o);
            if let Some(why) = self.processes.blocked(c, o) {
                entries.push((0, label, why));
                continue;
            }
            let key = rules::key(c, o);
            let found = self
                .rule_found
                .get(&key)
                .map(|(_, f)| f)
                .filter(|_| self.clean_view == CleanView::Analyzed);
            let bytes = found.map_or(0, |f| f.bytes);
            let size = found.map_or_else(|| "—".into(), |f| sys::fmt_size(f.bytes));
            entries.push((bytes, label, size));
        }
        entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        entries
            .into_iter()
            .map(|(_, name, size)| (name, size))
            .collect()
    }

    /// The selection is stable when apps open or close, and covers the worker's entire scope.
    fn selected_confirm_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        for (i, c) in cleaner::CATEGORIES.iter().enumerate() {
            if self.clean_sel[i] {
                keys.push(format!("cat:{}", c.name));
            }
        }
        keys.extend(self.selected_natives().map(rules::native_key));
        keys.extend(self.confirm_rule_options().map(|(c, o)| rules::key(c, o)));
        keys
    }

    pub(crate) fn analysis_ready(&self) -> bool {
        self.clean_view == CleanView::Analyzed && self.clean_end == Some(CleanEnd::Done)
            && !self.catalog_changed
    }

    /// «Clean N items»: opens the confirmation, with itemized rows, Caution warnings and preview
    /// notes of what is chosen, for the analysis on screen.
    pub fn request_clean(&mut self) -> Result<(), String> {
        self.unlocked()?;
        if !self.analysis_ready() {
            return Err(NO_ANALYSIS.into());
        }
        if !self.any_selected() {
            return Err(NOTHING.into());
        }
        self.confirm_warnings = self.preview_warnings();
        self.confirm_rows = self.selected_confirm_rows();
        self.confirm_cautions = self.selected_cautions();
        self.confirm_keys = self.selected_confirm_keys();
        self.confirm_drive_files = self.selected_drive_confirm_files();
        self.confirm_review_page = 0;
        self.confirm_ack = false;
        self.confirm_remember = false;
        self.confirm_clean = true;
        Ok(())
    }

    fn always_confirm(&self) -> bool {
        !self.drive_selected.is_empty()
            || !self.toolchains.is_empty()
            || self.selected_natives().any(|item| copies::manual(item.id) || crate::winupdate::always_confirm(item.id))
    }

    /// Opens the confirmation dialog, or starts cleaning directly when every selected item was
    /// already confirmed with "Don't ask again" in the past. Selections that include «All drives»
    /// items always open the confirmation dialog.
    pub(crate) fn open_or_skip_confirm(
        &mut self,
        notifier: SharedNotifier,
        confirmed: &crate::confirmations::Confirmations,
    ) -> Result<(), String> {
        self.unlocked()?;
        if !self.analysis_ready() {
            return Err(NO_ANALYSIS.into());
        }
        if !self.any_selected() {
            return Err(NOTHING.into());
        }
        let keys = self.selected_confirm_keys();
        if !self.always_confirm() && confirmed.all_cleanup_confirmed(&keys) {
            self.start(true, notifier);
            return Ok(());
        }
        self.request_clean()
    }

    /// The «I have read the warnings» box of the open confirmation dialog.
    pub fn set_ack(&mut self, on: bool) -> Result<(), String> {
        self.idle()?;
        if !self.confirm_clean {
            return Err(NO_DIALOG.into());
        }
        if self.confirm_cautions.is_empty() {
            return Err(NO_WARNINGS.into());
        }
        self.confirm_ack = on;
        Ok(())
    }

    /// The «Don't ask again for these items» box of the open confirmation dialog.
    pub fn set_remember(&mut self, on: bool) -> Result<(), String> {
        self.idle()?;
        if !self.confirm_clean {
            return Err(NO_DIALOG.into());
        }
        if self.always_confirm() {
            return Err("These items always require confirmation.".into());
        }
        self.confirm_remember = on;
        Ok(())
    }

    /// Moves through pages of individual drive-discovered files in the open confirmation dialog.
    pub fn set_review_page(&mut self, next: bool) -> Result<(), String> {
        self.idle()?;
        if !self.confirm_clean {
            return Err(NO_DIALOG.into());
        }
        if self.confirm_drive_files.is_empty() {
            return Err("No file pages to review.".into());
        }
        let total = self.confirm_rows.len() + self.confirm_drive_files.len();
        if next && (self.confirm_review_page + 1) * global::REVIEW_PAGE_SIZE < total {
            self.confirm_review_page += 1;
        } else if !next {
            self.confirm_review_page = self.confirm_review_page.saturating_sub(1);
        }
        Ok(())
    }

    /// «Continue» in the confirmation: closes it, cleans, and returns the confirmed item keys
    /// when «Don't ask again for these items» was ticked.
    pub(crate) fn confirm_and_remember(
        &mut self,
        notifier: SharedNotifier,
    ) -> Result<Option<Vec<String>>, String> {
        self.idle()?;
        if !self.confirm_clean {
            return Err(NO_DIALOG.into());
        }
        if !self.confirm_cautions.is_empty() && !self.confirm_ack {
            return Err(NOT_READY.into());
        }
        if !self.analysis_ready() {
            return Err(NO_ANALYSIS.into());
        }
        let remember = self.confirm_remember && !self.always_confirm();
        let keys = std::mem::take(&mut self.confirm_keys);
        self.confirm_clean = false;
        self.confirm_ack = false;
        self.confirm_remember = false;
        self.confirm_drive_files.clear();
        self.confirm_review_page = 0;
        if !self.any_selected() {
            return Err(NOTHING.into());
        }
        self.start(true, notifier);
        Ok(remember.then_some(keys))
    }

    /// «Continue» in the confirmation: closes it and cleans. Only from the open dialog; refuses
    /// until Caution warnings are acknowledged when any Caution item is selected.
    pub fn confirm(&mut self, notifier: SharedNotifier) -> Result<(), String> {
        self.confirm_and_remember(notifier).map(|_| ())
    }

    /// «Cancel» in the confirmation (and Esc): nothing runs.
    pub fn close_confirm(&mut self) {
        self.confirm_clean = false;
        self.confirm_ack = false;
        self.confirm_remember = false;
        self.confirm_keys.clear();
        self.confirm_drive_files.clear();
        self.confirm_review_page = 0;
    }

    /// «Cancel» during an analysis or a cleaning: the workers stop before the next item. A
    /// cleaning then ends with a report of what was done (`cancelled`); an analysis with what it had.
    pub fn cancel_job(&mut self) -> Result<(), String> {
        if !self.busy() || self.clean_cancel.is_none() {
            return Err(NOTHING_TO_CANCEL.into());
        }
        self.cancel();
        Ok(())
    }

    /// Closing a report (the page's «Close» over it): the analysis and the report go, the choices
    /// stay. Nothing happens while a job runs.
    pub fn release(&mut self) {
        if self.busy() {
            return;
        }
        let n = self.clean_sel.len();
        self.found = vec![None; n];
        self.cleaned = vec![None; n];
        self.rule_found.clear();
        self.rule_cleaned.clear();
        self.toolchains.clear();
        self.rule_sel.remove(crate::rustup_clean::KEY);
        self.native_found.clear();
        self.native_cleaned.clear();
        self.clean_view = CleanView::Empty;
        self.clean_report = None;
        self.clean_saved = None;
        self.clean_chosen = Chosen::default();
        self.clean_end = None;
        self.confirm_clean = false;
        self.confirm_ack = false;
        self.confirm_remember = false;
        self.confirm_keys.clear();
        self.confirm_rows.clear();
        self.confirm_cautions.clear();
        self.confirm_drive_files.clear();
        self.confirm_review_page = 0;
        self.drive_found = global::Scan::default();
        self.drive_ran = false;
        self.drive_selected.clear();
        self.drive_cleaned = None;
    }

    /// Opens the cookie keep list in the editor (the real one starts it: call it off the UI thread).
    /// Refused when this list has no cookie item, as the page has no button for it then.
    pub fn open_keep_list(&self) -> Result<(), String> {
        if !self.natives.iter().any(|i| i.id == browserdb::COOKIES_ID) {
            return Err(NO_KEEP_LIST.into());
        }
        browserdb::open_keep_list().map_err(|e| format!("Could not open the cookie keep list: {e}"))
    }

    /// The text of «Save as text…»: the report, once the cleaning is over.
    pub fn report_text(&self) -> Option<String> {
        if self.busy() {
            return None;
        }
        self.clean_report.as_ref().map(|r| r.to_text())
    }

    /// The outcome of «Save as text…» (the dialog is Rust's): what the report shows.
    pub fn set_saved(&mut self, text: String, ok: bool) {
        self.clean_saved = Some((text, ok));
    }
}

/// The Winapp2 filter of the rules panel: the sections (with the indexes of their cleaners in
/// `rs.cleaners`) that match `needle` (trimmed, any case). A section whose name matches keeps all its
/// cleaners; otherwise a cleaner stays when its label or one of its options' labels matches. A
/// cleaner that stays shows all its options. Sections left empty are dropped.
pub fn winapp2_matches(rs: &rules::RuleSet, needle: &str) -> Vec<(String, Vec<usize>)> {
    let needle = needle.trim().to_lowercase();
    let hit = |text: &str| text.to_lowercase().contains(&needle);
    rs.sections
        .iter()
        .filter_map(|(section, idx)| {
            let whole = needle.is_empty() || hit(section);
            let kept: Vec<usize> = idx
                .iter()
                .copied()
                .filter(|&i| {
                    let c = &rs.cleaners[i];
                    whole || hit(&c.label) || c.options.iter().any(|o| hit(&o.label))
                })
                .collect();
            (!kept.is_empty()).then(|| (section.clone(), kept))
        })
        .collect()
}

/// Il thread di analisi e pulizia (il lavoro vero di [`CleanupWorkers::REAL`]): le categorie, poi le
/// voci native, le opzioni dinamiche e per ultime le voci che girano dopo tutto il resto. `outbox`
/// avvisa la UI a ogni messaggio e, se il thread muore, alla fine.
fn real_job(job: CleanJob, outbox: Outbox<CleanMsg>) {
    let CleanJob {
        projects,
        cats,
        natives,
        natives_last,
        dynamic,
        env,
        mut previews,
        mut categories,
        mut rule_previews,
        only_old,
        also_clean,
        drive_scan,
        files_cancel,
        cancel,
    } = job;
    let verb = if also_clean { "Cleaning" } else { "Analyzing" };
    let has_drive_analyze = matches!(drive_scan, Some(global::DriveJob::Analyze { .. }));
    let has_drive_clean = matches!(drive_scan, Some(global::DriveJob::Clean { .. }));
    let catalog_steps = cats.len() + natives.len() + dynamic.len() + natives_last.len();
    let total = (catalog_steps + usize::from(has_drive_clean)).max(1) as f32;
    let catalog_share = if has_drive_analyze { 0.7 } else { 1.0 };
    let scale = |fraction: f32| (fraction * catalog_share).clamp(0.0, 1.0);
    let env = env.unwrap_or_else(xiox_rules::Env::for_rules);
    let guard = xiox_rules::Guard::new(&env);
    let mut covered = global::CoveredPaths::default();
    if has_drive_analyze {
        cover_builtin_targets(&cats, &env, &mut covered);
    }
    let started = Instant::now();
    // The drives' file tables are read beside the catalog: by the time the walk starts it knows which folders to open.
    let drive_roots = match &drive_scan {
        Some(global::DriveJob::Analyze { roots, .. }) => {
            roots.clone().unwrap_or_else(global::scan::roots)
        }
        _ => Vec::new(),
    };
    let hints = match &drive_scan {
        Some(global::DriveJob::Analyze { prefs, .. }) => {
            let (roots, prefs, cancel) = (drive_roots.clone(), *prefs, cancel.clone());
            Some(std::thread::spawn(move || {
                global::Hints::read(&roots, prefs, &cancel)
            }))
        }
        _ => None,
    };
    if also_clean {
        for (k, &i) in cats.iter().enumerate() {
            let name = cleaner::CATEGORIES[i].name;
            let found = categories.get_mut(i).and_then(Option::take).unwrap_or_default();
            if files_cancel.is_cancelled() || cancel.load(Ordering::SeqCst) {
                // Annullata prima di iniziare: nel resoconto tra i saltati.
                let c = cleaner::Cleaned { cancelled: true, ..Default::default() };
                outbox.send(CleanMsg::Cleaned(i, cleaner::Found::default(), c));
                continue;
            }
            outbox.send(CleanMsg::Progress(format!("{verb} – {name}"), scale(k as f32 / total)));
            // L'avanzamento dentro la categoria affina la barra.
            let tick = |t: xiox_cleaner::Tick| {
                if t.total_items > 0 {
                    let part = t.done_items as f32 / t.total_items as f32;
                    outbox.send(CleanMsg::Progress(format!("{verb} – {name}"), scale((k as f32 + part) / total)));
                }
            };
            let c = cleaner::clean(i, &found, &guard, &tick, &files_cancel);
            outbox.send(CleanMsg::Cleaned(i, found, c));
        }
    } else {
        // Only reads: the categories are analyzed side by side, each sent as soon as it is ready.
        let done = std::sync::atomic::AtomicUsize::new(0);
        let analyze = |&i: &usize| {
            if files_cancel.is_cancelled() || cancel.load(Ordering::SeqCst) {
                return None;
            }
            let found = cleaner::analyze_cancellable(i, only_old, &cancel, &env, &guard);
            let k = done.fetch_add(1, Ordering::Relaxed) + 1;
            outbox.send(CleanMsg::Progress(format!("{verb} – {}", cleaner::CATEGORIES[i].name), scale(k as f32 / total)));
            Some(found)
        };
        crate::parallel::each_ready(&cats, analyze, |&i, found| {
            let Some(found) = found else { return };
            if has_drive_analyze {
                for (path, _) in &found.files {
                    if cancel.load(Ordering::Relaxed) { break; }
                    covered.insert_canonical(path);
                }
            }
            outbox.send(CleanMsg::Analyzed(i, found));
        });
    }
    // Voci native e opzioni dinamiche: in sequenza, un solo Guard per tutta
    // la pulizia; i processi si rileggono prima dell'analisi e della pulizia
    // di ognuna. Regole non ancora caricate: l'ambiente fidato di sempre.
    let processes = rules::processes;
    let nctx = native::NativeCtx {
        projects: Some(&projects),
        env: &env,
        cancel: &cancel,
        guard: &guard,
    };
    let nprogress = |k: usize, text: String| {
        outbox.send(CleanMsg::Progress(
            text,
            scale((cats.len() + k) as f32 / total),
        ));
    };
    let mut take_preview = |item: &native::NativeItem| previews.remove(&rules::native_key(item));
    native::run_natives(
        &natives,
        also_clean,
        &nctx,
        &mut take_preview,
        &processes,
        &nprogress,
        &mut |item, f, done| {
            if has_drive_analyze {
                for candidate in &f.candidates {
                    if cancel.load(Ordering::Relaxed) { break; }
                    covered.insert_canonical(&candidate.path);
                }
            }
            outbox.send(CleanMsg::Native(
                rules::native_key(item),
                item.label.to_string(),
                f,
                done,
            ));
        },
    );
    let run = rules::RunCtx {
        env: &env,
        guard: &guard,
        reg: &rules::RealRegistry,
        reg_exists: &rules::reg_exists,
        processes: &rules::Processes::current,
        cancel: &cancel,
    };
    let progress = |k: usize, text: String| {
        outbox.send(CleanMsg::Progress(
            text,
            scale((cats.len() + natives.len() + k) as f32 / total),
        ));
    };
    rules::run_options(
        &dynamic,
        also_clean.then_some(&mut rule_previews),
        &run,
        &progress,
        &mut |key, label, f, done| {
            if has_drive_analyze {
                for (path, _) in &f.files {
                    if cancel.load(Ordering::Relaxed) { break; }
                    covered.insert_canonical(path);
                }
            }
            outbox.send(CleanMsg::Rule(key, label, f, done));
        },
    );
    let drive_step_offset = usize::from(has_drive_clean);
    if let Some(global::DriveJob::Clean { groups }) = &drive_scan {
        let base = (cats.len() + natives.len() + dynamic.len()) as f32;
        if !files_cancel.is_cancelled() && !cancel.load(Ordering::SeqCst) {
            outbox.send(CleanMsg::Progress(
                "Cleaning – All drives".into(),
                base / total,
            ));
        }
        let cleaned = global::clean_selected(groups, &cancel, |part, folder| {
            outbox.send(CleanMsg::Progress(
                format!("Cleaning – {}", folder.display()),
                (base + part) / total,
            ));
        });
        outbox.send(CleanMsg::DriveCleaned(cleaned));
    }
    let lprogress = |k: usize, text: String| {
        outbox.send(CleanMsg::Progress(
            text,
            scale(
                (cats.len() + natives.len() + dynamic.len() + drive_step_offset + k) as f32 / total,
            ),
        ));
    };
    native::run_natives(
        &natives_last,
        also_clean,
        &nctx,
        &mut take_preview,
        &processes,
        &lprogress,
        &mut |item, f, done| {
            if has_drive_analyze {
                for candidate in &f.candidates {
                    if cancel.load(Ordering::Relaxed) { break; }
                    covered.insert_canonical(&candidate.path);
                }
            }
            outbox.send(CleanMsg::Native(
                rules::native_key(item),
                item.label.to_string(),
                f,
                done,
            ));
        },
    );
    let catalog = started.elapsed();
    let mut drives = None;
    if let Some(global::DriveJob::Analyze { prefs, limits, .. }) = drive_scan {
        // A table that could not be read (the thread died with it) leaves its drive to the plain walk.
        let hints = hints
            .and_then(|reading| reading.join().ok())
            .unwrap_or_default();
        if !files_cancel.is_cancelled() && !cancel.load(Ordering::SeqCst) {
            let drive_guard = global::guard();
            let search = global::Search {
                guard: &drive_guard,
                cancel: &cancel,
                limits,
                prefs,
                covered: &covered,
                hints: &hints,
            };
            let mut found = search.run(&drive_roots, |part, folder| {
                outbox.send(CleanMsg::Progress(
                    format!("Scanning {}", folder.display()),
                    0.7 + (if prefs.disk_sage { 0.2 } else { 0.3 }) * part,
                ));
            });
            if prefs.disk_sage && !cancel.load(Ordering::Relaxed) {
                found.review_with_disk_sage(&cancel, |done, total| {
                    outbox.send(CleanMsg::Progress(
                        format!("DiskSage · Reviewing group {} of {total}", done + 1),
                        0.9 + 0.1 * done as f32 / total as f32,
                    ));
                });
            }
            drives = Some(found.effort);
            outbox.send(CleanMsg::DriveScanned(found));
        }
    }
    if !also_clean {
        outbox.send(CleanMsg::Timed(Timing { elapsed: started.elapsed(), catalog, drives }));
    }
    outbox.send(CleanMsg::Done);
}

/// Titolo dell'analisi e, se non è arrivata in fondo, la nota che lo dice.
pub fn analysis_title(busy: bool, end: Option<CleanEnd>) -> (&'static str, Option<&'static str>) {
    match (busy, end) {
        (true, _) => ("Analysis in progress…", None),
        (false, Some(CleanEnd::Cancelled)) => (
            "Analysis cancelled",
            Some("Analysis cancelled: the missing items were not analyzed."),
        ),
        (false, Some(CleanEnd::Died)) => (
            "Analysis interrupted",
            Some("An internal error stopped the analysis: the missing items were not analyzed."),
        ),
        (false, _) => ("Analysis done", None),
    }
}

/// La nota di una voce nativa o dinamica che dice che non è stata pulita del tutto
/// (saltata, interrotta, non supportata), se c'è.
pub fn stop_note(notes: &[String]) -> Option<&String> {
    notes.iter().find(|n| {
        n.starts_with("Skipped")
            || n.contains("interrupted")
            || n.starts_with("Option not supported")
    })
}

/// Il resoconto di Pulizia file: categorie (nome di `CATEGORIES`), voci native e opzioni
/// dinamiche (la loro etichetta). Le categorie elencano i file rimasti uno per uno; le voci
/// native e dinamiche, che contano soltanto, compaiono con il numero e la prima nota; quelle
/// saltate o interrotte tra i saltati con il motivo. Le voci di `chosen` che non hanno mai
/// risposto (annullate prima di partire, o thread morto) sono anch'esse tra i saltate.
///
/// «File eliminati»: i file delle categorie (gli elementi del Cestino sono file nel Cestino,
/// quindi contano) e i soli file delle opzioni dinamiche (`RuleCleaned::files`, non le voci
/// di registro), e quelli contati esplicitamente dalle voci native che rimuovono file.
pub fn clean_report(
    cleaned: &[Option<cleaner::Cleaned>],
    natives: &[(String, String, native::NativeCleaned)],
    rules: &[(String, String, rules::RuleCleaned)],
    chosen: &Chosen,
    elapsed_ms: u64,
    end: CleanEnd,
) -> xiox_model::CleanReport {
    let mut r = xiox_model::CleanReport {
        elapsed_ms,
        cancelled: end != CleanEnd::Done,
        ..Default::default()
    };
    if end == CleanEnd::Died {
        r.failed
            .push((PathBuf::from("Cleanup"), CLEAN_DIED.to_string()));
    }
    let never = if end == CleanEnd::Died {
        "Not run: cleanup stopped by an internal error"
    } else {
        "Cancelled"
    };
    let counted = |n: u64, notes: &[String]| match notes {
        [_, ..] => format!("{} left: {}", sys::plural(n, "item", "items"), notes[..notes.len().min(3)].join(" · ")),
        [] => format!(
            "{} left (in use or refused)",
            sys::plural(n, "item", "items")
        ),
    };
    for (i, c) in cleaned.iter().enumerate() {
        let Some(c) = c else { continue };
        let name = cleaner::CATEGORIES[i].name;
        r.freed_bytes += c.freed;
        r.files += c.removed;
        r.dirs += c.dirs;
        if c.freed > 0 {
            r.by_category.push((name.to_string(), c.freed));
        }
        r.failed.extend(c.failures.iter().cloned());
        // Fallimenti contati ma senza percorso (non dovrebbe accadere): una riga per la categoria.
        let unnamed = c.failed.saturating_sub(c.failures.len() as u64);
        if unnamed > 0 {
            r.failed.push((PathBuf::from(name), counted(unnamed, &[])));
        }
        if c.cancelled {
            let why = if c.removed == 0 && c.failed == 0 {
                "Cancelled".to_string()
            } else {
                format!("Cancelled: {} freed", sys::fmt_size(c.freed))
            };
            r.skipped.push((PathBuf::from(name), why));
        }
    }
    for &i in &chosen.cats {
        if cleaned.get(i).is_none_or(|c| c.is_none()) {
            r.skipped.push((
                PathBuf::from(cleaner::CATEGORIES[i].name),
                never.to_string(),
            ));
        }
    }
    r.dirs += natives.iter().map(|(_, _, c)| c.dirs).sum::<u64>();
    let others = natives
        .iter()
        .map(|(_, label, c)| (label, c.freed, c.files, c.failed, &c.notes))
        .chain(
            rules
                .iter()
                .map(|(_, label, c)| (label, c.freed, c.files, c.failed, &c.notes)),
        );
    for (label, freed, files, failed, notes) in others {
        r.freed_bytes += freed;
        r.files += files;
        if freed > 0 {
            r.by_category.push((label.clone(), freed));
        }
        if failed > 0 {
            r.failed
                .push((PathBuf::from(label), counted(failed, notes)));
        }
        if let Some(why) = stop_note(notes) {
            let why = if freed > 0 {
                format!("{why}: {} freed", sys::fmt_size(freed))
            } else {
                why.clone()
            };
            r.skipped.push((PathBuf::from(label), why));
        }
    }
    for (key, label) in &chosen.others {
        let reported =
            natives.iter().any(|(k, _, _)| k == key) || rules.iter().any(|(k, _, _)| k == key);
        if !reported {
            r.skipped.push((PathBuf::from(label), never.to_string()));
        }
    }
    r.by_category.sort_by_key(|a| std::cmp::Reverse(a.1));
    r
}

/// Covers recursive wildcard-all folders owned by built-in Cleanup categories (such as `%TEMP%`,
/// Windows Temp, WER, and Delivery Optimization) so full-disk discovery never bypasses `only_old`
/// or duplicates 8.3-short target paths.
pub(crate) fn cover_builtin_targets(cats: &[usize], env: &xiox_rules::Env, covered: &mut global::CoveredPaths) {
    for &i in cats {
        for target in cleaner::targets_for(i, env) {
            if target.recursive && target.patterns.contains(&"*") {
                covered.insert_dir(&target.dir);
            }
        }
    }
}

fn apply_drive_cleaned(r: &mut xiox_model::CleanReport, dc: &DriveCleaned) {
    r.freed_bytes = r.freed_bytes.saturating_add(dc.freed);
    r.files += dc.removed;
    r.by_category.extend(dc.by_kind.iter().cloned());
    r.by_category.sort_by_key(|a| std::cmp::Reverse(a.1));
    r.failed.extend(dc.failed.iter().cloned());
    let total_failed: u64 = dc.items.iter().map(|i| i.failed).sum();
    let unnamed = total_failed.saturating_sub(dc.failed.len() as u64);
    if unnamed > 0 {
        r.failed.push((
            PathBuf::from("All drives"),
            format!(
                "{} not listed above (could not be removed)",
                sys::plural(unnamed, "file", "files")
            ),
        ));
    }
    if dc.unreached > 0 {
        r.skipped.push((
            PathBuf::from("All drives"),
            format!(
                "{} not reached before cancellation",
                sys::plural(dc.unreached, "file", "files")
            ),
        ));
    }
}

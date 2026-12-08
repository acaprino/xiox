//! An explicit, independent Cleanup search. The normal rule scan and remembered selections
//! never admit results from name-based discovery.

mod scan;
#[cfg(test)]
mod tests;
mod view;

use super::{BUSY, DIALOG_OPEN, NOTHING, NOTHING_TO_CANCEL, NOT_READY, NO_DIALOG};
use crate::notify::{Outbox, SectionId, SharedNotifier};
use crate::view::{DriveSearchIntent, JobView, NoticeView, ReportLine, ReportView, Tone};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Instant;
use xiox_rules::safedelete::delete_idle_previewed_file;
use xiox_rules::{Env, Guard};

use scan::{Group, Limits, Scan};

const PAGE_SIZE: usize = 100;
const REVIEW_PAGE_SIZE: usize = 50;
static NEXT_SCAN: AtomicU64 = AtomicU64::new(1);

enum Message {
    Progress(f32, Option<String>),
    Scanned(Scan),
    Cleaned(ReportView),
}

struct Job {
    receiver: Receiver<Message>,
    cancel: Arc<AtomicBool>,
    cleaning: bool,
    progress: f32,
    detail: Option<String>,
}

#[derive(Default)]
pub(super) struct Global {
    scan_id: u64,
    scan: Arc<Scan>,
    selected: BTreeSet<usize>,
    search: String,
    visible: usize,
    ack: Option<bool>,
    review_page: usize,
    report: Option<ReportView>,
    error: Option<String>,
    job: Option<Job>,
}

fn guard() -> Guard {
    let mut env = Env::for_rules();
    let mut protected = crate::rules::own_folders(&env);
    if let Some(install) = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(PathBuf::from))
    {
        protected.push(install);
    }
    crate::rules::protect_own_folders(&mut env, &protected);
    Guard::new(&env)
}

impl Global {
    pub(super) fn start(notifier: SharedNotifier) -> Result<Self, String> {
        let mut state = Self::default();
        state.analyze(notifier)?;
        Ok(state)
    }

    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn cleaning(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.cleaning)
    }

    fn start_job(
        &mut self,
        notifier: SharedNotifier,
        cleaning: bool,
        work: impl FnOnce(&AtomicBool, Outbox<Message>) + Send + 'static,
    ) -> Result<(), String> {
        let (sender, receiver) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&cancel);
        std::thread::Builder::new()
            .name("xiox-global-cleanup".into())
            .spawn(move || {
                work(&signal, Outbox::new(sender, notifier, SectionId::Cleanup));
            })
            .map_err(|error| error.to_string())?;
        self.job = Some(Job {
            receiver,
            cancel,
            cleaning,
            progress: 0.0,
            detail: None,
        });
        self.error = None;
        Ok(())
    }

    fn analyze(&mut self, notifier: SharedNotifier) -> Result<(), String> {
        self.start_job(notifier, false, |cancel, out| {
            let roots = scan::roots();
            let found = scan::scan(&roots, &guard(), cancel, Limits::DEFAULT, |index, root| {
                out.send(Message::Progress(
                    index as f32 / roots.len() as f32,
                    Some(root.display().to_string()),
                ));
            });
            out.send(Message::Scanned(found));
        })?;
        self.scan_id = NEXT_SCAN.fetch_add(1, Ordering::Relaxed);
        self.scan = Arc::default();
        self.selected.clear();
        self.report = None;
        self.visible = PAGE_SIZE;
        Ok(())
    }

    pub(super) fn poll(&mut self) {
        while let Some(job) = &mut self.job {
            match job.receiver.try_recv() {
                Ok(Message::Progress(progress, detail)) => {
                    job.progress = progress;
                    job.detail = detail;
                }
                Ok(Message::Scanned(scan)) => {
                    self.scan = Arc::new(scan);
                    self.job = None;
                }
                Ok(Message::Cleaned(report)) => {
                    self.report = Some(report);
                    self.job = None;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.job = None;
                    self.error = Some(
                        "The job stopped unexpectedly. Search again to check what remains.".into(),
                    );
                }
            }
        }
    }

    pub(super) fn check_can_leave(&self) -> Result<(), String> {
        if self.busy() {
            return Err(BUSY.into());
        }
        if self.ack.is_some() {
            return Err(DIALOG_OPEN.into());
        }
        Ok(())
    }

    pub(super) fn handle(
        &mut self,
        intent: DriveSearchIntent,
        notifier: SharedNotifier,
    ) -> Result<(), String> {
        if matches!(intent, DriveSearchIntent::Cancel) {
            let job = self.job.as_ref().ok_or(NOTHING_TO_CANCEL)?;
            job.cancel.store(true, Ordering::Relaxed);
            return Ok(());
        }
        if self.busy() {
            return Err(BUSY.into());
        }
        if self.ack.is_some() {
            match intent {
                DriveSearchIntent::Dismiss => self.ack = None,
                DriveSearchIntent::SetAck { on } => self.ack = Some(on),
                DriveSearchIntent::ReviewPage { next } => {
                    if next
                        && (self.review_page + 1) * REVIEW_PAGE_SIZE < self.review_files().count()
                    {
                        self.review_page += 1;
                    } else if !next {
                        self.review_page = self.review_page.saturating_sub(1);
                    }
                }
                DriveSearchIntent::Confirm if self.ack == Some(true) => self.clean(notifier)?,
                DriveSearchIntent::Confirm => return Err(NOT_READY.into()),
                _ => return Err(DIALOG_OPEN.into()),
            }
            return Ok(());
        }
        match intent {
            DriveSearchIntent::Analyze => self.analyze(notifier),
            DriveSearchIntent::Search { text } if self.report.is_none() => {
                self.search = text;
                self.visible = PAGE_SIZE;
                Ok(())
            }
            DriveSearchIntent::More if self.report.is_none() => {
                self.visible = self.visible.saturating_add(PAGE_SIZE);
                Ok(())
            }
            DriveSearchIntent::Toggle { row } if self.report.is_none() => self.toggle(&row),
            DriveSearchIntent::Review if self.report.is_none() => {
                if self.selected.is_empty() {
                    return Err(NOTHING.into());
                }
                self.ack = Some(false);
                self.review_page = 0;
                Ok(())
            }
            DriveSearchIntent::Dismiss if self.report.take().is_some() => Ok(()),
            DriveSearchIntent::Confirm | DriveSearchIntent::Dismiss => Err(NO_DIALOG.into()),
            _ => Err("That action is unavailable in the drive search.".into()),
        }
    }

    fn review_files(&self) -> impl Iterator<Item = &scan::File> {
        self.selected
            .iter()
            .flat_map(|&i| &self.scan.groups[i].files)
    }

    fn row_prefix(&self) -> String {
        format!("global:{}:", self.scan_id)
    }

    fn toggle(&mut self, row: &str) -> Result<(), String> {
        let index = row
            .strip_prefix(&self.row_prefix())
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&i| self.scan.groups.get(i).is_some_and(|g| !g.files.is_empty()))
            .ok_or("That result is unavailable. Use the rows from the current search.")?;
        if !self.selected.remove(&index) {
            self.selected.insert(index);
        }
        Ok(())
    }

    fn clean(&mut self, notifier: SharedNotifier) -> Result<(), String> {
        let selected = self.selected.clone();
        let scan = Arc::clone(&self.scan);
        self.start_job(notifier, true, move |cancel, out| {
            clean_groups(selected.iter().map(|&i| &scan.groups[i]), cancel, out);
        })?;
        self.ack = None;
        self.selected.clear();
        self.scan = Arc::default();
        self.search.clear();
        Ok(())
    }

    fn job_view(&self) -> Option<JobView> {
        let job = self.job.as_ref()?;
        Some(JobView {
            label: if job.cancel.load(Ordering::Relaxed) {
                "Cancelling…"
            } else if job.cleaning {
                "Cleaning…"
            } else {
                "Searching local drives…"
            }
            .into(),
            fraction: job.progress,
            detail: job.detail.clone(),
        })
    }
}

fn clean_groups<'a>(
    groups: impl Iterator<Item = &'a Group> + Clone,
    cancel: &AtomicBool,
    out: Outbox<Message>,
) {
    let guard = guard();
    let start = Instant::now();
    let total: usize = groups.clone().map(|g| g.files.len()).sum();
    let mut removed = 0;
    let mut bytes = 0u64;
    let mut failed = Vec::new();
    let mut attempted = 0usize;
    for group in groups {
        for file in &group.files {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            match delete_idle_previewed_file(&file.path, &guard, &file.identity) {
                Ok(size) => {
                    removed += 1;
                    bytes = bytes.saturating_add(size);
                }
                Err(why) if failed.len() < 50 => failed.push(ReportLine {
                    item: group.kind.label().into(),
                    why,
                    path: file.path.display().to_string(),
                }),
                Err(_) => {}
            }
            attempted += 1;
            if attempted.is_multiple_of(128) {
                out.send(Message::Progress(
                    attempted as f32 / total as f32,
                    Some(group.folder.display().to_string()),
                ));
            }
        }
    }
    let failures = attempted - removed;
    let cancelled = cancel.load(Ordering::Relaxed);
    let notes = (failures != 0 || cancelled)
        .then(|| NoticeView {
            tone: Tone::Warn,
            text: format!(
                "{failures} files could not be removed. {} selected files were not reached.",
                total - attempted
            ),
            more: Vec::new(),
        })
        .into_iter()
        .collect();
    out.send(Message::Cleaned(ReportView {
        title: if cancelled {
            "Drive cleanup cancelled"
        } else {
            "Drive cleanup complete"
        }
        .into(),
        freed_bytes: bytes,
        recycled_bytes: 0,
        files: removed as u64,
        dirs: 0,
        elapsed_ms: start.elapsed().as_millis() as u64,
        cancelled,
        notes,
        by_category: Vec::new(),
        skipped: Vec::new(),
        failed,
        items: Vec::new(),
        can_save: false,
        saved: None,
    }));
}

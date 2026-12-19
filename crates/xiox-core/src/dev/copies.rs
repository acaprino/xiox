//! Copies in Developers: which can be ticked, their confirmation and their removal. The engine chooses them
//! (`xiox_project::select`, the rule of `xiox clean --include`) and removes them (`xiox_project::clean`): right before,
//! it analyses the project again and removes a copy only if it is still the same folder, still a copy of the
//! repository, still without work of its own and unblocked. Only clones are ticked here: a folder without git is
//! told by its content, which that second analysis does not read again, and a `danger` one needs a confirmation of
//! its own that the window does not ask for.

use super::*;
use std::collections::BTreeMap;
use xiox_project::{Category, Chosen, CleanOutcome, CleanRequest, Item, Outcome, ProjectScan};

/// Category of the removed copies in the report.
pub const COPIES_CATEGORY: &str = "Copies";
/// Why a folder without git has no box.
pub const COPY_WITHOUT_GIT: &str =
    "no git: it cannot be checked again right before deleting it, so it is only listed here";
/// Why a copy at the Danger level has no box (after its risk, when the engine names one).
pub const COPY_DANGER: &str = "at the Danger level: not deleted from this window";
/// Why «All» and «None» do nothing in Copies.
pub const COPIES_ONE_BY_ONE: &str = "Copies are chosen one by one: each is a whole folder.";
/// What the confirmation says of every copy.
pub const COPY_CAUTION: &str =
    "The whole folder goes, with the files git ignores (such as .env or local settings).";
/// Why a confirmation of copies does not run: one of them holds a folder at the Danger level.
pub const COPY_HOLDS_DANGER: &str =
    "A chosen copy holds a folder at the Danger level: it is not deleted from this window.";

/// Why `item` has no box in Copies; `None` when it can be ticked.
pub(super) fn copy_refusal(item: &Item) -> Option<String> {
    if let Some(block) = item.blocked.first() {
        return Some(block.reason().to_string());
    }
    if item.category != Category::Copies {
        return Some(COPY_WITHOUT_GIT.into());
    }
    if item.level != xiox_project::Level::Danger {
        return None;
    }
    Some(match item.risks.first() {
        Some(risk) => format!("{}: {COPY_DANGER}", risk.reason()),
        None => COPY_DANGER.into(),
    })
}

/// How a copy is named in the confirmation's warnings and in the report: «project · copy folder».
fn copy_label(scan: &ProjectScan, path: &Path) -> String {
    format!("{} · copy {}", scan.project.name, folder_name(path))
}

/// The engine's choice of the copies `keys` of `scan`, as `xiox clean --include` makes it. A copy whose removal takes
/// a folder at the Danger level is refused: the window never confirms one.
fn choose_copies(scan: &ProjectScan, keys: &[String], mode: RemoveMode) -> Result<Chosen, String> {
    let include = scan
        .items
        .iter()
        .filter(|i| keys.contains(&i.key))
        .filter_map(|i| i.path.clone())
        .collect();
    let request = CleanRequest {
        categories: Vec::new(),
        include,
        confirm_danger: Vec::new(),
        mode,
    };
    let chosen = xiox_project::select(scan, &request).map_err(|e| e.to_string())?;
    if !chosen.pending.is_empty() {
        return Err(COPY_HOLDS_DANGER.into());
    }
    Ok(chosen)
}

/// [`choose_copies`] again in permanent mode: «Permanently» after a Recycle Bin too small.
pub(super) fn copies_permanent(copies: &mut [(ProjectScan, Chosen)]) -> Result<(), String> {
    for (scan, chosen) in copies.iter_mut() {
        *chosen = choose_copies(scan, &chosen.keys, RemoveMode::Permanent)?;
    }
    Ok(())
}

/// The copies `chosen` takes from `scan`, with their paths.
fn chosen_paths<'a>(
    scan: &'a ProjectScan,
    chosen: &'a Chosen,
) -> impl Iterator<Item = (&'a Item, &'a Path)> + 'a {
    scan.items
        .iter()
        .filter(move |i| chosen.keys.contains(&i.key))
        .filter_map(|i| i.path.as_deref().map(|p| (i, p)))
}

/// `path_key` → «project · copy folder», for the lines of the report.
pub(super) fn copy_labels(copies: &[(ProjectScan, Chosen)]) -> HashMap<String, String> {
    copies
        .iter()
        .flat_map(|(scan, chosen)| {
            chosen_paths(scan, chosen).map(move |(_, p)| (path_key(p), copy_label(scan, p)))
        })
        .collect()
}

impl DevState {
    /// The copies listed now (the share asked for, the drive shown) that can be ticked, with their scan.
    fn tickable_copies(&self) -> impl Iterator<Item = (&ProjectScan, &Item)> + '_ {
        self.copies()
            .flat_map(|s| s.items.iter().map(move |i| (s, i)))
            .filter(move |(_, i)| self.copy_on_drive(i) && copy_refusal(i).is_none())
    }

    /// (ticked, can be ticked, bytes ticked) of Copies: what is ticked and no longer listed does not count.
    pub(super) fn copy_stats(&self) -> (usize, usize, u64) {
        let (mut on, mut all, mut bytes) = (0, 0, 0u64);
        for (_, i) in self.tickable_copies() {
            all += 1;
            if self.sel_copies.contains(&i.key) {
                on += 1;
                bytes = bytes.saturating_add(i.bytes.unwrap_or(0));
            }
        }
        (on, all, bytes)
    }

    /// The box of the copy `key` (the row `row`): refused, with its reason, when the copy has no box.
    pub(super) fn toggle_copy(&mut self, row: &str, key: &str) -> Result<(), String> {
        let item = self
            .copies()
            .flat_map(|s| &s.items)
            .find(|i| i.key == key && self.copy_on_drive(i))
            .ok_or_else(|| unknown_row(row))?;
        if let Some(why) = copy_refusal(item) {
            return Err(why);
        }
        if !self.sel_copies.remove(key) {
            self.sel_copies.insert(key.to_string());
        }
        Ok(())
    }

    /// «Remove N copies»: the engine chooses the ticked copies of each project; a copy it refuses (blocked, or
    /// holding a folder at the Danger level) puts its reason in the dialog and nothing can run. Every copy is a
    /// warning to read. An analysis too old opens nothing and says so. `room`: the free room of each Recycle Bin
    /// (`xiox_cleaner::recycle_room`).
    pub fn open_copies_confirm(&mut self, now_ms: i64, room: impl Fn(char) -> Option<u64>) {
        let Some(scan) = self.scan.clone() else {
            return;
        };
        self.notice = None;
        if scan.is_stale(now_ms) {
            self.notice = Some(STALE_SCAN.into());
            return;
        }
        let mode = self.settings.remove_mode;
        let mut copies = Vec::new();
        let mut error = None;
        for s in self.copies() {
            let keys: Vec<String> = s
                .items
                .iter()
                .filter(|i| {
                    self.sel_copies.contains(&i.key)
                        && self.copy_on_drive(i)
                        && copy_refusal(i).is_none()
                })
                .map(|i| i.key.clone())
                .collect();
            if keys.is_empty() {
                continue;
            }
            match choose_copies(s, &keys, mode) {
                Ok(chosen) => copies.push((s.clone(), chosen)),
                Err(e) => error = Some(e),
            }
        }
        if error.is_some() {
            copies.clear();
        }
        let mut rows = Vec::new();
        let mut cautions = Vec::new();
        let mut needed: BTreeMap<char, u64> = BTreeMap::new();
        let mut bytes = 0u64;
        for (s, chosen) in &copies {
            for (item, path) in chosen_paths(s, chosen) {
                let size = item.bytes.unwrap_or(0);
                let label = copy_label(s, path);
                rows.push((format!("{label}\n{}", path.display()), sys::fmt_size(size)));
                cautions.push((label, COPY_CAUTION.to_string()));
                bytes = bytes.saturating_add(size);
                if let Some(letter) = drive_letter(path) {
                    let sum = needed.entry(letter).or_default();
                    *sum = sum.saturating_add(size);
                }
            }
        }
        let summary = if rows.is_empty() {
            Vec::new()
        } else {
            vec![format!(
                "{} on disk: {}",
                plural(rows.len(), "copy", "copies"),
                sys::fmt_size(bytes)
            )]
        };
        let shortfall = match mode {
            RemoveMode::Recycle => {
                xiox_cleaner::shortfall(&needed.into_iter().collect::<Vec<_>>(), room)
            }
            RemoveMode::Permanent => Vec::new(),
        };
        let selected = self.copy_stats().0;
        let others = others_note(
            &scan,
            Section::Copies,
            &self.sel_artifacts,
            &self.sel_worktrees,
            &self.sel_sessions,
            selected,
        );
        self.confirm = Some(Confirm {
            scan,
            section: Section::Copies,
            sel: Selection::default(),
            plan: None,
            cautions,
            ack: false,
            remember: false,
            shortfall,
            sessions: Vec::new(),
            rows,
            summary,
            error,
            mode,
            selected,
            others,
            copies,
        });
    }
}

/// The cleanup of the copies, project by project: each through the engine, which checks them again first.
/// «Cancel» stops before the next project.
pub(super) fn remove_copies(
    copies: &[(ProjectScan, Chosen)],
    mode: RemoveMode,
    cancel: &Cancel,
    step: &dyn Fn(&str, f32),
    into: &mut CleanReport,
) {
    for (at, (scan, chosen)) in copies.iter().enumerate() {
        if cancel.is_cancelled() {
            into.cancelled = true;
            return;
        }
        step(
            &format!("Checking and removing the copies of {}…", scan.project.name),
            at as f32 / copies.len() as f32,
        );
        add_copies_outcome(into, &xiox_project::clean(scan, chosen, mode, false));
    }
}

/// The engine's outcome for the copies of one project, added to the report: a copy removed counts as a folder
/// deleted, one the engine left alone is skipped with its reason.
pub(super) fn add_copies_outcome(into: &mut CleanReport, done: &CleanOutcome) {
    for item in &done.items {
        let path = item.path.clone().unwrap_or_default();
        match &item.outcome {
            Outcome::Removed { bytes_freed } => {
                into.dirs = into.dirs.saturating_add(1);
                add_category(into, COPIES_CATEGORY, *bytes_freed);
            }
            Outcome::Skipped { reason } => into.skipped.push((path, reason.clone())),
            Outcome::Failed { error } => into.failed.push((path, error.clone())),
        }
    }
    into.recycled_bytes = into.recycled_bytes.saturating_add(done.recycled_bytes);
    into.freed_bytes = into
        .freed_bytes
        .saturating_add(done.bytes_freed.saturating_sub(done.recycled_bytes));
    into.elapsed_ms = into.elapsed_ms.saturating_add(done.elapsed_ms);
}

//! The Cleanup section as a `SectionView`: what the page draws, built from the state.
//!
//! The strings that come from the moved helpers (`analysis_title`, the engine's reasons, the warnings
//! of the options, the native items' labels and the group names of `cleaner::CATEGORIES`) are English
//! at the source, like the sentences written here.

use super::*;
use crate::view::*;
use std::collections::BTreeMap;
use std::path::Path;

const MODE: &str = "permanently";
const MODE_BIN: &str = "empties the Recycle Bin";
const AUTO: &str = "automatic cleaning";
const AUTO_ELIGIBLE: &str = "Eligible when selected";
const AUTO_MANUAL: &str = "Manual only";
const NEEDS_ADMIN: &str = "Needs administrator: some folders are skipped";
/// What a category's box says when the category holds Caution rows: those are not ticked by it.
const CAUTION_BOX: &str = "Caution items are not ticked by this box: tick them one by one.";
/// The hover text of the «keep list» button.
const KEEP_LIST_HINT: &str =
    "Opens Documents\\Xiox\\cookie-keep-list.txt in Notepad (creates it if missing). \
                              One domain per line: their cookies stay.";

/// What a nav group holds: its rows, how many of them will run, and what the analysis found there.
#[derive(Default)]
struct Tally {
    items: usize,
    selected: usize,
    bytes: u64,
    answered: bool,
}

impl Tally {
    fn add(&mut self, selected: bool, found: Option<u64>) {
        self.items += 1;
        self.selected += usize::from(selected);
        self.answered |= found.is_some();
        self.bytes += found.unwrap_or(0);
    }
}

/// A row of a category and the number of files it stands for (what the category's line adds up).
pub(super) struct Entry {
    pub row: RowView,
    pub files: u64,
}

/// A category as the list shows it: the rows left by the search.
pub(super) struct Shown {
    pub id: String,
    pub name: String,
    pub entries: Vec<Entry>,
}

/// A row that a category's box, a sub-heading's box and «select all» may tick (the rule all the lists share).
pub(super) use crate::view::eligible;

/// The id of a sub-heading of Winapp2 (a section of its rules): `section:<name>`. Its box ticks the section's rows.
pub(super) const SECTION_ROW: &str = "section:";
const DRIVE_STATUS_ROW: &str = "drive-scan:status";

/// Logical sizes across all categories, independent of search and the displayed folder limit.
#[derive(Default)]
struct Space {
    found: u64,
    blocked: u64,
    selected: u64,
    files: u64,
    reasons: BTreeMap<String, u64>,
}

impl Space {
    fn add(&mut self, bytes: u64, files: u64, selected: bool, reason: Option<String>) {
        self.found = self.found.saturating_add(bytes);
        if let Some(reason) = reason {
            if bytes > 0 {
                self.blocked = self.blocked.saturating_add(bytes);
                let total = self.reasons.entry(reason).or_default();
                *total = total.saturating_add(bytes);
            }
        } else if selected {
            self.selected = self.selected.saturating_add(bytes);
            self.files = self.files.saturating_add(files);
        }
    }

    fn notice(&self, review_off: bool, selection: String) -> NoticeView {
        let mut more: Vec<_> = self
            .reasons
            .iter()
            .map(|(reason, bytes)| format!("{} · {reason}", sys::fmt_size(*bytes)))
            .collect();
        if review_off {
            more.push("To see Antigravity conversations and backups, turn on Review-only folders in Options and analyze again.".into());
        }
        more.push("Available includes unchecked items. Select Caution items individually.".into());
        more.push("Sizes are estimates. Shared files and overlapping rules may count the same space twice.".into());
        NoticeView {
            tone: Tone::Info,
            text: format!(
                "{} found · {} available · {} blocked · {} selected",
                sys::fmt_size(self.found),
                sys::fmt_size(self.found.saturating_sub(self.blocked)),
                sys::fmt_size(self.blocked),
                selection,
            ),
            more,
        }
    }
}

/// The letter of the drive a folder is on, read from its text so that it holds for any path (a test's too).
fn folder_drive(folder: &Path) -> Option<char> {
    let text = folder.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => Some(letter.to_ascii_uppercase()),
        _ => None,
    }
}

/// The label of the clean action and the first line of its confirmation: «Clean 8 items».
fn clean_label(items: usize) -> String {
    format!("Clean {}", sys::plural(items, "item", "items"))
}

/// What the analysis found, as the status line and the confirmation say it: «13.48 GB to delete (46,999 files)».
fn to_delete_text(bytes: u64, files: u64) -> String {
    format!(
        "{} to delete ({})",
        sys::fmt_size(bytes),
        sys::plural(files, "file", "files")
    )
}

fn level_text(l: LevelView) -> &'static str {
    match l {
        LevelView::Recommended => "Recommended",
        LevelView::Optional => "Optional",
        LevelView::Caution => "Caution",
        // Cleanup has no danger level; the word is here for the match to be whole.
        LevelView::Danger => "Danger",
    }
}

/// Whether an analyzed row has nothing to show (0 bytes, 0 files, unticked, no size label, no
/// detail lines) and should be hidden when `hide_empty` is enabled.
fn keep_when_hiding_empty(e: &Entry) -> bool {
    e.row.kind != RowKind::Item
        || e.row.check == Check::On
        || (e.row.bytes.is_none() && e.row.size_text.is_none())
        || e.row.bytes.unwrap_or(0) > 0
        || e.files > 0
        || e.row.size_text.is_some()
        || !e.row.lines.is_empty()
}

impl CleanupState {
    /// The whole section for the page. `rev` is 0: `Core` numbers the views it publishes. `admin`
    /// is whether the program runs as administrator (what the built-in categories say of it). Every
    /// category is in the list, one after another, each led by a `Group` row; the page scrolls to the
    /// category a `NavItem` names, so no category is "open" and `active` is never set.
    pub fn view(&self, admin: bool) -> SectionView {
        let busy = self.busy();
        let space = self.analysis_space();
        let report = self.report_view();
        let rows = self.list_rows(self.shown_groups(admin), busy);
        let items = rows
            .iter()
            .filter(|r| {
                matches!(r.kind, RowKind::Item | RowKind::Child) && r.id != DRIVE_STATUS_ROW
            })
            .count();
        let selected = rows
            .iter()
            .filter(|r| matches!(r.kind, RowKind::Item | RowKind::Child) && r.check == Check::On)
            .count();
        SectionView {
            section: SectionId::Cleanup,
            rev: 0,
            job: self.job_view(),
            status: self.status_view(&space),
            nav: self.nav_view(),
            options: self.options_view(),
            title: "Cleanup".into(),
            subtitle: if items == 0 {
                String::new()
            } else {
                format!(
                    "{} · {} selected",
                    sys::plural(items, "item", "items"),
                    sys::fmt_count(selected as u64)
                )
            },
            columns: [
                ("Item", ColumnKind::Name),
                ("Level", ColumnKind::Level),
                ("Files", ColumnKind::Count),
                ("Size", ColumnKind::Size),
            ]
            .map(|(title, kind)| ColumnView {
                title: title.into(),
                kind,
            })
            .into(),
            bulk: !busy
                && !self.confirm_clean
                && report.is_none()
                && rows.iter().any(|r| {
                    eligible(r) || (r.kind == RowKind::Item && r.enabled && r.check == Check::On)
                }),
            empty: self.empty_view(rows.is_empty() && report.is_none()),
            rows,
            notices: self.notices_view(&space),
            warnings: Vec::new(),
            actions: self.actions_view(),
            drive: self.drive_filter,
            drives: self.drive_choices(),
            share_of: None,
            search: (!busy && report.is_none()).then(|| SearchView {
                placeholder: "Search all categories".into(),
                value: self.rule_search.clone(),
            }),
            dialog: self.dialog_view(&space),
            report,
            footer: self.footer_view(&space),
        }
    }

    /// An analysis on screen: the figures of its rows. After a cleaning they would describe what
    /// was there before, so they go.
    fn found_of(&self, i: usize) -> Option<&cleaner::Found> {
        self.found[i]
            .as_ref()
            .filter(|_| self.clean_view == CleanView::Analyzed)
    }

    pub(super) fn native_found_of(&self, key: &str) -> Option<&native::NativeFound> {
        self.native_found
            .iter()
            .find(|(k, _, _)| k == key)
            .map(|(_, _, f)| f)
            .filter(|_| self.clean_view == CleanView::Analyzed)
    }

    fn rule_found_of(&self, key: &str) -> Option<&rules::RuleFound> {
        self.rule_found
            .get(key)
            .map(|(_, f)| f)
            .filter(|_| self.clean_view == CleanView::Analyzed)
    }

    /// A native item that will run: chosen and not blocked.
    fn native_on(&self, item: &native::NativeItem) -> bool {
        self.rule_sel.contains(&rules::native_key(item))
            && self.processes.native_blocked(item).is_none()
    }

    fn option_on(&self, c: &xiox_rules::Cleaner, o: &xiox_rules::Opt) -> bool {
        self.rule_sel.contains(&rules::key(c, o)) && self.processes.blocked(c, o).is_none()
    }

    // ---------- nav ----------

    /// The menu of the page: one item per category, in the order of the list, with what it holds and
    /// what the analysis found there. The search does not touch it, and none is `active` (the page
    /// follows the scroll).
    fn nav_view(&self) -> Vec<NavItem> {
        self.groups()
            .into_iter()
            .map(|g| {
                if matches!(g.members, Members::DriveScan) {
                    let answered = self.clean_view == CleanView::Analyzed
                        && self.drive_ran
                        && self.drive_prefs.enabled;
                    let active_groups: Vec<&global::Group> = if answered {
                        self.drive_found
                            .groups
                            .iter()
                            .filter(|group| {
                                self.drive_prefs.includes(group.kind)
                                    && group.visible(self.drive_prefs.review_only)
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let note = if answered {
                        format!(
                            "{} · {} selected",
                            sys::plural(active_groups.len(), "folder", "folders"),
                            sys::fmt_count(self.drive_selected.len() as u64)
                        )
                    } else {
                        self.drive_prefs.short_note()
                    };
                    let bytes = answered.then(|| {
                        active_groups
                            .iter()
                            .map(|group| group.bytes)
                            .fold(0u64, u64::saturating_add)
                    });
                    return NavItem {
                        note: Some(note),
                        bytes,
                        active: false,
                        id: g.id,
                        name: g.name,
                    };
                }
                let mut t = Tally::default();
                match &g.members {
                    Members::Unified {
                        builtin,
                        natives,
                        cleaners,
                    } => {
                        for &i in builtin {
                            t.add(self.clean_sel[i], self.found_of(i).map(|f| f.bytes));
                        }
                        for &n in natives {
                            let it = &self.natives[n];
                            t.add(
                                self.native_on(it),
                                self.native_found_of(&rules::native_key(it))
                                    .map(|f| f.bytes),
                            );
                        }
                        for &i in cleaners {
                            self.tally_cleaner(&mut t, i);
                        }
                    }
                    Members::Winapp2 => {
                        if let Some(rs) = &self.rules {
                            for &i in rs.sections.iter().flat_map(|(_, idx)| idx) {
                                self.tally_cleaner(&mut t, i);
                            }
                        }
                    }
                    Members::DriveScan => unreachable!(),
                }
                let shown = self.clean_view == CleanView::Analyzed && (!self.busy() || t.answered);
                NavItem {
                    note: Some(format!(
                        "{} · {} selected",
                        sys::plural(t.items, "item", "items"),
                        sys::fmt_count(t.selected as u64)
                    )),
                    bytes: shown.then_some(t.bytes),
                    active: false,
                    id: g.id,
                    name: g.name,
                }
            })
            .collect()
    }

    /// The «All drives» folders the options keep, whatever the search and the drive filter say.
    fn drive_groups(&self) -> impl Iterator<Item = (usize, &global::Group)> + '_ {
        self.drive_found
            .groups
            .iter()
            .enumerate()
            .filter(move |(_, group)| {
                self.drive_prefs.enabled
                    && self.drive_prefs.includes(group.kind)
                    && group.visible(self.drive_prefs.review_only)
            })
    }

    /// The drives the «All drives» folders are on, for the filter beside the search; the chosen one stays
    /// among them when a new analysis finds nothing on it. One drive is no choice.
    fn drive_choices(&self) -> Vec<ChoiceItem> {
        let letters: std::collections::BTreeSet<char> = self
            .drive_groups()
            .filter_map(|(_, group)| folder_drive(&group.folder))
            .chain(self.drive_filter)
            .collect();
        if letters.len() < 2 && self.drive_filter.is_none() {
            return Vec::new();
        }
        letters
            .into_iter()
            .map(|letter| ChoiceItem {
                id: letter.to_string(),
                label: format!("{letter}:"),
            })
            .collect()
    }

    fn drive_matches(&self) -> Vec<(usize, &global::Group)> {
        let query = self.rule_search.trim().to_lowercase();
        self.drive_groups()
            .filter(|(_, group)| {
                self.drive_filter
                    .is_none_or(|letter| folder_drive(&group.folder) == Some(letter))
                    && (query.is_empty()
                        || group
                            .folder
                            .to_string_lossy()
                            .to_lowercase()
                            .contains(&query)
                        || group.kind.matches(&query)
                        || group.review.as_ref().is_some_and(|review| {
                            review.summary.to_lowercase().contains(&query)
                                || review.examples.iter().any(|path| path.to_lowercase().contains(&query))
                        })
                        || group.files.iter().any(|file| {
                            file.path.to_string_lossy().to_lowercase().contains(&query)
                        }))
            })
            .collect()
    }

    /// Up to `MAX_SHOWN_GROUPS` largest matching folders, always retaining every selected matching
    /// folder so ticked rows never disappear when a search is cleared.
    fn visible_drive_matches(&self) -> (Vec<(usize, &global::Group)>, usize) {
        let all = self.drive_matches();
        let total = all.len();
        let selected_count = all
            .iter()
            .filter(|(i, _)| self.drive_selected.contains(i))
            .count();
        let mut unselected_left = global::MAX_SHOWN_GROUPS.saturating_sub(selected_count);
        let kept = all
            .into_iter()
            .filter(|(i, _)| {
                if self.drive_selected.contains(i) {
                    true
                } else if unselected_left > 0 {
                    unselected_left -= 1;
                    true
                } else {
                    false
                }
            })
            .collect();
        (kept, total)
    }

    fn drive_status_row(&self) -> RowView {
        let (name, sub) = if !self.drive_prefs.enabled {
            (
                "Full-disk scan is off",
                "Turn on “Scan all drives for extra files” in Options to include local fixed drives."
                    .to_string(),
            )
        } else if !self.drive_prefs.active() {
            (
                "No full-disk file types selected",
                "Select at least one file type in Options to scan local fixed drives.".to_string(),
            )
        } else if self.busy() && self.clean_view == CleanView::Analyzed {
            if self.clean_text.starts_with("DiskSage ") {
                ("Reviewing potential junk", self.clean_text.clone())
            } else if self.clean_text.starts_with("Scanning ") {
                ("Scanning local fixed drives", self.clean_text.clone())
            } else {
                (
                    "Waiting for catalog scan",
                    format!(
                        "Will scan local fixed drives for {}.",
                        self.drive_prefs.short_note()
                    ),
                )
            }
        } else if self.clean_view == CleanView::Analyzed
            && (self.drive_found.cancelled
                || matches!(self.clean_end, Some(CleanEnd::Cancelled | CleanEnd::Died)))
        {
            (
                "Full-disk scan stopped early",
                "Run Analyze again to scan the remaining drives.".to_string(),
            )
        } else if self.drive_prefs.disk_sage && matches!(self.drive_found.disk_sage, Some(Err(_))) {
            ("DiskSage review incomplete", "See the scan notice for details.".into())
        } else if self.clean_view == CleanView::Analyzed && self.drive_ran {
            (
                "No extra files found on local drives",
                "Matching files are already covered by the categories above or none were found."
                    .to_string(),
            )
        } else {
            (
                "Ready to scan local fixed drives",
                format!(
                    "Included in Analyze: {} — configure in Options.",
                    self.drive_prefs.short_note()
                ),
            )
        };
        RowView {
            check: Check::None,
            enabled: false,
            muted: true,
            name: name.into(),
            sub: Some(sub.clone()),
            detail: vec![
                ("item".into(), "All drives".into()),
                ("status".into(), sub),
                ("automatic cleaning".into(), AUTO_MANUAL.into()),
            ],
            ..blank_row(DRIVE_STATUS_ROW.into(), RowKind::Item)
        }
    }

    fn tally_cleaner(&self, t: &mut Tally, i: usize) {
        let Some(rs) = &self.rules else { return };
        let c = &rs.cleaners[i];
        for o in &c.options {
            t.add(
                self.option_on(c, o),
                self.rule_found_of(&rules::key(c, o)).map(|f| f.bytes),
            );
        }
    }

    // ---------- rows ----------

    /// The categories as the list shows them, in order: each with the rows the search leaves. A
    /// cleaning that was cancelled or stopped leaves no analysis to choose from: the report fills the
    /// place of the list. A category the search leaves empty is not there; the rows of a category
    /// are kept when the search is in their name or in their description (Winapp2: in the name of
    /// the section, of the cleaner or of one of its options, as before).
    pub(super) fn shown_groups(&self, admin: bool) -> Vec<Shown> {
        let dropped = self.clean_view == CleanView::Cleaned
            && !self.busy()
            && self.clean_report.as_ref().is_some_and(|r| r.cancelled);
        if dropped {
            return Vec::new();
        }
        let needle = self.rule_search.trim().to_lowercase();
        let hit = |text: &str| text.to_lowercase().contains(&needle);
        let keep =
            |r: &RowView| needle.is_empty() || hit(&r.name) || r.sub.as_deref().is_some_and(hit);
        let hide_empty = self.hide_empty
            && self.clean_view == CleanView::Analyzed
            && !self.busy()
            && needle.is_empty();
        let mut shown = Vec::new();
        for g in self.groups() {
            let mut entries: Vec<Entry> = match &g.members {
                Members::Unified {
                    builtin,
                    natives,
                    cleaners,
                } => {
                    let mut entries: Vec<Entry> = builtin
                        .iter()
                        .map(|&i| Entry {
                            row: self.category_row(i, admin),
                            files: self.found_of(i).map_or(0, |f| f.count),
                        })
                        .collect();
                    for &n in natives {
                        let item = &self.natives[n];
                        let found = self.native_found_of(&rules::native_key(item));
                        if item.id == crate::rustup_clean::ID {
                            if let Some(f) = found.filter(|f| !f.items.is_empty()) {
                                for (i, name) in f.items.iter().enumerate() {
                                    let version = crate::rustup_clean::selection(f, std::iter::once(i));
                                    let mut row = self.native_row(item, admin, Some(&version));
                                    row.id = self.toolchain_row(i);
                                    row.name = format!("Rust toolchain {name}");
                                    row.check = if row.enabled && self.toolchains.contains(&i) {
                                        Check::On
                                    } else {
                                        Check::Off
                                    };
                                    entries.push(Entry { row, files: version.files });
                                }
                                continue;
                            }
                        }
                        let mut row = self.native_row(item, admin, found);
                        if item.id == crate::rustup_clean::ID {
                            row.enabled = false;
                            row.check = Check::None;
                        }
                        entries.push(Entry { row, files: found.map_or(0, |f| f.files) });
                    }
                    if let Some(rs) = &self.rules {
                        entries.extend(
                            cleaners
                                .iter()
                                .flat_map(|&i| rs.cleaners[i].options.iter().map(move |o| (i, o)))
                                .map(|(i, o)| self.option_entry(&rs.cleaners[i], o)),
                        );
                    }
                    entries
                }
                Members::Winapp2 => {
                    let Some(rs) = &self.rules else { continue };
                    let mut entries = Vec::new();
                    for (section, idx) in winapp2_matches(rs, &self.rule_search) {
                        let mut sec_entries: Vec<Entry> = idx
                            .iter()
                            .flat_map(|&i| rs.cleaners[i].options.iter().map(move |o| (i, o)))
                            .map(|(i, o)| self.option_entry(&rs.cleaners[i], o))
                            .collect();
                        if hide_empty {
                            sec_entries.retain(keep_when_hiding_empty);
                        }
                        if sec_entries.is_empty() {
                            continue;
                        }
                        let header_count = if hide_empty {
                            sec_entries.len()
                        } else {
                            idx.len()
                        };
                        entries.push(Entry {
                            row: RowView {
                                name: format!(
                                    "{section} ({})",
                                    sys::fmt_count(header_count as u64)
                                ),
                                ..blank_row(format!("{SECTION_ROW}{section}"), RowKind::Header)
                            },
                            files: 0,
                        });
                        entries.extend(sec_entries);
                    }
                    entries
                }
                Members::DriveScan => {
                    let mut entries = Vec::new();
                    if self.clean_view == CleanView::Analyzed
                        && self.drive_ran
                        && self.drive_prefs.enabled
                    {
                        let available = !self.busy() && !self.confirm_clean;
                        let prefix = self.drive_row_prefix();
                        let (kept, _) = self.visible_drive_matches();
                        for &kind in global::KIND_ORDER {
                            let kind_groups: Vec<(usize, &global::Group)> = kept
                                .iter()
                                .copied()
                                .filter(|(_, group)| group.kind == kind)
                                .collect();
                            if kind_groups.is_empty() {
                                continue;
                            }
                            entries.push(Entry {
                                row: RowView {
                                    name: format!(
                                        "{} ({})",
                                        kind.label(),
                                        sys::fmt_count(kind_groups.len() as u64)
                                    ),
                                    ..blank_row(
                                        format!("drive-kind:{}", kind.label()),
                                        RowKind::Header,
                                    )
                                },
                                files: 0,
                            });
                            for (index, group) in kind_groups {
                                entries.push(Entry {
                                    row: global::row(
                                        format!("{prefix}{index}"),
                                        group,
                                        self.drive_selected.contains(&index),
                                        available,
                                    ),
                                    files: group.count,
                                });
                            }
                        }
                        if entries.is_empty() && !hide_empty && needle.is_empty() {
                            entries.push(Entry {
                                row: self.drive_status_row(),
                                files: 0,
                            });
                        }
                    } else if !hide_empty {
                        let row = self.drive_status_row();
                        if keep(&row) {
                            entries.push(Entry { row, files: 0 });
                        }
                    }
                    entries
                }
            };
            if !matches!(g.members, Members::Winapp2 | Members::DriveScan) {
                entries.retain(|e| keep(&e.row));
                if hide_empty {
                    entries.retain(keep_when_hiding_empty);
                }
            }
            if entries.iter().any(|e| e.row.kind != RowKind::Header) {
                shown.push(Shown {
                    id: g.id,
                    name: g.name,
                    entries,
                });
            }
        }
        shown
    }

    fn option_entry(&self, c: &xiox_rules::Cleaner, o: &xiox_rules::Opt) -> Entry {
        Entry {
            row: self.option_row(c, o),
            files: self.rule_found_of(&rules::key(c, o)).map_or(0, |f| f.count),
        }
    }

    /// The flat list the page draws: a `Group` row, then the rows of its category, each sub-heading with its box.
    pub(super) fn list_rows(&self, shown: Vec<Shown>, busy: bool) -> Vec<RowView> {
        let mut rows = Vec::new();
        for g in shown {
            rows.push(self.group_row(&g, busy));
            rows.extend(g.entries.into_iter().map(|e| e.row));
        }
        crate::view::box_headers(&mut rows, busy);
        rows
    }

    /// The line of a category: its box (what it can tick: on, off or some), and once the analysis has
    /// answered there, the files and bytes of its rows. Rows at the Caution level are not ticked by
    /// the box, and the line says so.
    fn group_row(&self, g: &Shown, busy: bool) -> RowView {
        let check = crate::view::box_of(g.entries.iter().map(|e| &e.row));
        let analysed = g
            .entries
            .iter()
            .any(|e| e.row.bytes.is_some() || e.row.size_text.is_some());
        let caution = g
            .entries
            .iter()
            .any(|e| e.row.kind == RowKind::Item && e.row.level == Some(LevelView::Caution));
        let (cells, bytes) = if analysed
            && g.id == DRIVE_SCAN_GROUP
            && self.clean_view == CleanView::Analyzed
            && self.drive_ran
            && self.drive_prefs.enabled
        {
            let matched = self.drive_matches();
            let total_files: u64 = matched
                .iter()
                .map(|(_, group)| group.count)
                .fold(0u64, u64::saturating_add);
            let total_bytes: u64 = matched
                .iter()
                .map(|(_, group)| group.bytes)
                .fold(0u64, u64::saturating_add);
            (vec![sys::fmt_count(total_files)], Some(total_bytes))
        } else {
            (
                if analysed {
                    vec![sys::fmt_count(g.entries.iter().map(|e| e.files).sum())]
                } else {
                    Vec::new()
                },
                analysed.then(|| g.entries.iter().filter_map(|e| e.row.bytes).sum()),
            )
        };
        RowView {
            check,
            enabled: check != Check::None && !busy,
            name: g.name.clone(),
            cells,
            bytes,
            why: caution.then(|| CAUTION_BOX.to_string()),
            ..blank_row(g.id.clone(), RowKind::Group)
        }
    }

    fn category_row(&self, i: usize, admin: bool) -> RowView {
        let c = &cleaner::CATEGORIES[i];
        let level = if c.default_on {
            LevelView::Recommended
        } else {
            LevelView::Optional
        };
        let found = self.found_of(i);
        let mode = if c.kind == cleaner::Kind::RecycleBin {
            MODE_BIN
        } else {
            MODE
        };
        let mut detail = vec![("item".to_string(), c.name.to_string())];
        if let Some(f) = found {
            detail.push(("files".into(), sys::fmt_count(f.count)));
            detail.push(("size".into(), sys::fmt_size(f.bytes)));
            if f.recent_bytes > 0 {
                detail.push((
                    "kept".into(),
                    format!(
                        "{} newer than {} hours",
                        sys::fmt_size(f.recent_bytes),
                        cleaner::TEMP_MIN_AGE_HOURS
                    ),
                ));
            }
        }
        detail.extend([
            ("level".to_string(), level_text(level).to_string()),
            ("mode".into(), mode.into()),
            ("why".into(), c.help.into()),
        ]);
        let auto = if crate::autoclean::category_eligible(c) {
            AUTO_ELIGIBLE
        } else {
            AUTO_MANUAL
        };
        detail.push((AUTO.into(), auto.into()));
        if let Some(f) = found.filter(|f| f.unverified > 0) {
            detail.push(("unverified".into(), format!("{} files could not be verified and were left out.", f.unverified)));
        }
        if let Some(f) = found.filter(|f| f.skipped_dirs > 0) {
            let folders = sys::plural(f.skipped_dirs, "folder", "folders");
            detail.push(("skipped".into(), format!("{folders} could not be read or verified.")));
        }
        RowView {
            check: if self.clean_sel[i] {
                Check::On
            } else {
                Check::Off
            },
            name: c.name.into(),
            sub: Some(c.help.into()),
            level: Some(level),
            cells: found
                .map(|f| vec![sys::fmt_count(f.count)])
                .unwrap_or_default(),
            bytes: found.map(|f| f.bytes),
            why: (c.needs_admin && !admin).then(|| NEEDS_ADMIN.to_string()),
            detail,
            lines: found.map(|f| f.verified.reasons.clone()).unwrap_or_default(),
            ..blank_row(format!("cat:{i}"), RowKind::Item)
        }
    }

    fn native_row(&self, item: &native::NativeItem, admin: bool, found: Option<&native::NativeFound>) -> RowView {
        let key = rules::native_key(item);
        let blocked = self.processes.native_blocked(item);
        let admin_note =
            (blocked.is_none() && item.needs_admin && !admin).then(|| NEEDS_ADMIN.to_string());
        let level = match (item.warning, item.default_on) {
            (Some(_), _) => LevelView::Caution,
            (None, true) => LevelView::Recommended,
            (None, false) => LevelView::Optional,
        };
        let mut detail = vec![("item".to_string(), item.label.to_string())];
        if let Some(f) = found {
            detail.push(("files".into(), sys::fmt_count(f.files)));
            let size_val = match &f.size_text {
                Some(st) if f.bytes == 0 => st.clone(),
                _ => sys::fmt_size(f.bytes),
            };
            detail.push(("size".into(), size_val));
        }
        detail.extend([
            ("level".to_string(), level_text(level).to_string()),
            ("mode".into(), MODE.into()),
            ("why".into(), item.description.into()),
        ]);
        let auto = if item.needs_preview {
            "Manual only (requires an analysis preview)"
        } else {
            AUTO_MANUAL
        };
        detail.push((AUTO.into(), auto.into()));
        if let Some(note) = &admin_note {
            detail.push(("note".into(), note.clone()));
        }
        if let Some(w) = item.warning {
            detail.push(("warning".into(), w.into()));
        }
        let size_text = found.and_then(|f| f.size_text.clone());
        let bytes = found.and_then(|f| {
            if f.size_text.is_some() && f.bytes == 0 {
                None
            } else {
                Some(f.bytes)
            }
        });
        RowView {
            check: if blocked.is_none() && self.rule_sel.contains(&key) {
                Check::On
            } else {
                Check::Off
            },
            enabled: blocked.is_none(),
            name: item.label.into(),
            sub: Some(item.description.into()),
            level: Some(level),
            // Channels, DNS and the clipboard are not files: the number is in the detail.
            cells: found
                .map(|f| {
                    vec![if f.files > 0 {
                        sys::fmt_count(f.files)
                    } else {
                        "—".to_string()
                    }]
                })
                .unwrap_or_default(),
            bytes,
            size_text,
            muted: blocked.is_some(),
            why: blocked
                .or_else(|| item.warning.map(str::to_string))
                .or(admin_note),
            detail,
            lines: found.map(|f| f.detail.clone()).unwrap_or_default(),
            ..blank_row(key, RowKind::Item)
        }
    }

    fn option_row(&self, c: &xiox_rules::Cleaner, o: &xiox_rules::Opt) -> RowView {
        let key = rules::key(c, o);
        let blocked = self.processes.blocked(c, o);
        let name = rules::row_label(c, o);
        let description = [&o.description, &c.description]
            .into_iter()
            .find(|d| !d.is_empty())
            .cloned();
        let level = match (&o.warning, o.default_on) {
            (Some(_), _) => LevelView::Caution,
            (None, true) => LevelView::Recommended,
            (None, false) => LevelView::Optional,
        };
        let found = self.rule_found_of(&key);
        let mut detail = vec![("item".to_string(), name.clone())];
        if let Some(f) = found {
            detail.push(("files".into(), sys::fmt_count(f.count)));
            detail.push(("size".into(), sys::fmt_size(f.bytes)));
        }
        detail.extend([
            ("level".to_string(), level_text(level).to_string()),
            ("mode".into(), MODE.into()),
        ]);
        let auto = if crate::autoclean::option_eligible(c, o) {
            AUTO_ELIGIBLE
        } else {
            AUTO_MANUAL
        };
        detail.push((AUTO.into(), auto.into()));
        detail.extend(description.clone().map(|d| ("why".to_string(), d)));
        detail.extend(o.warning.clone().map(|w| ("warning".to_string(), w)));
        let left = found.filter(|f| f.skipped > 0);
        if let Some(f) = left {
            detail.push((
                "left".into(),
                format!(
                    "{} left (protected or unreadable)",
                    sys::plural(f.skipped as usize, "item", "items")
                ),
            ));
        }
        RowView {
            check: if blocked.is_none() && self.rule_sel.contains(&key) {
                Check::On
            } else {
                Check::Off
            },
            enabled: blocked.is_none(),
            name,
            sub: description,
            level: Some(level),
            cells: found
                .map(|f| vec![sys::fmt_count(f.count)])
                .unwrap_or_default(),
            bytes: found.map(|f| f.bytes),
            muted: blocked.is_some(),
            why: blocked,
            detail,
            lines: left.map(|f| f.skipped_reasons.clone()).unwrap_or_default(),
            ..blank_row(key, RowKind::Item)
        }
    }

    // ---------- the rest of the view ----------

    fn options_view(&self) -> Vec<OptionView> {
        let editable = self.editable().is_ok();
        let mut v = vec![
            OptionView::Toggle {
                id: "onlyOld".into(),
                label: format!(
                    "Only delete Temp files older than {} hours",
                    cleaner::TEMP_MIN_AGE_HOURS
                ),
                on: self.only_old,
                enabled: editable,
                hint: None,
            },
            OptionView::Toggle {
                id: "hideEmpty".into(),
                label: "Hide empty items after analysis".into(),
                on: self.hide_empty,
                enabled: editable,
                hint: None,
            },
        ];
        if self.global_enabled {
            let sub_enabled = editable && self.drive_prefs.enabled;
            v.extend([
                OptionView::Toggle {
                    id: "driveScan".into(),
                    label: "Scan all drives for extra files".into(),
                    on: self.drive_prefs.enabled,
                    enabled: editable,
                    hint: Some(
                        "Searches local fixed drives during Analyze for files outside the built-in categories. Discovered folders start unticked and always ask before deleting."
                            .into(),
                    ),
                },
                OptionView::Toggle {
                    id: "driveTemp".into(),
                    label: "Temporary files and unfinished downloads (.tmp, .temp, .crdownload, .part)".into(),
                    on: self.drive_prefs.temporary,
                    enabled: sub_enabled,
                    hint: None,
                },
                OptionView::Toggle {
                    id: "driveLogs".into(),
                    label: "Logs and diagnostics (.log, .dmp, .etl, .hprof)".into(),
                    on: self.drive_prefs.logs,
                    enabled: sub_enabled,
                    hint: Some(
                        "A .dmp is listed only when it is a Windows crash dump. A .log beside a database's files is its journal and is never listed."
                            .into(),
                    ),
                },
                OptionView::Toggle {
                    id: "driveCaches".into(),
                    label: "Generated caches (GPU, shader, code cache, npm)".into(),
                    on: self.drive_prefs.caches,
                    enabled: sub_enabled,
                    hint: None,
                },
                OptionView::Toggle {
                    id: "driveReviewOnly".into(),
                    label: "Review-only folders (backups, sessions, offline web data)".into(),
                    on: self.drive_prefs.review_only,
                    enabled: sub_enabled,
                    hint: Some("Listed for inspection only; never selected for removal.".into()),
                },
                OptionView::Toggle {
                    id: "driveDiskSage".into(),
                    label: "Find potential junk with DiskSage".into(),
                    on: self.drive_prefs.disk_sage,
                    enabled: sub_enabled,
                    hint: Some("Uses local metadata for matches at least 14 days old. Up to five new reviews per scan. Run without administrator rights. Suggestions cannot be selected for cleanup.".into()),
                },
            ]);
        }
        if self.natives.iter().any(|i| i.id == browserdb::COOKIES_ID) {
            v.push(OptionView::Button {
                id: "keepList".into(),
                label: "Edit cookie keep list".into(),
                enabled: self.unlocked().is_ok(),
                hint: Some(KEEP_LIST_HINT.into()),
            });
        }
        // Winapp2's own line: when no copy came (offline at the first start) it is the only place that says why.
        if let Some(rs) = &self.rules {
            let (text, why) = rules::status_line(rs, self.winapp2_update.as_ref());
            let hint: Vec<&str> = why
                .as_deref()
                .into_iter()
                .chain(rs.warnings.iter().map(String::as_str))
                .collect();
            v.push(OptionView::Text {
                text,
                tone: Tone::Info,
                hint: (!hint.is_empty()).then(|| hint.join("\n")),
            });
        }
        if let Some(e) = &self.store_err {
            v.push(OptionView::Text {
                text: e.clone(),
                tone: Tone::Error,
                hint: None,
            });
        }
        v
    }

    fn job_view(&self) -> Option<JobView> {
        if !self.busy() {
            return None;
        }
        let label = if self.cancelling() {
            "Cancelling…"
        } else if self.clean_view == CleanView::Cleaned {
            "Cleaning…"
        } else if self.will_clean() {
            "Analyzing before cleanup…"
        } else {
            "Analyzing…"
        };
        Some(JobView {
            label: label.into(),
            fraction: self.clean_progress,
            detail: (!self.clean_text.is_empty()).then(|| self.clean_text.clone()),
        })
    }

    fn analysis_space(&self) -> Space {
        let mut space = Space::default();
        if self.clean_view != CleanView::Analyzed || self.busy() {
            return space;
        }
        for (i, &on) in self.clean_sel.iter().enumerate() {
            if let Some(f) = self.found_of(i) {
                space.add(f.bytes, f.count, on, None);
                if f.recent_bytes > 0 {
                    let reason = format!(
                        "Temp files newer than {} hours",
                        cleaner::TEMP_MIN_AGE_HOURS
                    );
                    space.add(f.recent_bytes, 0, false, Some(reason));
                }
            }
        }
        for item in &self.natives {
            let key = rules::native_key(item);
            if let Some(f) = self.native_found_of(&key) {
                if item.id == crate::rustup_clean::ID {
                    for (i, c) in f.candidates.iter().enumerate() {
                        space.add(c.bytes, c.files, self.toolchains.contains(&i), self.processes.native_blocked(item));
                    }
                    continue;
                }
                space.add(
                    f.bytes,
                    f.files,
                    self.rule_sel.contains(&key),
                    self.processes.native_blocked(item),
                );
            }
        }
        if let Some(rs) = &self.rules {
            for c in &rs.cleaners {
                for o in &c.options {
                    let key = rules::key(c, o);
                    if let Some(f) = self.rule_found_of(&key) {
                        space.add(
                            f.bytes,
                            f.count,
                            self.rule_sel.contains(&key),
                            self.processes.blocked(c, o),
                        );
                    }
                }
            }
        }
        if self.drive_prefs.enabled {
            for (i, group) in self.drive_found.groups.iter().enumerate() {
                if !self.drive_prefs.includes(group.kind)
                    || !group.visible(self.drive_prefs.review_only)
                {
                    continue;
                }
                let verified = global::verified_bytes(group);
                space.add(
                    verified,
                    group.files.len() as u64,
                    self.drive_selected.contains(&i),
                    None,
                );
                let rest = group.bytes.saturating_sub(verified);
                let limited = group.limited_bytes.unwrap_or(0).min(rest);
                if limited > 0 {
                    space.add(limited, 0, false, Some("Drive verification limit reached".into()));
                }
                if rest > limited {
                    let reason = group
                        .kind
                        .review_only()
                        .unwrap_or("Protected or unverified files on local drives");
                    space.add(rest - limited, 0, false, Some(reason.to_string()));
                }
            }
        }
        space
    }

    fn footer_view(&self, space: &Space) -> Option<String> {
        if self.clean_view != CleanView::Analyzed || self.busy() {
            return None;
        }
        Some(format!(
            "Selected: {} · {}",
            self.selected_size_label(space),
            sys::plural(self.clean_count(), "item", "items")
        ))
    }

    fn freed_so_far(&self) -> u64 {
        self.cleaned.iter().flatten().map(|c| c.freed).sum::<u64>()
            + self.native_cleaned.iter().map(|r| r.2.freed).sum::<u64>()
            + self.rule_cleaned.iter().map(|r| r.2.freed).sum::<u64>()
            + self.drive_cleaned.as_ref().map_or(0, |d| d.freed)
    }

    fn has_maintenance(&self) -> bool {
        self.selected_natives().any(|item| crate::winupdate::always_confirm(item.id))
    }

    fn selected_size_label(&self, space: &Space) -> String {
        if self.has_maintenance() {
            if space.selected == 0 { return "Windows maintenance (size unknown)".into(); }
            return format!("{} plus Windows maintenance", sys::fmt_size(space.selected));
        }
        sys::fmt_size(space.selected)
    }

    fn selection_size(&self, space: &Space) -> String {
        if self.has_maintenance() {
            if space.selected == 0 && space.files == 0 {
                return "Windows determines space savings during maintenance".into();
            }
            return format!("{} measured, plus Windows maintenance", sys::fmt_size(space.selected));
        }
        to_delete_text(space.selected, space.files)
    }

    fn status_view(&self, space: &Space) -> StatusView {
        let (busy, cancelling) = (self.busy(), self.cancelling());
        let (badge, text) = match self.clean_view {
            CleanView::Empty if self.loading_rules() => (
                "Loading".into(),
                "Reading cleanup rules before analysis".into(),
            ),
            CleanView::Empty => (
                "Ready".to_string(),
                "Pick what to clean, then analyze".to_string(),
            ),
            CleanView::Analyzed if busy => (
                if cancelling {
                    "Cancelling"
                } else {
                    "Analyzing"
                }
                .to_string(),
                String::new(),
            ),
            CleanView::Analyzed => (
                analysis_title(false, self.clean_end).0.to_string(),
                self.selection_size(space),
            ),
            CleanView::Cleaned if busy => (
                if cancelling { "Cancelling" } else { "Cleaning" }.to_string(),
                format!("{} freed", sys::fmt_size(self.freed_so_far())),
            ),
            CleanView::Cleaned => (
                self.report_title().to_string(),
                self.clean_report.as_ref().map_or_else(
                    || format!("{} freed", sys::fmt_size(self.freed_so_far())),
                    |r| {
                        let unmeasured = self.native_cleaned.iter().any(|(key, _, result)| {
                            key.strip_prefix(rules::NATIVE_PREFIX).is_some_and(crate::winupdate::always_confirm)
                                && !result.done.is_empty()
                        });
                        if unmeasured && r.freed_bytes == 0 && r.recycled_bytes == 0 {
                            "Windows maintenance finished. Space savings were not measured.".into()
                        } else {
                            sys::cleanup_status(r)
                        }
                    },
                ),
            ),
        };
        StatusView { badge, text }
    }

    fn report_title(&self) -> &'static str {
        match (
            self.clean_end,
            self.clean_report.as_ref().is_some_and(|r| r.cancelled),
        ) {
            (Some(CleanEnd::Died), _) => "Cleanup stopped",
            (_, true) => "Cleanup cancelled",
            _ => "Cleanup done",
        }
    }

    /// The analysis that was cut short says so; drive-scan caveats are surfaced alongside it.
    fn notices_view(&self, space: &Space) -> Vec<NoticeView> {
        if self.clean_view != CleanView::Analyzed || self.busy() {
            return Vec::new();
        }
        let mut notices = Vec::new();
        if self.clean_end == Some(CleanEnd::Done) {
            notices.push(space.notice(
                self.global_enabled && self.drive_prefs.enabled && !self.drive_prefs.review_only,
                self.selected_size_label(space),
            ));
        }
        let mut push = |tone, text: String| {
            notices.push(NoticeView {
                tone,
                text,
                more: Vec::new(),
            });
        };
        if let Some(text) = analysis_title(false, self.clean_end).1 {
            push(Tone::Error, text.into());
        }
        if self.global_enabled && self.drive_ran && self.drive_prefs.enabled {
            if self.drive_prefs.disk_sage {
                match &self.drive_found.disk_sage {
                    Some(Ok(text)) => push(Tone::Info, text.clone()),
                    Some(Err(text)) => push(Tone::Warn, text.clone()),
                    None => {}
                }
            }
            let (kept, matched) = self.visible_drive_matches();
            if matched > kept.len() {
                push(
                    Tone::Info,
                    format!(
                        "Showing the {} largest matching folders on local drives (out of {}). Selected folders stay visible. Use Search to narrow the list.",
                        sys::fmt_count(kept.len() as u64),
                        sys::fmt_count(matched as u64),
                    ),
                );
            }
            if self.drive_found.limited {
                push(
                    Tone::Warn,
                    format!(
                        "Up to {} per drive are verified for removal. Other matches are still shown.",
                        sys::plural(global::Limits::DEFAULT.files_per_root, "file", "files")
                    ),
                );
            }
            if self.drive_found.unreadable > 0 {
                push(
                    Tone::Warn,
                    format!(
                        "{} could not be read during the full-disk scan.",
                        sys::plural(self.drive_found.unreadable, "entry", "entries")
                    ),
                );
            }
            if self.drive_found.unverified > 0 {
                push(
                    Tone::Warn,
                    format!(
                        "Xiox could not verify the identity of {}. They are excluded from removal.",
                        sys::plural(self.drive_found.unverified, "file", "files")
                    ),
                );
            }
        }
        if let Some(text) = self.analysis_timing.as_ref().and_then(Timing::note) {
            push(Tone::Info, text);
        }
        notices
    }

    fn empty_view(&self, nothing: bool) -> Option<EmptyView> {
        if !nothing {
            return None;
        }
        let search = self.rule_search.trim();
        Some(if !search.is_empty() {
            EmptyView {
                title: "No matches".into(),
                text: format!("Nothing matches “{search}”."),
            }
        } else if self.hide_empty && self.clean_view == CleanView::Analyzed && !self.busy() {
            EmptyView {
                title: "Everything looks clean".into(),
                text: "Nothing to free was found across the analyzed items. Turn off “Hide empty items after analysis” in Options to view all items."
                    .into(),
            }
        } else {
            EmptyView {
                title: "Cleanup".into(),
                text: "Nothing to choose in this list.".into(),
            }
        })
    }

    /// Selected built-in categories, native items, options and drive folders that will run: the number on «Clean».
    fn clean_count(&self) -> usize {
        self.clean_sel.iter().filter(|b| **b).count()
            + rules::active_natives(&self.natives, &self.rule_sel, &self.processes).iter()
                .map(|item| if item.id == crate::rustup_clean::ID { self.toolchains.len() } else { 1 })
                .sum::<usize>()
            + self.rules.as_ref().map_or(0, |rs| {
                rules::active_choices(&rs.cleaners, &self.rule_sel, &self.processes).len()
            })
            + self.drive_selected.len()
    }

    fn actions_view(&self) -> Vec<ActionView> {
        let busy = self.busy();
        let can_analyze = !busy && !self.confirm_clean && !self.loading_rules();
        let can_clean =
            can_analyze && self.any_selected() && self.analysis_ready();
        let action = |id: &str, label: String, key: &str, enabled, primary| ActionView {
            id: id.into(),
            label,
            key: Some(key.into()),
            enabled,
            primary,
        };
        let mut v = Vec::new();
        if !busy && self.clean_view != CleanView::Cleaned {
            v.push(ActionView {
                id: "analyzeAndClean".into(),
                label: "Analyze & clean".into(),
                key: None,
                enabled: can_analyze && self.direct_selection().is_ok(),
                primary: false,
            });
        }
        v.push(action("analyze", "Analyze".into(), "a", can_analyze, false));
        if busy {
            let cancelling = self.cancelling();
            v.push(action(
                "cancel",
                if cancelling {
                    "Cancelling…"
                } else {
                    "Cancel"
                }
                .into(),
                "Esc",
                !cancelling,
                false,
            ));
        }
        let label = match self.clean_count() {
            0 => "Clean".to_string(),
            n => clean_label(n),
        };
        v.push(action("clean", label, "Enter", can_clean, true));
        v
    }

    fn dialog_view(&self, space: &Space) -> Option<DialogView> {
        if !self.confirm_clean {
            return None;
        }
        let ready = self.confirm_cautions.is_empty() || self.confirm_ack;
        let button = |id: &str, label: &str, enabled, primary| ButtonView {
            id: id.into(),
            label: label.into(),
            enabled,
            primary,
        };
        let has_drive = !self.confirm_drive_files.is_empty();
        let (bytes, files) = (space.selected, space.files);
        let permanent = has_drive || !self.confirm_rows.is_empty();
        let text = if has_drive {
            "The selected files will be deleted permanently. Review the files listed below. Files that changed or are open for writing will be left in place."
        } else {
            "The selected files will be deleted permanently. Files in use are left where they are."
        };
        let maintenance = self.has_maintenance();
        let size = if maintenance {
            self.selection_size(space)
        } else {
            to_delete_text(bytes, files)
        };
        let mut summary = vec![clean_label(self.clean_count()), size];
        let mut buttons = vec![button(
            "continue",
            &clean_label(self.clean_count()),
            ready,
            true,
        )];
        let rows = if has_drive {
            let total = self.confirm_rows.len() + self.confirm_drive_files.len();
            let start = self.confirm_review_page * global::REVIEW_PAGE_SIZE;
            let end = (start + global::REVIEW_PAGE_SIZE).min(total);
            if total > global::REVIEW_PAGE_SIZE {
                summary.push(format!(
                    "Reviewing {}–{} of {} entries",
                    sys::fmt_count(start as u64 + 1),
                    sys::fmt_count(end as u64),
                    sys::fmt_count(total as u64),
                ));
                buttons.push(button("previousFiles", "Previous files", start > 0, false));
                buttons.push(button("nextFiles", "Next files", end < total, false));
            }
            self.confirm_drive_files
                .iter()
                .chain(&self.confirm_rows)
                .skip(start)
                .take(global::REVIEW_PAGE_SIZE)
                .cloned()
                .collect()
        } else {
            self.confirm_rows.clone()
        };
        buttons.push(button("cancel", "Cancel", true, false));
        Some(DialogView {
            id: "confirm".into(),
            title: "Start cleaning?".into(),
            text: if maintenance {
                let mut lines = vec!["Windows will run the selected maintenance operations. Review their effects below.".into()];
                if has_drive || self.confirm_rows.len() > self.selected_natives().filter(|i| crate::winupdate::always_confirm(i.id)).count() {
                    lines.push(text.into());
                }
                lines
            } else {
                vec![text.into()]
            },
            summary,
            permanent,
            rows,
            warnings_title: (!self.confirm_warnings.is_empty())
                .then(|| "Notes for the chosen items".to_string()),
            warnings: self.confirm_warnings.clone(),
            caution_title: (!self.confirm_cautions.is_empty()).then(|| {
                format!(
                    "{} at the Caution level:",
                    sys::plural(self.confirm_cautions.len(), "item", "items")
                )
            }),
            cautions: self.confirm_cautions.clone(),
            ack: (!self.confirm_cautions.is_empty()).then_some(self.confirm_ack),
            remember: (!self.always_confirm()).then_some(self.confirm_remember),
            error: None,
            // The confirming button says what it does and to what, as the action that opened the dialog does: "Clean 8 items".
            buttons,
        })
    }

    // ---------- the report ----------

    /// The line of a file or an item that stayed: a file names the category that listed it, an item
    /// (the report keeps the label of those as a path without a folder) names itself.
    fn report_line(&self, path: &Path, why: &str) -> ReportLine {
        if !path.is_absolute() {
            return ReportLine {
                item: path.display().to_string(),
                why: why.into(),
                path: String::new(),
            };
        }
        let owner = self.cleaned.iter().enumerate().find(|(_, c)| {
            c.as_ref()
                .is_some_and(|c| c.failures.iter().any(|(p, _)| p == path))
        });
        let from_drive = self
            .drive_cleaned
            .as_ref()
            .is_some_and(|dc| dc.failed.iter().any(|(p, _)| p == path));
        let item = if let Some((i, _)) = owner {
            cleaner::CATEGORIES[i].name.to_string()
        } else if from_drive {
            "All drives".to_string()
        } else {
            path.display().to_string()
        };
        ReportLine {
            item,
            why: why.into(),
            path: path.display().to_string(),
        }
    }

    /// One item per category, native item and option that answered: freed, removed, left, the first note.
    fn report_items(&self) -> Vec<ReportItem> {
        let item = |name: &str,
                    freed: u64,
                    removed: u64,
                    left: u64,
                    note: Option<String>,
                    lines: Vec<String>| ReportItem {
            name: name.into(),
            freed_bytes: freed,
            removed,
            left,
            note,
            lines,
        };
        let mut items = Vec::new();
        for (i, c) in self
            .cleaned
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.as_ref().map(|c| (i, c)))
        {
            items.push(item(
                cleaner::CATEGORIES[i].name,
                c.freed,
                c.removed,
                c.failed,
                None,
                Vec::new(),
            ));
        }
        for (_, label, c) in &self.native_cleaned {
            let lines: Vec<String> = c.done.iter().chain(&c.notes).cloned().collect();
            items.push(item(
                label,
                c.freed,
                c.removed,
                c.failed,
                c.notes.first().cloned(),
                lines,
            ));
        }
        for (_, label, c) in &self.rule_cleaned {
            let mut lines = c.notes.clone();
            lines.extend(
                c.backup
                    .iter()
                    .map(|b| format!("Registry backup: {}", b.display())),
            );
            items.push(item(
                label,
                c.freed,
                c.removed,
                c.failed,
                lines.first().cloned(),
                lines,
            ));
        }
        if let Some(dc) = &self.drive_cleaned {
            for entry in &dc.items {
                items.push(item(
                    &format!("{} ({})", entry.name, entry.kind_label),
                    entry.freed,
                    entry.removed,
                    entry.failed,
                    entry.note.clone(),
                    Vec::new(),
                ));
            }
        }
        items
    }

    fn report_view(&self) -> Option<ReportView> {
        let r = self
            .clean_report
            .as_ref()
            .filter(|_| self.clean_view == CleanView::Cleaned && !self.busy())?;
        let died = self.clean_end == Some(CleanEnd::Died);
        let note = |tone, text: &str| NoticeView {
            tone,
            text: text.into(),
            more: Vec::new(),
        };
        let mut notes = Vec::new();
        if died {
            notes.push(note(
                Tone::Error,
                "An internal error stopped the cleanup: other items may have been touched without appearing here. Press “Analyze” to see what is left.",
            ));
        } else if r.cancelled {
            notes.push(note(
                Tone::Info,
                "Cancelled: the items not started were left where they were.",
            ));
        }
        if !died && !r.failed.is_empty() {
            notes.push(note(
                Tone::Warn,
                "Some files could not be removed. They are listed below.",
            ));
        }
        let lines = |list: &[(std::path::PathBuf, String)]| -> Vec<ReportLine> {
            list.iter()
                .map(|(p, why)| self.report_line(p, why))
                .collect()
        };
        Some(ReportView {
            title: self.report_title().into(),
            freed_bytes: r.freed_bytes,
            recycled_bytes: r.recycled_bytes,
            files: r.files,
            dirs: r.dirs,
            elapsed_ms: r.elapsed_ms,
            cancelled: r.cancelled,
            notes,
            by_category: r.by_category.clone(),
            skipped: lines(&r.skipped),
            failed: lines(&r.failed),
            items: self.report_items(),
            can_save: true,
            saved: self.clean_saved.as_ref().map(|(text, ok)| SavedView {
                text: text.clone(),
                ok: *ok,
            }),
        })
    }
}

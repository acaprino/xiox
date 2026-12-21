//! The Developers section as a `SectionView`: what the page draws, built from the state.
//!
//! The strings that come from the moved helpers (`clean_button`, `confirm_text`, `locked_why`,
//! `fmt_size`, the engine's reasons...) are English at the source, like the sentences written here.

use super::*;
use crate::view::*;
use std::collections::BTreeMap;
use xiox_model::LEAST_COPY_SHARE;

const CHOSEN: &str = "to the Recycle Bin";
const PERMANENT: &str = "permanently";

impl DevState {
    /// The whole section for the page. `rev` is 0: `Core` numbers the views it publishes.
    pub fn view(&self, admin: bool) -> SectionView {
        let busy = self.busy();
        let (selected, total, bytes) = self.selection();
        let rows = self.rows();
        SectionView {
            section: SectionId::Developers,
            rev: 0,
            job: self.job_view(),
            status: self.status_view(selected, total, bytes),
            nav: self.nav_view(),
            options: self.options_view(admin),
            title: self.section.name().to_string(),
            subtitle: self.subtitle(),
            columns: columns(self.section),
            bulk: self.view == View::Scanned
                && !busy
                && self.confirm.is_none()
                && self.section != Section::Copies,
            empty: self.empty_view(rows.is_empty()),
            rows,
            notices: self.notices_view(),
            warnings: self.warnings_view(),
            actions: self.actions_view(selected),
            search: None,
            drive: self.drive.0,
            drives: self.drive_choices(),
            share_of: None,
            dialog: self.dialog_view(),
            report: self.report_view(),
            footer: self.footer(selected, bytes),
        }
    }

    fn drive_choices(&self) -> Vec<ChoiceItem> {
        let Some(scan) = &self.scan else {
            return Vec::new();
        };
        let mut choices: BTreeMap<char, &str> = scan
            .drives
            .iter()
            .map(|drive| (drive.letter, drive.label.as_str()))
            .collect();
        let report_paths = scan
            .projects
            .iter()
            .chain(&scan.worktrees)
            .chain(&scan.other_worktrees)
            .map(|report| report.root.as_path());
        let session_paths = scan
            .archived
            .iter()
            .filter_map(ArchivedSession::storage_path);
        let copy_paths = self
            .copies()
            .flat_map(|scan| &scan.items)
            .filter(|item| self.copy_item(item))
            .filter_map(|item| item.path.as_deref());
        for letter in report_paths
            .chain(session_paths)
            .chain(copy_paths)
            .chain(self.similar().map(|m| m.folder.as_path()))
            .filter_map(drive_letter)
            .chain(self.drive.0)
        {
            choices.entry(letter).or_default();
        }
        choices
            .into_iter()
            .map(|(letter, label)| ChoiceItem {
                id: letter.to_string(),
                label: drive_label(letter, label),
            })
            .collect()
    }

    fn mode_text(&self) -> &'static str {
        match self.settings.remove_mode {
            RemoveMode::Recycle => CHOSEN,
            RemoveMode::Permanent => PERMANENT,
        }
    }

    fn job_view(&self) -> Option<JobView> {
        if !self.busy() {
            return None;
        }
        Some(match &self.tick {
            Some(t) => JobView {
                label: if self.cancelling() {
                    "Cancelling…"
                } else {
                    "Cleaning…"
                }
                .into(),
                fraction: tick_fraction(t),
                detail: Some(tick_text(t)),
            },
            None => JobView {
                label: if self.cancelling() { "Cancelling…".into() } else { self.text.clone() },
                fraction: self.progress,
                detail: None,
            },
        })
    }

    fn status_view(&self, selected: usize, total: usize, bytes: u64) -> StatusView {
        let busy = self.busy();
        let (badge, text) = match (self.view, &self.scan, &self.cleaned) {
            (View::Empty, _, _) if busy => ("Analyzing".to_string(), String::new()),
            (View::Empty, _, _) => ("Ready".to_string(), "No analysis yet".to_string()),
            (View::Cleaned, _, _) if busy => (
                if self.cancelling() {
                    "Cancelling"
                } else {
                    "Cleaning"
                }
                .to_string(),
                String::new(),
            ),
            (View::Scanned, Some(scan), _) if self.section == Section::Copies => {
                let found: Vec<&xiox_project::Item> = self
                    .copies()
                    .flat_map(|s| s.items.iter())
                    .filter(|i| self.copy_on_drive(i))
                    .collect();
                let size = found.iter().filter_map(|i| i.bytes).sum();
                let similar = self.similar().filter(|m| self.drive.includes(&m.folder)).count();
                let suggestions = if similar == 0 { String::new() } else {
                    format!(" · {} to review", plural(similar, "similar folder", "similar folders"))
                };
                (
                    "Analysis done".to_string(),
                    format!(
                        "{} · {}{suggestions}{}",
                        plural(found.len(), "copy", "copies"),
                        sys::fmt_size(size),
                        self.copies_time()
                    ),
                )
            }
            (View::Scanned, Some(scan), _) => {
                let how = if scan.backend == "mft" {
                    "sizes from the disk MFT"
                } else {
                    "folders measured one by one"
                };
                (
                    "Analysis done".to_string(),
                    format!(
                        "{} on disk · {} of {} selected · {} · {how}{}",
                        sys::fmt_size(bytes),
                        sys::fmt_count(selected as u64),
                        sys::fmt_count(total as u64),
                        fmt_elapsed(scan.elapsed_ms),
                        self.copies_time()
                    ),
                )
            }
            (View::Scanned, None, _) => ("Analysis done".to_string(), String::new()),
            (View::Cleaned, _, c) => (
                cleaned_title(c.as_ref(), false).to_string(),
                c.as_ref().map_or_else(String::new, |c| sys::cleanup_status(&c.report)),
            ),
        };
        StatusView { badge, text }
    }

    fn nav_view(&self) -> Vec<NavItem> {
        [
            (Section::Projects, "projects"),
            (Section::Worktrees, "worktrees"),
            (Section::Copies, "copies"),
            (Section::Sessions, "sessions"),
        ]
        .into_iter()
        .map(|(s, id)| {
            let picked = self.stats_of(s).0;
            let bytes = self.scan.as_ref().map(|scan| match s {
                Section::Projects => scan
                    .projects
                    .iter()
                    .filter(|r| self.drive.includes(&r.root))
                    .map(|r| r.reclaimable_bytes)
                    .sum(),
                Section::Worktrees => scan
                    .worktrees
                    .iter()
                    .filter(|r| self.drive.includes(&r.root))
                    .map(worktree_bytes)
                    .sum(),
                Section::Sessions => scan
                    .archived
                    .iter()
                    .filter(|a| self.drive.includes_session(a))
                    .map(|a| a.bytes)
                    .sum(),
                Section::Copies => self
                    .copies()
                    .flat_map(|s| s.items.iter())
                    .filter(|i| self.copy_on_drive(i))
                    .filter_map(|i| i.bytes)
                    .sum(),
            });
            NavItem {
                id: id.into(),
                name: s.name().into(),
                note: (picked > 0).then(|| selected_text(s, picked)),
                bytes,
                active: self.section == s,
            }
        })
        .collect()
    }

    fn options_view(&self, admin: bool) -> Vec<OptionView> {
        let enabled = !self.busy() && self.confirm.is_none();
        let s = &self.settings;
        let mut v = vec![
            OptionView::Choice {
                id: "layout".into(),
                label: "Layout".into(),
                value: match s.layout {
                    ProjectLayout::Tree => "tree",
                    ProjectLayout::Flat => "flat",
                }
                .into(),
                choices: vec![
                    ChoiceItem { id: "tree".into(), label: "Tree".into() },
                    ChoiceItem { id: "flat".into(), label: "Flat".into() },
                ],
                enabled,
            },
            OptionView::Number {
                id: "inactiveDays".into(),
                label: "Days of inactivity".into(),
                value: s.inactive_days,
                min: 1,
                max: 365,
                enabled,
            },
            OptionView::Number {
                id: "copyShare".into(),
                label: "Copies without git: same files, at least (%)".into(),
                value: self.copy_share(),
                min: LEAST_COPY_SHARE,
                max: 100,
                enabled,
            },
            OptionView::Toggle {
                id: "embeddingGemma".into(),
                label: "Find similar working folders with EmbeddingGemma 2".into(),
                on: s.embedding_gemma,
                enabled: enabled && (!admin || s.embedding_gemma),
                hint: Some(if admin {
                    "Run Xiox without administrator rights to use the local model."
                } else {
                    "On the next analysis, compare module and declaration names locally on CPU. Suggestions are read-only."
                }.into()),
            },
            OptionView::Choice {
                id: "removeMode".into(),
                label: "Deletion".into(),
                value: match RemoveModeView::from(s.remove_mode) {
                    RemoveModeView::Recycle => "recycle",
                    RemoveModeView::Permanent => "permanent",
                }
                .into(),
                choices: vec![
                    ChoiceItem { id: "recycle".into(), label: "To the Recycle Bin (recoverable)".into() },
                    ChoiceItem { id: "permanent".into(), label: "Permanently".into() },
                ],
                enabled,
            },
            OptionView::Text {
                text: "The Recycle Bin frees no space until you empty it. “Recycle Bin” in Cleanup empties it.".into(),
                tone: Tone::Info,
                hint: None,
            },
            OptionView::Toggle { id: "scanRoots".into(), label: "Also analyze these folders".into(), on: s.scan_roots, enabled, hint: None },
            OptionView::List {
                id: "roots".into(),
                label: "Extra folders".into(),
                items: s.roots.iter().map(|r| r.display().to_string()).collect(),
                selected: self.root_sel.filter(|i| *i < s.roots.len()),
                enabled,
                add_label: "Add folder…".into(),
                remove_label: "Remove".into(),
                empty: "No folders.".into(),
            },
        ];
        if let Some(e) = &self.settings_err {
            v.push(OptionView::Text {
                text: format!("Settings not saved: {e}"),
                tone: Tone::Error,
                hint: None,
            });
        }
        v
    }

    /// The line under the title: what the boxes of the open list mean (only with an analysis).
    fn subtitle(&self) -> String {
        if self.view != View::Scanned {
            return String::new();
        }
        if self.section == Section::Copies {
            if let Some(review) = self.relations.as_ref().and_then(|r| r.semantic.as_ref()) {
                return format!("EmbeddingGemma 2 compared {} and reused {}. Similar folders are for review only. Only verified clones can be selected.",
                    plural(review.compared, "pair", "pairs"), plural(review.cached, "cached signature", "cached signatures"));
            }
        }
        match self.section {
            Section::Projects => "Checking a project selects its recommended folders and reinstallable dependencies. Expand it to adjust the selection. Choose subprojects and Caution folders separately.",
            Section::Worktrees => "Git removes whole worktrees permanently. For rows marked “Recommended folders only”, the worktree stays.",
            Section::Sessions => "",
            Section::Copies => "Other copies of your repositories: clones, and folders without git that hold the same files. Choose each clone to remove by itself; folders without git are only listed.",
        }
        .into()
    }

    /// The rows of the open list, each sub-heading with the box of the rows under it.
    pub(super) fn rows(&self) -> Vec<RowView> {
        let Some(scan) = self.scan.as_ref().filter(|_| self.view == View::Scanned) else {
            return Vec::new();
        };
        let mut rows = match self.section {
            Section::Projects => self.project_rows(scan),
            Section::Worktrees => self.worktree_rows(scan),
            Section::Sessions => self.session_rows(scan),
            Section::Copies => self.copy_rows(),
        };
        box_headers(&mut rows, self.busy());
        rows
    }

    /// The projects under the folders they sit in (a tree: [`folder_tree`]), each folder a heading with the box of the
    /// projects inside it; a project with no folder above it (a drive's root) comes first, under none. A project inside
    /// another one ([`nearest_parents`]) sits under that one, not under a heading of its own. Flat: every project is a
    /// row of the list, in the scan's order, with its own size.
    fn project_rows(&self, scan: &DevScan) -> Vec<RowView> {
        if self.settings.layout == ProjectLayout::Flat {
            let none: Vec<Vec<usize>> = vec![Vec::new(); scan.projects.len()];
            let mut rows = Vec::new();
            for (i, r) in scan
                .projects
                .iter()
                .enumerate()
                .filter(|(_, r)| self.drive.includes(&r.root))
            {
                self.push_project(&mut rows, scan, &none, i, None, r.name.clone());
            }
            return rows;
        }
        let parents = nearest_parents(&scan.projects);
        let mut inside = vec![Vec::new(); scan.projects.len()];
        for (i, up) in parents.iter().enumerate() {
            if let Some(up) = *up {
                inside[up].push(i);
            }
        }
        let (loose, tree) = folder_tree(&scan.projects, &parents, self.drive);
        let mut rows = Vec::new();
        for i in loose {
            self.push_project(
                &mut rows,
                scan,
                &inside,
                i,
                None,
                scan.projects[i].name.clone(),
            );
        }
        for folder in &tree {
            self.push_folder(&mut rows, scan, &inside, folder, None);
        }
        rows
    }

    /// A folder's heading (named after the part of its path below the folder above it: the tree says the rest), then the
    /// folders and the projects inside it.
    fn push_folder(
        &self,
        rows: &mut Vec<RowView>,
        scan: &DevScan,
        inside: &[Vec<usize>],
        folder: &Folder,
        above: Option<(&Folder, &str)>,
    ) {
        let id = format!("{FOLDER_ROW}{}", folder.path.display());
        let name = match above {
            Some((up, _)) => folder
                .path
                .components()
                .skip(up.path.components().count())
                .collect::<PathBuf>()
                .display()
                .to_string(),
            None => folder.path.display().to_string(),
        };
        rows.push(RowView {
            parent: above.map(|(_, up)| up.to_string()),
            name,
            ..blank_row(id.clone(), RowKind::Header)
        });
        for inner in &folder.folders {
            self.push_folder(rows, scan, inside, inner, Some((folder, &id)));
        }
        for &i in &folder.projects {
            self.push_project(
                rows,
                scan,
                inside,
                i,
                Some(&id),
                scan.projects[i].name.clone(),
            );
        }
    }

    /// A project's row, its folders to clean under it, then the projects inside it (`inside[i]`), each named after its
    /// path below this one. A project and its checkbox cover only its own folders in both layouts.
    fn push_project(
        &self,
        rows: &mut Vec<RowView>,
        scan: &DevScan,
        inside: &[Vec<usize>],
        i: usize,
        parent: Option<&str>,
        name: String,
    ) {
        let r = &scan.projects[i];
        let mode = self.mode_text();
        let free = status_allows(r);
        let locked = (!free).then(|| locked_why(r));
        let picked = r
            .artifacts
            .iter()
            .filter(|a| self.sel_artifacts.contains(&a.id));
        let selected = picked.clone().count();
        let selected_bytes =
            picked.fold(0u64, |sum, a| sum.saturating_add(a.size.effective_bytes()));
        let manual = r
            .artifacts
            .iter()
            .filter(|a| a.level == Level::Caution)
            .count();
        let check = if r.artifacts.len() == manual {
            Check::None
        } else {
            match tri_state(r, &self.sel_artifacts) {
                Tri::All => Check::On,
                Tri::None => Check::Off,
                Tri::Some => Check::Mixed,
            }
        };
        let date = r.last_activity_ms.map_or_else(|| "—".to_string(), fmt_date);
        let mut detail = vec![
            ("item".to_string(), r.name.clone()),
            ("folder".to_string(), r.root.display().to_string()),
            ("last use".to_string(), date.clone()),
            ("size".to_string(), sys::fmt_size(r.reclaimable_bytes)),
        ];
        let summary = format!(
            "{} · {}",
            selected_text(Section::Projects, selected),
            sys::fmt_size(selected_bytes)
        );
        detail.push(("selection".into(), summary.clone()));
        if !inside[i].is_empty() {
            detail.push((
                "subprojects".into(),
                "Choose each subproject separately.".into(),
            ));
        }
        if let Some(why) = locked
            .clone()
            .or_else(|| (!r.reason.is_empty()).then(|| r.reason.clone()))
        {
            detail.push(("why".into(), why));
        }
        let id = format!("p:{}", r.id);
        let flat = self.settings.layout == ProjectLayout::Flat;
        let context = if flat {
            Some(r.root.display().to_string())
        } else {
            (!r.reason.is_empty()).then(|| r.reason.clone())
        };
        let note = if selected > 0 {
            Some(summary)
        } else if free && manual > 0 {
            Some(format!(
                "{} to review individually",
                plural(manual, "folder", "folders")
            ))
        } else {
            None
        };
        rows.push(RowView {
            check,
            enabled: free,
            name,
            sub: match (note, context) {
                (Some(note), Some(context)) => Some(format!("{note} · {context}")),
                (note, context) => note.or(context),
            },
            cells: vec![date],
            bytes: Some(r.reclaimable_bytes),
            muted: !free,
            why: if flat { None } else { locked.clone() },
            detail,
            parent: parent.map(str::to_string),
            ..blank_row(id.clone(), RowKind::Item)
        });
        for a in &r.artifacts {
            let mut detail = vec![
                ("item".to_string(), format!("{} · {}", r.name, a.label)),
                ("folder".to_string(), a.path.display().to_string()),
                ("size".to_string(), sys::fmt_size(a.size.effective_bytes())),
                ("level".to_string(), level_word(a.level).to_string()),
                ("mode".to_string(), mode.to_string()),
            ];
            if !a.note.is_empty() {
                detail.push(("why".into(), a.note.clone()));
            }
            rows.push(RowView {
                parent: Some(id.clone()),
                check: if self.sel_artifacts.contains(&a.id) {
                    Check::On
                } else {
                    Check::Off
                },
                enabled: free,
                name: a.label.clone(),
                sub: (!a.note.is_empty()).then(|| a.note.clone()),
                level: Some(level_view(a.level)),
                bytes: Some(a.size.effective_bytes()),
                muted: !free,
                why: locked.clone(),
                detail,
                ..blank_row(format!("a:{}", a.id), RowKind::Child)
            });
        }
        for &k in &inside[i] {
            self.push_project(
                rows,
                scan,
                inside,
                k,
                Some(&id),
                path_below(&scan.projects[k].root, &r.root),
            );
        }
    }

    /// How long the search for copies added to the analysis (` · copies searched in 12 s`), once it has run.
    fn copies_time(&self) -> String {
        self.relations.as_ref().map_or_else(String::new, |r| {
            let s = (r.elapsed_ms + 500) / 1000;
            let short = if r.looked < r.projects {
                format!(" ({} of {} projects)", r.looked, r.projects)
            } else {
                String::new()
            };
            format!(" · copies searched in {s} s{short}")
        })
    }

    /// The scans of the search for copies after the last analysis.
    pub(super) fn copies(&self) -> impl Iterator<Item = &xiox_project::ProjectScan> {
        self.relations.iter().flat_map(|r| r.scans.iter())
    }

    fn similar(&self) -> impl Iterator<Item = &semantic::Similar> {
        self.relations.iter().filter_map(|r| r.semantic.as_ref()).flat_map(|r| &r.matches)
            .filter(move |m| m.history.is_none_or(|(found, sampled)| found * 100 < self.copy_share() * sampled))
    }

    /// What `Copies` lists of a scan: the repositories that are the same, and the folders without git with at least the
    /// chosen share of files in the project's history (worktrees are their own category; a name alone is nothing).
    fn copy_item(&self, item: &xiox_project::Item) -> bool {
        match item.why {
            xiox_project::Why::SameContent { sampled, found } => {
                found * 100 >= self.copy_share() * sampled
            }
            _ => item.category == xiox_project::Category::Copies,
        }
    }

    /// The share asked for, whatever the settings file holds.
    fn copy_share(&self) -> u32 {
        self.settings.copy_share.clamp(LEAST_COPY_SHARE, 100)
    }

    /// A copy `Copies` lists, on the drive shown.
    pub(super) fn copy_on_drive(&self, item: &xiox_project::Item) -> bool {
        self.copy_item(item)
            && (self.drive.0.is_none()
                || item
                    .path
                    .as_deref()
                    .is_some_and(|path| self.drive.includes(path)))
    }

    /// The copies under their project. A clone that can be removed has a box; the others say why not under their
    /// name. No heading has a box: each copy is a whole folder, chosen by itself.
    fn copy_rows(&self) -> Vec<RowView> {
        let mut rows = Vec::new();
        let mut scans: Vec<&xiox_project::ProjectScan> = self
            .copies()
            .filter(|s| s.items.iter().any(|i| self.copy_on_drive(i)))
            .collect();
        scans.sort_by_key(|s| path_key(&s.project.root));
        for scan in scans {
            let head = format!("{COPIES_ROW}{}", scan.project.root.display());
            rows.push(RowView {
                name: scan.project.name.clone(),
                sub: scan.project.origin.clone(),
                ..blank_row(head.clone(), RowKind::Header)
            });
            for item in scan.items.iter().filter(|i| self.copy_on_drive(i)) {
                let Some(path) = &item.path else { continue };
                let state = copy_state(&item.why);
                let size = item.bytes.map_or_else(|| "—".to_string(), sys::fmt_size);
                let refused = copies::copy_refusal(item);
                let check = match (&refused, self.sel_copies.contains(&item.key)) {
                    (Some(_), _) => Check::None,
                    (None, true) => Check::On,
                    (None, false) => Check::Off,
                };
                let mut detail = vec![
                    ("item".to_string(), folder_name(path)),
                    ("folder".to_string(), path.display().to_string()),
                    (
                        "project".to_string(),
                        scan.project.root.display().to_string(),
                    ),
                    ("state".to_string(), state.clone()),
                    ("size".to_string(), size.clone()),
                    ("level".to_string(), copy_level_word(item).to_string()),
                ];
                if let xiox_project::Why::SameContent { sampled, found } = item.why {
                    detail.push((
                        "compared".into(),
                        format!("{found} of {sampled} files are in the project's history"),
                    ));
                }
                if let Some(why) = &refused {
                    detail.push(("why".into(), why.clone()));
                }
                rows.push(RowView {
                    name: folder_name(path),
                    sub: Some(path.display().to_string()),
                    cells: vec![state],
                    level: Some(project_level_view(item.level)),
                    bytes: item.bytes,
                    check,
                    muted: refused.is_some(),
                    enabled: refused.is_none(),
                    why: refused,
                    detail,
                    parent: Some(head.clone()),
                    ..blank_row(format!("c:{}", item.key), RowKind::Item)
                });
            }
        }
        let head = "h:similar";
        let mut similar = self.similar().filter(|m| self.drive.includes(&m.folder)).peekable();
        if similar.peek().is_some() {
            rows.push(RowView {
                name: "Similar folders · review only".into(),
                ..blank_row(head.into(), RowKind::Header)
            });
        }
        for m in similar {
            let mut detail = vec![
                ("folder".into(), m.folder.display().to_string()),
                ("project".into(), m.project.display().to_string()),
                ("shared names".into(), m.common.join(", ")),
                ("cosine similarity".into(), format!("{:.3}", m.cosine)),
            ];
            if let Some((found, sampled)) = m.history {
                detail.push(("compared".into(), format!("{found} of {sampled} files are in the project's history")));
            }
            rows.push(RowView {
                name: folder_name(&m.folder),
                sub: Some(m.folder.display().to_string()),
                cells: vec![format!("Similar to {}", folder_name(&m.project))],
                parent: Some(head.into()),
                enabled: false,
                why: Some("Similarity alone cannot rule out unique work.".into()),
                detail,
                ..blank_row(format!("similar:{}", path_key(&m.folder)), RowKind::Item)
            });
        }
        rows
    }

    /// The worktrees under their main repository; those made by hand last, under their own heading, with no box.
    fn worktree_rows(&self, scan: &DevScan) -> Vec<RowView> {
        let repo = |r: &ProjectReport| {
            r.git
                .main_worktree
                .as_deref()
                .map_or_else(|| "—".to_string(), folder_name)
        };
        let mut managed = Vec::new();
        for (i, r) in scan
            .worktrees
            .iter()
            .enumerate()
            .filter(|(_, r)| self.drive.includes(&r.root))
        {
            let on = selectable(r);
            let nothing = nothing_to_remove(r);
            // Why the box is off: nothing to take out, or the worktree is in use / blocked.
            let blocked =
                (!on).then(|| nothing.map(str::to_string).unwrap_or_else(|| locked_why(r)));
            let whole = xiox_app::whole_worktree_repo(r).is_some();
            let bytes = worktree_bytes(r);
            let mode = if whole {
                "permanently (git)"
            } else {
                self.mode_text()
            };
            let mut detail = vec![
                ("item".to_string(), r.name.clone()),
                ("folder".to_string(), r.root.display().to_string()),
                ("size".to_string(), sys::fmt_size(bytes)),
            ];
            if on {
                detail.push(("mode".into(), mode.into()));
                if !whole {
                    for folder in xiox_app::recommended_folders(r) {
                        detail.push(("clean".into(), folder.path.display().to_string()));
                    }
                }
            }
            if let Some(why) = blocked
                .clone()
                .or_else(|| (!r.reason.is_empty()).then(|| r.reason.clone()))
            {
                detail.push(("why".into(), why));
            }
            managed.push((
                r.git.main_worktree.as_deref(),
                RowView {
                    check: if self.sel_worktrees.get(i).copied().unwrap_or(false) {
                        Check::On
                    } else {
                        Check::Off
                    },
                    enabled: on,
                    name: r.name.clone(),
                    sub: Some(if on && !whole {
                        format!("Recommended folders only · {}", r.root.display())
                    } else {
                        r.root.display().to_string()
                    }),
                    cells: vec![
                        repo(r),
                        nothing.map_or_else(|| r.reason.clone(), str::to_string),
                    ],
                    bytes: Some(bytes),
                    muted: !on,
                    why: blocked,
                    detail,
                    ..blank_row(format!("w:{}", r.id), RowKind::Item)
                },
            ));
        }
        let mut rows = under_headings(managed, REPO_ROW, |repo, n| {
            format!(
                "{} ({})",
                repo.map_or_else(|| "No main repository".to_string(), folder_name),
                plural(n, "worktree", "worktrees")
            )
        });
        let mut others = scan
            .other_worktrees
            .iter()
            .filter(|r| self.drive.includes(&r.root))
            .peekable();
        if others.peek().is_some() {
            rows.push(RowView {
                name: "Other worktrees (created by hand, not removed from here)".into(),
                ..blank_row("h:others".into(), RowKind::Header)
            });
            for r in others {
                rows.push(RowView {
                    name: r.name.clone(),
                    sub: Some(r.root.display().to_string()),
                    cells: vec![repo(r), r.reason.clone()],
                    bytes: Some(r.reclaimable_bytes),
                    muted: true,
                    detail: vec![
                        ("item".to_string(), r.name.clone()),
                        ("folder".to_string(), r.root.display().to_string()),
                        ("size".to_string(), sys::fmt_size(r.reclaimable_bytes)),
                    ],
                    ..blank_row(format!("o:{}", r.id), RowKind::Item)
                });
            }
        }
        rows
    }

    /// The archived sessions under the project they ran in; those with no project last.
    fn session_rows(&self, scan: &DevScan) -> Vec<RowView> {
        let mode = self.mode_text();
        let rows = scan
            .archived
            .iter()
            .enumerate()
            .filter(|(_, s)| self.drive.includes_session(s))
            .map(|(i, s)| {
                let free = s.blocked.is_none();
                let (bytes, size_text) = if s.file.is_some() {
                    (Some(s.bytes), None)
                } else {
                    (None, Some(session_size(s)))
                };
                let mut detail = vec![
                    ("item".to_string(), session_label(s)),
                    ("size".to_string(), session_size(s)),
                    ("mode".to_string(), mode.to_string()),
                ];
                if let Some(why) = &s.blocked {
                    detail.push(("why".into(), why.clone()));
                }
                let row = RowView {
                    check: if self.sel_sessions.get(i).copied().unwrap_or(false) {
                        Check::On
                    } else {
                        Check::Off
                    },
                    enabled: free,
                    name: session_title(s),
                    cells: vec![
                        agent_label(s.agent).to_string(),
                        s.cwd
                            .as_deref()
                            .map_or_else(|| "—".to_string(), folder_name),
                        s.updated_ms.map_or_else(|| "—".to_string(), fmt_date),
                    ],
                    bytes,
                    size_text,
                    muted: !free,
                    why: s.blocked.clone(),
                    detail,
                    ..blank_row(
                        format!("s:{}:{}", session_agent_id(s.agent), s.id),
                        RowKind::Item,
                    )
                };
                (s.cwd.as_deref(), row)
            })
            .collect();
        under_headings(rows, PROJECT_ROW, |project, n| {
            format!(
                "{} ({})",
                project.map_or_else(|| "No project".to_string(), folder_name),
                plural(n, "session", "sessions")
            )
        })
    }

    fn empty_view(&self, no_rows: bool) -> Option<EmptyView> {
        match self.view {
            View::Empty if self.busy() => Some(EmptyView {
                title: "Analyzing".into(),
                text: "The analysis can take a minute: meanwhile you can use the other sections.".into(),
            }),
            View::Empty => Some(EmptyView {
                title: "Developer cleanup".into(),
                text: "Press “Analyze”: the projects come from the Claude Code, Codex, OpenCode and Pi sessions.".into(),
            }),
            View::Scanned if no_rows => {
                let failed = self.scan.as_ref().is_some_and(|s| analysis_failed(s));
                // «None found» is said only of a search that looked everywhere.
                let cut_short = self.section == Section::Copies && self.relations.as_ref().is_some_and(|r| !r.complete);
                let text = if cut_short {
                    COPIES_CUT_SHORT
                } else if !failed && self.drive.0.is_some() {
                    "No results on this drive. Choose another drive or All drives."
                } else {
                    empty_text(self.section, failed)
                };
                Some(EmptyView { title: self.section.name().into(), text: text.into() })
            }
            _ => None,
        }
    }

    /// The warnings of the analysis on screen and of the search for copies, for the sidebar. The failure of the
    /// analysis itself is not here: it stays over the list.
    fn warnings_view(&self) -> Vec<String> {
        let Some(scan) = self.scan.as_ref().filter(|_| self.view == View::Scanned) else {
            return Vec::new();
        };
        let mut warnings = scan.warnings.clone();
        warnings.extend(
            self.relations
                .iter()
                .flat_map(|r| r.warnings.iter().cloned()),
        );
        warnings.retain(|w| w.as_str() != ANALYSIS_FAILED);
        warnings
    }

    fn notices_view(&self) -> Vec<NoticeView> {
        let warn = |text: String, more: Vec<String>| NoticeView {
            tone: Tone::Warn,
            text,
            more,
        };
        let error = |text: String| NoticeView {
            tone: Tone::Error,
            text,
            more: Vec::new(),
        };
        let mut v = Vec::new();
        if let (View::Scanned, Some(scan)) = (self.view, &self.scan) {
            if let Some(n) = &self.notice {
                v.push(warn(n.clone(), Vec::new()));
            }
            // Over the list: what answers an action, and an analysis that failed. The rest is in the sidebar.
            if analysis_failed(scan) {
                v.push(warn(format!("{ANALYSIS_FAILED} The projects and worktrees were not analyzed: press “Analyze” to try again."), Vec::new()));
            }
        }
        if self.view == View::Empty {
            if let Some(n) = &self.notice {
                v.push(warn(n.clone(), Vec::new()));
            }
            if let Some(e) = &self.error {
                v.push(error(e.clone()));
            }
        }
        v
    }

    fn actions_view(&self, selected: usize) -> Vec<ActionView> {
        let busy = self.busy();
        let unlocked = !busy && self.confirm.is_none();
        let mut v = vec![ActionView {
            id: "analyze".into(),
            label: "Analyze".into(),
            key: Some("a".into()),
            enabled: unlocked,
            primary: false,
        }];
        if busy && self.cancel.is_some() {
            let cancelling = self.cancelling();
            v.push(ActionView {
                id: "cancel".into(),
                label: if cancelling {
                    "Cancelling…"
                } else {
                    "Cancel"
                }
                .into(),
                key: Some("Esc".into()),
                enabled: !cancelling,
                primary: false,
            });
        }
        v.push(ActionView {
            id: "clean".into(),
            label: self.cleanup_label(selected),
            key: Some("Enter".into()),
            enabled: unlocked && self.can_clean(),
            primary: true,
        });
        v
    }

    fn cleanup_label(&self, selected: usize) -> String {
        if let (Section::Worktrees, Some(scan)) = (self.section, &self.scan) {
            let mut whole = 0;
            let mut folders = 0;
            for r in chosen_reports(&scan.worktrees, &self.sel_worktrees, self.drive) {
                if xiox_app::whole_worktree_repo(r).is_some() {
                    whole += 1;
                } else {
                    folders += xiox_app::recommended_folders(r).count();
                }
            }
            return worktree_button(whole, folders);
        }
        clean_button(self.section, selected)
    }

    fn dialog_view(&self) -> Option<DialogView> {
        let c = self.confirm.as_ref()?;
        let ready = confirm_ready(c);
        let folders_only = c.section == Section::Worktrees && c.sel.worktrees.is_empty();
        let mixed = !c.sel.worktrees.is_empty() && !c.sel.artifacts.is_empty();
        let target = if folders_only {
            Section::Projects
        } else {
            c.section
        };
        let title = if mixed {
            "Remove worktrees and clean folders?"
        } else {
            confirm_title(target)
        };
        let mut text = vec![confirm_text(target, shown_mode(c)).to_string()];
        if folders_only {
            text.push("The worktrees stay. Only the listed folders will be cleaned.".into());
        }
        text.extend(c.others.clone());
        if !c.shortfall.is_empty() {
            text.push(shortfall_text(&c.shortfall));
        }
        let button = |id: &str, label: String, enabled: bool, primary: bool| ButtonView {
            id: id.into(),
            label,
            enabled,
            primary,
        };
        // With a Recycle Bin too small there is one way forward: «Permanently».
        let mut buttons = if c.shortfall.is_empty() {
            vec![button("clean", confirm_button(c), ready, true)]
        } else {
            // The section's verb and its object, with the word that says it is for good: "Delete 3 sessions permanently".
            vec![button(
                "permanent",
                format!("{} permanently", confirm_button(c)),
                ready,
                true,
            )]
        };
        buttons.push(button("cancel", "Cancel".into(), true, false));
        Some(DialogView {
            id: "confirm".into(),
            title: title.into(),
            text,
            summary: c.summary.clone(),
            // Git removes a worktree for good whatever the mode says (confirm_text says so), so its button is a permanent one.
            permanent: shown_mode(c) == RemoveMode::Permanent || !c.sel.worktrees.is_empty(),
            rows: c.rows.clone(),
            warnings_title: None,
            warnings: Vec::new(),
            caution_title: (!c.cautions.is_empty()).then(|| caution_title(c.cautions.len())),
            cautions: c.cautions.clone(),
            ack: (!c.cautions.is_empty()).then_some(c.ack),
            remember: confirm_can_remember(c).then_some(c.remember),
            error: c.error.clone(),
            buttons,
        })
    }

    fn report_view(&self) -> Option<ReportView> {
        let c = self
            .cleaned
            .as_ref()
            .filter(|_| self.view == View::Cleaned && !self.busy())?;
        let r = &c.report;
        let mut notes = Vec::new();
        for e in &c.errors {
            notes.push(NoticeView {
                tone: Tone::Error,
                text: e.clone(),
                more: Vec::new(),
            });
        }
        if !c.errors.is_empty() {
            notes.push(NoticeView {
                tone: Tone::Error,
                text:
                    "That part was not touched. Press “Analyze” to analyze again before retrying."
                        .into(),
                more: Vec::new(),
            });
        }
        if c.interrupted {
            notes.push(NoticeView {
                tone: Tone::Error,
                text: "An internal error stopped the cleanup: other items may have been touched without appearing here. Press “Analyze” to see what is left."
                    .into(),
                more: Vec::new(),
            });
        }
        if r.cancelled {
            notes.push(NoticeView {
                tone: Tone::Info,
                text: "Cancelled: the items not yet started stayed where they were.".into(),
                more: Vec::new(),
            });
        }
        if c.is_empty() && c.errors.is_empty() && !c.interrupted {
            notes.push(NoticeView {
                tone: Tone::Info,
                text: "Nothing to clean.".into(),
                more: Vec::new(),
            });
        }
        let lines = |list: &[(PathBuf, String)]| -> Vec<ReportLine> {
            list.iter()
                .map(|(path, why)| ReportLine {
                    item: c.label(path),
                    why: why.clone(),
                    path: path.display().to_string(),
                })
                .collect()
        };
        Some(ReportView {
            title: cleaned_title(Some(c), false).into(),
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
            items: Vec::new(),
            can_save: !c.is_empty(),
            saved: self.saved.as_ref().map(|(text, ok)| SavedView {
                text: text.clone(),
                ok: *ok,
            }),
        })
    }

    fn footer(&self, selected: usize, bytes: u64) -> Option<String> {
        self.scan
            .as_ref()
            .filter(|_| self.view == View::Scanned)
            .map(|_| {
                format!(
                    "Selected in {}: {} · {}",
                    self.section.name(),
                    sys::fmt_size(bytes),
                    selection_text(self.section, selected)
                )
            })
    }
}

fn columns(s: Section) -> Vec<ColumnView> {
    let col = |title: &str, kind| ColumnView {
        title: title.into(),
        kind,
    };
    match s {
        Section::Projects => vec![
            col("Project · folder", ColumnKind::Name),
            col("Last use", ColumnKind::Cell),
            col("Level", ColumnKind::Level),
            col("Size", ColumnKind::Size),
        ],
        Section::Worktrees => vec![
            col("Worktree", ColumnKind::Name),
            col("Repository", ColumnKind::Cell),
            col("State", ColumnKind::Cell),
            col("Size", ColumnKind::Size),
        ],
        Section::Copies => vec![
            col("Copy", ColumnKind::Name),
            col("State", ColumnKind::Cell),
            col("Level", ColumnKind::Level),
            col("Size", ColumnKind::Size),
        ],
        Section::Sessions => vec![
            col("Title", ColumnKind::Name),
            col("Harness", ColumnKind::Cell),
            col("Project", ColumnKind::Cell),
            col("Date", ColumnKind::Cell),
            col("Size", ColumnKind::Size),
        ],
    }
}

fn level_view(l: Level) -> LevelView {
    match l {
        Level::Recommended => LevelView::Recommended,
        Level::Optional => LevelView::Optional,
        Level::Caution => LevelView::Caution,
    }
}

fn project_level_view(l: xiox_project::Level) -> LevelView {
    match l {
        xiox_project::Level::Recommended => LevelView::Recommended,
        xiox_project::Level::Optional => LevelView::Optional,
        xiox_project::Level::Caution => LevelView::Caution,
        xiox_project::Level::Danger => LevelView::Danger,
    }
}

/// The `State` column of a copy.
fn copy_state(why: &xiox_project::Why) -> String {
    match why {
        xiox_project::Why::SameContent { sampled, found } => {
            format!("{}% the same files", found * 100 / (*sampled).max(1))
        }
        xiox_project::Why::SameRepository {
            has_own_work: Some(false),
            ..
        } => "no own work".into(),
        xiox_project::Why::SameRepository {
            has_own_work: Some(true),
            ..
        } => "has own work".into(),
        xiox_project::Why::SameRepository {
            has_own_work: None, ..
        } => "not checked".into(),
        _ => String::new(),
    }
}

fn copy_level_word(item: &xiox_project::Item) -> &'static str {
    match item.level {
        xiox_project::Level::Recommended => "Recommended",
        xiox_project::Level::Optional => "Optional",
        xiox_project::Level::Caution => "Caution",
        xiox_project::Level::Danger => "Danger",
    }
}

/// The id of the sub-heading of a project in `Copies`: `h:copies:<project root>`.
pub(super) const COPIES_ROW: &str = "h:copies:";

/// The id of the sub-heading of a project in the archived sessions: `h:project:<folder>` (`none`: no project).
pub(super) const PROJECT_ROW: &str = "h:project:";
/// The id of the sub-heading of a main repository in the worktrees: `h:repo:<folder>` (`none`: not known).
pub(super) const REPO_ROW: &str = "h:repo:";
/// The id of a folder of the projects' tree: `h:folder:<folder>`.
pub(super) const FOLDER_ROW: &str = "h:folder:";

/// A folder of the projects' tree: the projects right inside it (indexes into the scan's projects) and the folders below.
#[derive(Default)]
struct Folder {
    path: PathBuf,
    /// The folder's `path_key`: a folder is one whatever the case its projects spell it in.
    key: String,
    projects: Vec<usize>,
    folders: Vec<Folder>,
}

impl Folder {
    /// The folder `path` inside this one, made when it is not there yet.
    fn inner(&mut self, path: PathBuf) -> &mut Folder {
        let key = path_key(&path);
        let at = match self.folders.iter().position(|f| f.key == key) {
            Some(at) => at,
            None => {
                self.folders.push(Folder {
                    path,
                    key,
                    ..Default::default()
                });
                self.folders.len() - 1
            }
        };
        &mut self.folders[at]
    }

    /// A folder with no project of its own and a single folder inside it is that folder: `D:\` and `Projects` are one
    /// row, `D:\Projects`.
    fn compact(mut self) -> Folder {
        self.folders = std::mem::take(&mut self.folders)
            .into_iter()
            .map(Folder::compact)
            .collect();
        match (self.projects.is_empty(), self.folders.len()) {
            (true, 1) => self.folders.remove(0),
            _ => self,
        }
    }
}

/// For each project, the project its folder is inside, the nearest one: an ancestor of its root that is another project's
/// root (compared with `path_key`, never as a prefix of the text: `app-old` is not inside `app`). A drive's root is never
/// one: a project there does not hold the whole drive.
fn nearest_parents(projects: &[ProjectReport]) -> Vec<Option<usize>> {
    let roots: HashMap<String, usize> = projects
        .iter()
        .enumerate()
        .filter(|(_, r)| r.root.parent().is_some())
        .map(|(i, r)| (path_key(&r.root), i))
        .collect();
    projects
        .iter()
        .map(|r| {
            r.root
                .ancestors()
                .skip(1)
                .find_map(|a| roots.get(&path_key(a)).copied())
        })
        .collect()
}

/// `root` as the path below `up`, an ancestor of it in any spelling (`admin-ui`, `tools\ext`); the whole path if it is not.
fn path_below(root: &Path, up: &Path) -> String {
    let key = path_key(up);
    root.ancestors()
        .find(|a| path_key(a) == key)
        .and_then(|a| root.strip_prefix(a).ok())
        .map_or_else(
            || root.display().to_string(),
            |below| below.display().to_string(),
        )
}

/// The projects as a tree of the folders they sit in, the folders in the order of their first project: the projects with
/// no folder above them, and the top folders, compacted ([`Folder::compact`]). A project inside another one (`parents`)
/// is not in it: it sits under that project.
fn folder_tree(
    projects: &[ProjectReport],
    parents: &[Option<usize>],
    drive: DriveFilter,
) -> (Vec<usize>, Vec<Folder>) {
    let mut top = Folder::default();
    for (i, r) in projects
        .iter()
        .enumerate()
        .filter(|(i, r)| parents[*i].is_none() && drive.includes(&r.root))
    {
        let mut at = &mut top;
        let mut path = PathBuf::new();
        for part in r.root.parent().into_iter().flat_map(Path::components) {
            path.push(part);
            at = at.inner(path.clone());
        }
        at.projects.push(i);
    }
    (
        top.projects,
        top.folders.into_iter().map(Folder::compact).collect(),
    )
}

/// Rows under a sub-heading per folder (a project, a repository): the folders in the order they first come, the rows
/// without one last, each row's own order kept. `heading` names a folder's sub-heading from the folder and how many
/// rows it holds; its full path is the sub-heading's second line.
fn under_headings(
    rows: Vec<(Option<&Path>, RowView)>,
    prefix: &str,
    heading: impl Fn(Option<&Path>, usize) -> String,
) -> Vec<RowView> {
    let mut groups: Vec<(Option<&Path>, Vec<RowView>)> = Vec::new();
    for (key, row) in rows {
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, inside)) => inside.push(row),
            None => groups.push((key, vec![row])),
        }
    }
    groups.sort_by_key(|(key, _)| key.is_none());
    let mut out = Vec::new();
    for (key, inside) in groups {
        let id = key.map_or_else(|| "none".to_string(), |p| p.display().to_string());
        out.push(RowView {
            name: heading(key, inside.len()),
            sub: key.map(|p| p.display().to_string()),
            ..blank_row(format!("{prefix}{id}"), RowKind::Header)
        });
        out.extend(inside);
    }
    out
}

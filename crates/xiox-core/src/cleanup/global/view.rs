use crate::notify::SectionId;
use crate::sys::{fmt_count, fmt_size, plural};
use crate::view::{
    ActionView, ButtonView, Check, ColumnKind, ColumnView, DialogView, EmptyView, LevelView,
    NoticeView, RowKind, RowView, SearchView, SectionView, StatusView, Tone,
};

use super::scan::{Group, Limits};
use super::{Global, REVIEW_PAGE_SIZE};

const TITLE: &str = "Find files on all drives";

fn action(id: &str, label: &str, key: Option<&str>, enabled: bool, primary: bool) -> ActionView {
    ActionView {
        id: id.into(),
        label: label.into(),
        key: key.map(str::to_string),
        enabled,
        primary,
    }
}

fn button(id: &str, label: &str, enabled: bool, primary: bool) -> ButtonView {
    ButtonView {
        id: id.into(),
        label: label.into(),
        enabled,
        primary,
    }
}

fn row(id: String, group: &Group, selected: bool, available: bool) -> RowView {
    let in_preview = !group.files.is_empty();
    let reason = group.kind.review_only().map(str::to_string)
        .or_else(|| (!in_preview).then(|| "Review this folder in Explorer. Selection requires a recognized file type or cache format.".into()));
    let summary = format!(
        "{} of {} files verified for removal",
        fmt_count(group.files.len() as u64),
        fmt_count(group.count),
    );
    let mut detail = vec![
        ("Folder".into(), group.folder.display().to_string()),
        ("Type".into(), group.kind.label().into()),
        ("Files".into(), summary),
    ];
    let mut lines = group
        .files
        .iter()
        .take(30)
        .map(|file| file.path.display().to_string())
        .collect::<Vec<_>>();
    if group.files.len() > lines.len() {
        detail.push((
            "Preview".into(),
            format!(
                "First {} of {} files",
                lines.len(),
                fmt_count(group.files.len() as u64)
            ),
        ));
    }
    if let Some(reason) = &reason {
        lines.push(reason.clone());
    }
    RowView {
        id,
        kind: RowKind::Item,
        parent: None,
        check: if !in_preview {
            Check::None
        } else if selected {
            Check::On
        } else {
            Check::Off
        },
        enabled: available && in_preview,
        explorable: false,
        expanded: None,
        storage_page: false,
        name: group.folder.display().to_string(),
        sub: Some(group.kind.label().into()),
        level: in_preview.then_some(LevelView::Caution),
        cells: vec![fmt_count(group.count)],
        bytes: Some(group.bytes),
        size_text: None,
        muted: !in_preview,
        why: reason,
        detail,
        lines,
    }
}

impl Global {
    pub(in crate::cleanup) fn view(&self) -> SectionView {
        let available = !self.busy() && self.ack.is_none() && self.report.is_none();
        let matched = self.matching().count();
        let rows: Vec<_> = self
            .matching()
            .take(self.visible)
            .map(|(i, group)| {
                row(
                    format!("{}{i}", self.row_prefix()),
                    group,
                    self.selected.contains(&i),
                    available,
                )
            })
            .collect();
        let num_selected = self.selected.len();
        let clean_label = if num_selected == 0 {
            "Clean selected files".into()
        } else {
            format!("Clean {}", plural(num_selected, "group", "groups"))
        };
        let actions = if self.busy() {
            vec![
                action("backGlobal", "Back to Cleanup", None, false, false),
                action("cancelGlobal", "Cancel", Some("Esc"), true, true),
            ]
        } else {
            let mut actions = vec![
                action(
                    "backGlobal",
                    "Back to Cleanup",
                    None,
                    self.ack.is_none(),
                    false,
                ),
                action(
                    "rescanGlobal",
                    "Search again",
                    Some("a"),
                    self.ack.is_none(),
                    num_selected == 0,
                ),
            ];
            if rows.len() < matched {
                actions.push(action("moreGlobal", "More results", None, available, false));
            }
            actions.push(action(
                "cleanGlobal",
                &clean_label,
                Some("Enter"),
                available && num_selected > 0,
                num_selected > 0,
            ));
            actions
        };
        let empty = (rows.is_empty() && available).then(|| EmptyView {
            title: "No matching results".into(),
            text: if self.search.is_empty() {
                "Choose Search again to look for files.".into()
            } else {
                "Clear the filter to see other results.".into()
            },
        });
        SectionView {
            section: SectionId::Cleanup,
            rev: 0,
            job: self.job_view(),
            status: StatusView {
                badge: if self.cleaning() {
                    "Cleaning"
                } else if self.busy() {
                    "Searching"
                } else {
                    "Drive search"
                }
                .into(),
                text: format!(
                    "{} · {} selected",
                    plural(matched, "match", "matches"),
                    fmt_count(num_selected as u64)
                ),
            },
            nav: Vec::new(),
            options: Vec::new(),
            title: TITLE.into(),
            subtitle: format!(
                "Showing {} of {} results",
                fmt_count(rows.len() as u64),
                fmt_count(matched as u64)
            ),
            columns: [
                ("Folder", ColumnKind::Name),
                ("Level", ColumnKind::Level),
                ("Files", ColumnKind::Count),
                ("Size", ColumnKind::Size),
            ]
            .map(|(title, kind)| ColumnView {
                title: title.into(),
                kind,
            })
            .into(),
            rows,
            bulk: false,
            empty,
            notices: self.notices(),
            warnings: Vec::new(),
            actions,
            drive: None,
            drives: Vec::new(),
            search: available.then(|| SearchView {
                placeholder: "Filter by folder or file type".into(),
                value: self.search.clone(),
            }),
            dialog: self.dialog(),
            report: self.report.clone(),
            footer: None,
        }
    }

    fn matching(&self) -> impl Iterator<Item = (usize, &Group)> {
        let query = self.search.trim().to_lowercase();
        self.scan
            .groups
            .iter()
            .enumerate()
            .filter(move |(_, group)| {
                query.is_empty()
                    || group
                        .folder
                        .to_string_lossy()
                        .to_lowercase()
                        .contains(&query)
                    || group.kind.matches(&query)
            })
    }

    fn notices(&self) -> Vec<NoticeView> {
        let mut notices = Vec::new();
        let mut push = |tone, text: String| {
            notices.push(NoticeView {
                tone,
                text,
                more: Vec::new(),
            })
        };
        if let Some(error) = &self.error {
            push(Tone::Error, error.clone());
        }
        if self.scan.cancelled {
            push(
                Tone::Warn,
                "Search cancelled. These results cover the part already checked.".into(),
            );
        }
        if self.scan.limited {
            push(Tone::Warn, format!("Up to {} files per drive are verified for removal. Other matches are still shown.", fmt_count(Limits::DEFAULT.files_per_root as u64)));
        }
        if self.scan.unreadable > 0 {
            push(
                Tone::Warn,
                format!(
                    "{} could not be read.",
                    plural(self.scan.unreadable as usize, "entry", "entries")
                ),
            );
        }
        if self.scan.unverified > 0 {
            push(
                Tone::Warn,
                format!(
                    "Xiox could not verify the identity of {}. They are excluded from removal.",
                    plural(self.scan.unverified as usize, "file", "files")
                ),
            );
        }
        notices
    }

    fn dialog(&self) -> Option<DialogView> {
        let ack = self.ack?;
        let files = self.review_files().count();
        let bytes = self
            .review_files()
            .map(|file| file.bytes)
            .fold(0u64, u64::saturating_add);
        let start = self.review_page * REVIEW_PAGE_SIZE;
        let end = (start + REVIEW_PAGE_SIZE).min(files);
        let rows = self
            .review_files()
            .skip(start)
            .take(REVIEW_PAGE_SIZE)
            .map(|file| (file.path.display().to_string(), fmt_size(file.bytes)))
            .collect();
        let label = format!("Delete {}", plural(files, "file", "files"));
        let mut buttons = vec![button("cancel", "Cancel", true, false)];
        if files > REVIEW_PAGE_SIZE {
            buttons.extend([
                button("previousGlobalFiles", "Previous files", start > 0, false),
                button("nextGlobalFiles", "Next files", end < files, false),
            ]);
        }
        buttons.push(button("confirmGlobal", &label, ack, true));
        Some(DialogView {
            id: "globalCleanup".into(),
            title: "Permanently delete the selected files?".into(),
            text: vec!["Review the files listed below. Files that changed or are open for writing will be left in place.".into()],
            summary: vec![format!("Files {}–{} of {} · {} total", fmt_count(start as u64 + 1), fmt_count(end as u64), fmt_count(files as u64), fmt_size(bytes))],
            permanent: true,
            rows,
            warnings_title: None,
            warnings: Vec::new(),
            caution_title: None,
            cautions: Vec::new(),
            ack: Some(ack),
            remember: None,
            error: None,
            buttons,
        })
    }
}

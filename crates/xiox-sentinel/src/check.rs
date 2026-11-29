//! One project's check: what its scan means against the saved baseline, by the observer's rules.

use crate::size;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use xiox_model::Alert;
use xiox_observer::{AttentionKind, Baseline, Event, Observer, Params};
use xiox_project::ProjectScan;

/// What a check tells and what to compare with next time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub name: String,
    pub baseline: Baseline,
    pub growth: Option<u64>,
    pub worktrees: Option<u64>,
}

/// Compares `scan` with `saved` (`None`: the first check, which only takes the baseline). `partial` are the keys whose
/// size is a lower bound: against a saved item it is not compared, and it is never saved. After a notice the baseline
/// moves to now, so that the next one needs as much again.
pub fn evaluate(saved: Option<&Baseline>, mut scan: ProjectScan, partial: &HashSet<String>, now_ms: i64) -> Outcome {
    let name = scan.project.name.clone();
    if let Some(saved) = saved {
        for item in &mut scan.items {
            if partial.contains(&item.key) && saved.contains_key(&item.key) {
                item.bytes = None;
            }
        }
    }
    let (observer, events) = match saved {
        Some(saved) => Observer::resume(saved, scan, Params::default(), now_ms, partial),
        None => (Observer::new_measured(scan, Params::default(), now_ms, partial), Vec::new()),
    };
    let (mut growth, mut worktrees) = (None, None);
    for event in &events {
        if let Event::Attention { kind, value, .. } = event {
            match kind {
                AttentionKind::Growth => growth = Some(*value),
                AttentionKind::Worktrees => worktrees = Some(*value),
            }
        }
    }
    let move_on = saved.is_none() || growth.is_some() || worktrees.is_some();
    let mut baseline = if move_on { observer.current_baseline() } else { observer.kept_baseline() };
    for key in partial {
        if saved.and_then(|s| s.get(key).copied().flatten()).is_none()
            && let Some(bytes) = baseline.get_mut(key)
        {
            *bytes = None;
        }
    }
    Outcome { name, baseline, growth, worktrees }
}

/// The notices of an outcome.
pub fn alerts(outcome: &Outcome, now_ms: i64) -> Vec<Alert> {
    let name = &outcome.name;
    let alert = |title: &str, text: String| Alert { at_ms: now_ms, title: title.to_string(), text };
    let grown = outcome.growth.map(|bytes| alert("Project grew", format!("{name}: {} more since the last notice.", size(bytes))));
    let trees = outcome.worktrees.map(|n| alert("New worktrees", format!("{name}: {n} new git worktrees.")));
    grown.into_iter().chain(trees).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disks::GB;
    use std::path::PathBuf;
    use xiox_model::ArtifactKind;
    use xiox_project::{Category, Item, Level, Project, SCHEMA, SearchMode, Target, Why};

    fn build(bytes: Option<u64>) -> Item {
        let path = PathBuf::from(r"D:\p\demo\target");
        Item {
            key: xiox_model::path_key(&path),
            category: Category::Builds,
            path: Some(path),
            bytes,
            level: Level::Recommended,
            risks: Vec::new(),
            identity: None,
            blocked: Vec::new(),
            why: Why::CatalogFolder { label_en: "Rust build".into() },
            target: Target::Dir { kind: ArtifactKind::Catalog },
            provenance: None,
        }
    }

    fn scan(bytes: Option<u64>) -> ProjectScan {
        ProjectScan {
            schema: SCHEMA,
            project: Project { root: PathBuf::from(r"D:\p\demo"), name: "demo".into(), is_repo: true, origin: None, worktrees: Vec::new() },
            items: vec![build(bytes)],
            branches: Vec::new(),
            notes: Vec::new(),
            history: None,
            search: SearchMode::ParentOnly,
            scanned_at_ms: 0,
            elapsed_ms: 0,
        }
    }

    fn run(saved: Option<&Baseline>, bytes: u64, partial: bool) -> Outcome {
        let partial: HashSet<String> = if partial { HashSet::from([build(None).key]) } else { HashSet::new() };
        evaluate(saved, scan(Some(bytes)), &partial, 0)
    }

    fn saved_size(outcome: &Outcome) -> Option<u64> {
        outcome.baseline.values().next().copied().flatten()
    }

    #[test]
    fn the_first_check_only_takes_the_baseline() {
        let outcome = run(None, 5 * GB, false);
        assert_eq!((outcome.growth, outcome.worktrees, saved_size(&outcome)), (None, None, Some(5 * GB)));
        assert!(alerts(&outcome, 0).is_empty());
    }

    #[test]
    fn growth_is_told_and_the_baseline_moves() {
        let before = run(None, GB, false).baseline;
        let outcome = run(Some(&before), 4 * GB, false);
        assert_eq!((outcome.growth, saved_size(&outcome)), (Some(3 * GB), Some(4 * GB)));
        assert_eq!(alerts(&outcome, 7)[0].text, "demo: 3.0 GB more since the last notice.");
    }

    #[test]
    fn little_growth_keeps_the_baseline() {
        let before = run(None, GB, false).baseline;
        let outcome = run(Some(&before), 2 * GB, false);
        assert_eq!((outcome.growth, saved_size(&outcome)), (None, Some(GB)));
    }

    #[test]
    fn a_partial_size_is_not_compared_with_a_saved_one_and_is_never_saved() {
        let before = run(None, GB, false).baseline;
        let outcome = run(Some(&before), 9 * GB, true);
        assert_eq!((outcome.growth, saved_size(&outcome)), (None, Some(GB)));
        assert_eq!(saved_size(&run(None, 9 * GB, true)), None);
    }
}

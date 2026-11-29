//! One project's check: how much more the project holds than when its baseline was taken. The figures are net: what was
//! removed counts against what appeared, so that a worktree replaced by another is no growth.

use crate::size;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use xiox_model::Alert;
use xiox_observer::{Baseline, Observer, Params};
use xiox_project::{Category, ProjectScan, key_within};

/// What a check tells and what to compare with next time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub name: String,
    pub baseline: Baseline,
    /// The worktrees that go with `baseline`.
    pub trees: u32,
    pub growth: Option<u64>,
    pub worktrees: Option<u64>,
}

/// The bytes of a baseline, an item inside another measured one counted with it.
fn total(baseline: &Baseline) -> u64 {
    baseline
        .iter()
        .filter_map(|(key, bytes)| bytes.map(|bytes| (key, bytes)))
        .filter(|(key, _)| !baseline.iter().any(|(other, size)| size.is_some() && other != *key && key_within(key, other)))
        .fold(0u64, |sum, (_, bytes)| sum.saturating_add(bytes))
}

/// Compares `scan` with `saved` (`None`: the first check, which only takes the baseline) and the worktrees it had, by the
/// thresholds of `xiox observe`. `partial` are the keys whose size is a lower bound: against a saved item it is not
/// compared, and it is never saved. After a notice the baseline moves to now, so that the next one needs as much again.
pub fn evaluate(saved: Option<&Baseline>, saved_trees: Option<u32>, mut scan: ProjectScan, partial: &HashSet<String>, now_ms: i64) -> Outcome {
    let name = scan.project.name.clone();
    let trees_now = u32::try_from(scan.items.iter().filter(|i| i.category == Category::Worktrees).count()).unwrap_or(u32::MAX);
    if let Some(saved) = saved {
        for item in &mut scan.items {
            if partial.contains(&item.key) && saved.contains_key(&item.key) {
                item.bytes = None;
            }
        }
    }
    let params = Params::default();
    let observer = match saved {
        Some(saved) => Observer::resume(saved, scan, params, now_ms, partial).0,
        None => Observer::new_measured(scan, params, now_ms, partial),
    };
    let (mut growth, mut worktrees) = (None, None);
    if let Some(saved) = saved {
        // A size first measured now fills its saved slot: it is no growth.
        let now: Baseline = observer.current_baseline().into_iter().filter(|(key, _)| saved.get(key) != Some(&None)).collect();
        let grown = total(&now).saturating_sub(total(saved));
        growth = (grown > params.grow_threshold).then_some(grown);
        let more = trees_now.saturating_sub(saved_trees.unwrap_or(trees_now)) as usize;
        worktrees = (more > params.worktree_threshold).then_some(more as u64);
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
    let trees = if move_on { trees_now } else { saved_trees.unwrap_or(trees_now) };
    Outcome { name, baseline, trees, growth, worktrees }
}

/// The notices of an outcome.
pub fn alerts(outcome: &Outcome, now_ms: i64) -> Vec<Alert> {
    let name = &outcome.name;
    let alert = |title: &str, text: String| Alert { at_ms: now_ms, title: title.to_string(), text };
    let grown = outcome.growth.map(|bytes| alert("Project grew", format!("{name}: {} more.", size(bytes))));
    let trees = outcome.worktrees.map(|n| alert("New worktrees", format!("{name}: {n} more git worktrees.")));
    grown.into_iter().chain(trees).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disks::GB;
    use std::path::PathBuf;
    use xiox_model::ArtifactKind;
    use xiox_project::{Item, Level, Project, SCHEMA, SearchMode, Target, Why};

    fn item(category: Category, name: &str, bytes: Option<u64>) -> Item {
        let path = PathBuf::from(format!(r"D:\p\demo\{name}"));
        Item {
            key: xiox_model::path_key(&path),
            category,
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

    fn build(bytes: Option<u64>) -> Item {
        item(Category::Builds, "target", bytes)
    }

    fn scan(items: Vec<Item>) -> ProjectScan {
        ProjectScan {
            schema: SCHEMA,
            project: Project { root: PathBuf::from(r"D:\p\demo"), name: "demo".into(), is_repo: true, origin: None, worktrees: Vec::new() },
            items,
            branches: Vec::new(),
            notes: Vec::new(),
            history: None,
            search: SearchMode::ParentOnly,
            scanned_at_ms: 0,
            elapsed_ms: 0,
        }
    }

    fn check(saved: Option<&Outcome>, items: Vec<Item>, partial: &[&str]) -> Outcome {
        let partial: HashSet<String> = partial.iter().map(|name| xiox_model::path_key(&PathBuf::from(format!(r"D:\p\demo\{name}")))).collect();
        evaluate(saved.map(|o| &o.baseline), saved.map(|o| o.trees), scan(items), &partial, 0)
    }

    fn saved_size(outcome: &Outcome) -> Option<u64> {
        outcome.baseline.values().next().copied().flatten()
    }

    fn trees(names: &[&str]) -> Vec<Item> {
        names.iter().map(|n| item(Category::Worktrees, n, Some(GB))).collect()
    }

    #[test]
    fn the_first_check_only_takes_the_baseline() {
        let outcome = check(None, vec![build(Some(5 * GB))], &[]);
        assert_eq!((outcome.growth, outcome.worktrees, saved_size(&outcome)), (None, None, Some(5 * GB)));
        assert!(alerts(&outcome, 0).is_empty());
    }

    #[test]
    fn growth_is_told_and_the_baseline_moves() {
        let before = check(None, vec![build(Some(GB))], &[]);
        let outcome = check(Some(&before), vec![build(Some(4 * GB))], &[]);
        assert_eq!((outcome.growth, saved_size(&outcome)), (Some(3 * GB), Some(4 * GB)));
        assert_eq!(alerts(&outcome, 7)[0].text, "demo: 3.0 GB more.");
    }

    #[test]
    fn little_growth_keeps_the_baseline() {
        let before = check(None, vec![build(Some(GB))], &[]);
        let outcome = check(Some(&before), vec![build(Some(2 * GB))], &[]);
        assert_eq!((outcome.growth, saved_size(&outcome)), (None, Some(GB)));
    }

    #[test]
    fn what_was_removed_counts_against_what_appeared() {
        let before = check(None, trees(&["wt-a", "wt-b", "wt-c", "wt-d"]), &[]);
        let rotated = check(Some(&before), trees(&["wt-e", "wt-f", "wt-g", "wt-h"]), &[]);
        assert_eq!((rotated.growth, rotated.worktrees), (None, None));
        let more = check(Some(&before), trees(&["wt-a", "wt-b", "wt-c", "wt-d", "e", "f", "g", "h"]), &[]);
        assert_eq!((more.growth, more.worktrees), (Some(4 * GB), Some(4)));
        assert_eq!(more.trees, 8);
    }

    #[test]
    fn an_item_inside_another_is_counted_once() {
        let before = check(None, vec![build(Some(GB))], &[]);
        let inside = item(Category::Builds, r"target\debug", Some(3 * GB));
        let outcome = check(Some(&before), vec![build(Some(2 * GB)), inside], &[]);
        assert_eq!(outcome.growth, None);
    }

    #[test]
    fn a_partial_size_is_not_compared_with_a_saved_one_and_is_never_saved() {
        let before = check(None, vec![build(Some(GB))], &[]);
        let outcome = check(Some(&before), vec![build(Some(9 * GB))], &["target"]);
        assert_eq!((outcome.growth, saved_size(&outcome)), (None, Some(GB)));
        assert_eq!(saved_size(&check(None, vec![build(Some(9 * GB))], &["target"])), None);
    }
}

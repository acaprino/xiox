//! A baseline saved by one process and read back by the next.

use super::fixtures::{GB, MB, build, scan, worktree};
use crate::{AttentionKind, Baseline, Event, Observer, Params};
use std::collections::HashSet;

fn attention(events: &[Event]) -> Vec<(AttentionKind, u64)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Attention { kind, value, .. } => Some((*kind, *value)),
            _ => None,
        })
        .collect()
}

fn resume(saved: &Baseline, items: Vec<xiox_project::Item>) -> (Observer, Vec<Event>) {
    Observer::resume(saved, scan(items), Params::default(), 0, &HashSet::new())
}

fn saved(items: Vec<xiox_project::Item>) -> Baseline {
    Observer::new(scan(items), Params::default(), 0).current_baseline()
}

#[test]
fn growth_since_a_saved_baseline_raises_once() {
    let before = saved(vec![build("target", Some(GB))]);
    let (observer, events) = resume(&before, vec![build("target", Some(4 * GB))]);
    assert_eq!(attention(&events), [(AttentionKind::Growth, 3 * GB)]);
    assert_eq!(observer.kept_baseline(), before, "the saved one is kept for who wants it");
}

#[test]
fn resuming_from_the_current_baseline_raises_nothing() {
    let before = saved(vec![build("target", Some(GB))]);
    let (observer, _) = resume(&before, vec![build("target", Some(4 * GB))]);
    let (_, events) = resume(&observer.current_baseline(), vec![build("target", Some(4 * GB + MB))]);
    assert!(attention(&events).is_empty(), "{events:?}");
}

#[test]
fn four_new_worktrees_raise() {
    let before = saved(vec![]);
    let (_, events) = resume(&before, (1..=4).map(|n| worktree(&format!("mukade-wt{n}"))).collect());
    assert_eq!(attention(&events), [(AttentionKind::Worktrees, 4)]);
}

#[test]
fn an_unmeasured_item_keeps_its_saved_size() {
    let before = saved(vec![build("target", Some(5 * GB))]);
    let (observer, events) = resume(&before, vec![build("target", None)]);
    assert!(attention(&events).is_empty());
    assert_eq!(observer.current_baseline(), before);
    // A size first measured later is no growth: it fills the saved slot.
    let unmeasured = saved(vec![build("target", None)]);
    let (observer, events) = resume(&unmeasured, vec![build("target", Some(6 * GB))]);
    assert!(attention(&events).is_empty(), "{events:?}");
    assert_eq!(observer.kept_baseline().values().next(), Some(&Some(6 * GB)));
}

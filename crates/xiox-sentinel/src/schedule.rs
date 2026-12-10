//! What the watcher does next: one job at a time, each kind no more often than its interval.

use crate::state::State;
use std::path::PathBuf;
use xiox_model::path_key;

const MINUTE: i64 = 60 * 1000;
pub const DISKS_EVERY: i64 = 5 * MINUTE;
pub const DISCOVER_EVERY: i64 = 60 * MINUTE;
/// Not before this after a start or a sleep: at sign-in the disk is busy and the session listing's cache cold.
pub const HEAVY_JOBS_AFTER: i64 = 5 * MINUTE;
/// Between two checks of any projects.
pub const CHECKS_APART: i64 = 5 * MINUTE;
/// Between two checks of one project.
pub const PROJECT_EVERY: i64 = 60 * MINUTE;
/// No automatic cleaning right after a start or a sleep.
pub const CLEAN_AFTER_START: i64 = 10 * MINUTE;
/// The first cleaning after it is switched on: time to look at the list again.
pub const FIRST_CLEAN_IN: i64 = 60 * MINUTE;

/// A newly enabled schedule waits for its first cleanup before using the regular interval.
pub fn clean_due(cleaned_at: i64, every_ms: i64, started_ms: i64, now_ms: i64, enabled_at_ms: Option<i64>) -> bool {
    let first_due = enabled_at_ms.map(|at| at.saturating_add(FIRST_CLEAN_IN));
    if first_due.is_some_and(|at| now_ms < at) {
        return false;
    }
    let interval_due = first_due.is_some_and(|at| at > cleaned_at)
        || (cleaned_at != 0 && due(cleaned_at, every_ms, now_ms));
    interval_due && due(started_ms, CLEAN_AFTER_START, now_ms)
}

/// A nearly full disk does not wait for the day of the schedule: while it lasts, cleaning comes once a day.
pub const LOW_SPACE_EVERY: i64 = 24 * 60 * MINUTE;

/// Why a cleaning starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Schedule,
    /// The disk of the profile is nearly full.
    LowSpace,
}

/// Whether a cleaning starts now, and why. A nearly full disk keeps the waits of the schedule (the hour after it is
/// switched on, the minutes after a start) and shortens its interval to a day. A schedule kept from before the time
/// of switching on was recorded has no hour to count from, and keeps to its days.
pub fn clean_reason(cleaned_at: i64, every_ms: i64, started_ms: i64, now_ms: i64, enabled_at_ms: Option<i64>, low_space: bool) -> Option<Reason> {
    if clean_due(cleaned_at, every_ms, started_ms, now_ms, enabled_at_ms) {
        return Some(Reason::Schedule);
    }
    let sooner = low_space && enabled_at_ms.is_some() && clean_due(cleaned_at, every_ms.min(LOW_SPACE_EVERY), started_ms, now_ms, enabled_at_ms);
    sooner.then_some(Reason::LowSpace)
}

/// The "last cleaning" to remember when cleaning is first seen switched on, so that the first one comes in an hour.
pub fn first_clean(every_ms: i64, now_ms: i64) -> i64 {
    now_ms - every_ms + FIRST_CLEAN_IN
}

#[derive(Debug, PartialEq, Eq)]
pub enum Job {
    Disks,
    Discover,
    Check(PathBuf),
}

/// Due after `every`; also when the clock went back, which would otherwise stop the watcher until it caught up.
fn due(last: i64, every: i64, now: i64) -> bool {
    now < last || now - last >= every
}

/// The next job, if one is due; `started_ms` is when this sentinel started.
pub fn next(state: &State, started_ms: i64, now_ms: i64) -> Option<Job> {
    if due(state.disks_at, DISKS_EVERY, now_ms) {
        return Some(Job::Disks);
    }
    if !due(started_ms, HEAVY_JOBS_AFTER, now_ms) {
        return None;
    }
    if due(state.discovered_at, DISCOVER_EVERY, now_ms) {
        return Some(Job::Discover);
    }
    if !due(state.checked_at, CHECKS_APART, now_ms) {
        return None;
    }
    // Never checked first, then the one checked longest ago.
    state
        .candidates
        .iter()
        .map(|path| (state.projects.get(&path_key(path)).map(|watched| watched.at), path))
        .filter(|(at, _)| at.is_none_or(|at| due(at, PROJECT_EVERY, now_ms)))
        .min_by_key(|(at, _)| *at)
        .map(|(_, path)| Job::Check(path.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Watched;

    const T: i64 = 1_000 * MINUTE;

    fn state(disks_at: i64, discovered_at: i64, checked_at: i64, projects: &[(&str, Option<i64>)]) -> State {
        let mut state = State { disks_at, discovered_at, checked_at, ..Default::default() };
        state.set_candidates(projects.iter().map(|(p, _)| PathBuf::from(p)).collect(), disks_at);
        for (path, at) in projects {
            if let Some(at) = at {
                state.projects.insert(path_key(std::path::Path::new(path)), Watched { at: *at, ..Default::default() });
            }
        }
        state
    }

    fn check(path: &str) -> Option<Job> {
        Some(Job::Check(PathBuf::from(path)))
    }

    #[test]
    fn the_disks_come_first_every_five_minutes() {
        assert_eq!(next(&State::default(), T, T), Some(Job::Disks));
        assert_eq!(next(&state(T, 0, 0, &[]), T, T + 4 * MINUTE), None);
        assert_eq!(next(&state(T, 0, 0, &[]), T, T + 5 * MINUTE), Some(Job::Disks));
    }

    #[test]
    fn discovery_waits_after_the_start_and_then_runs_hourly() {
        let fresh = state(T, 0, 0, &[]);
        assert_eq!(next(&fresh, T, T + 4 * MINUTE), None);
        assert_eq!(next(&state(T + 5 * MINUTE, 0, 0, &[]), T, T + 5 * MINUTE), Some(Job::Discover));
        assert_eq!(next(&state(T + 59 * MINUTE, T, T + 59 * MINUTE, &[]), 0, T + 59 * MINUTE), None);
        assert_eq!(next(&state(T + 60 * MINUTE, T, 0, &[]), 0, T + 60 * MINUTE), Some(Job::Discover));
    }

    #[test]
    fn checks_are_apart_and_each_project_is_checked_at_most_hourly() {
        let projects = [(r"D:\a", Some(T - 70 * MINUTE)), (r"D:\b", Some(T - 90 * MINUTE)), (r"D:\c", Some(T - 10 * MINUTE))];
        assert_eq!(next(&state(T, T, T - 5 * MINUTE, &projects), 0, T), check(r"D:\b"), "the oldest");
        assert_eq!(next(&state(T, T, T - MINUTE, &projects), 0, T), None, "too soon after the last check");
        assert_eq!(next(&state(T, T, T - 5 * MINUTE, &[(r"D:\c", Some(T - 10 * MINUTE))]), 0, T), None);
        let with_new = [(r"D:\a", Some(T - 70 * MINUTE)), (r"D:\new", None)];
        assert_eq!(next(&state(T, T, 0, &with_new), 0, T), check(r"D:\new"));
    }

    #[test]
    fn checks_wait_after_a_start_too() {
        let waiting = state(T, T - MINUTE, 0, &[(r"D:\a", None)]);
        assert_eq!(next(&waiting, T, T + 4 * MINUTE), None);
        assert_eq!(next(&state(T + 5 * MINUTE, T, 0, &[(r"D:\a", None)]), T, T + 5 * MINUTE), check(r"D:\a"));
    }

    #[test]
    fn the_first_cleaning_comes_in_an_hour_and_then_every_interval() {
        const WEEK: i64 = 7 * 24 * 60 * MINUTE;
        assert!(!clean_due(0, WEEK, 0, T, None), "not known yet");
        let seen = first_clean(WEEK, T);
        assert!(!clean_due(seen, WEEK, 0, T + FIRST_CLEAN_IN - 1, None));
        assert!(clean_due(seen, WEEK, 0, T + FIRST_CLEAN_IN, None));
        assert!(!clean_due(T, WEEK, T + WEEK, T + WEEK + MINUTE, None), "right after a start");
        assert!(clean_due(T, WEEK, T + WEEK, T + WEEK + CLEAN_AFTER_START, None));
        assert!(!clean_due(T - WEEK, WEEK, 0, T + FIRST_CLEAN_IN - 1, Some(T)), "an old cleanup doesn't bypass the new delay");
        assert!(clean_due(T - WEEK, WEEK, 0, T + FIRST_CLEAN_IN, Some(T)));
        assert!(!clean_due(T + 2 * FIRST_CLEAN_IN, WEEK, 0, T + FIRST_CLEAN_IN - 1, Some(T)), "clock rollback cannot bypass the activation delay");
        assert!(clean_due(T + FIRST_CLEAN_IN / 2, WEEK, 0, T + FIRST_CLEAN_IN, Some(T)), "a run before the activation deadline belongs to the old schedule");
        assert!(!clean_due(T + FIRST_CLEAN_IN, WEEK, 0, T + 2 * FIRST_CLEAN_IN, Some(T)), "the regular interval follows the first run");
    }

    #[test]
    fn a_nearly_full_disk_brings_the_cleaning_forward_to_once_a_day() {
        const DAY: i64 = 24 * 60 * MINUTE;
        const WEEK: i64 = 7 * DAY;
        let on = Some(T);
        let first = T + FIRST_CLEAN_IN;
        for (what, cleaned_at, now, enabled_at, low, expected) in [
            ("the schedule's own day", T, T + WEEK, on, false, Some(Reason::Schedule)),
            ("the schedule comes first when both hold", T, T + WEEK, on, true, Some(Reason::Schedule)),
            ("the hour after switching on is waited for", 0, first - 1, on, true, None),
            ("the first cleaning is the schedule's", 0, first, on, true, Some(Reason::Schedule)),
            ("a day after the last cleaning", first, first + DAY, on, true, Some(Reason::LowSpace)),
            ("not twice in a day", first, first + DAY - 1, on, true, None),
            ("a disk with room keeps to the week", first, first + DAY, on, false, None),
            ("a schedule with no time of switching on keeps to its days", first_clean(WEEK, T), first - 1, None, true, None),
        ] {
            assert_eq!(clean_reason(cleaned_at, WEEK, 0, now, enabled_at, low), expected, "{what}");
        }
        // Right after a start nothing is cleaned, low or not; and a daily schedule is not made longer.
        assert_eq!(clean_reason(first, WEEK, first + DAY, first + DAY + MINUTE, on, true), None);
        assert_eq!(clean_reason(first, DAY / 2, 0, first + DAY / 2, on, true), Some(Reason::Schedule));
    }

    #[test]
    fn a_clock_gone_back_counts_as_due() {
        assert_eq!(next(&state(T + 60 * MINUTE, 0, 0, &[]), T, T), Some(Job::Disks));
    }
}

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
    fn a_clock_gone_back_counts_as_due() {
        assert_eq!(next(&state(T + 60 * MINUTE, 0, 0, &[]), T, T), Some(Job::Disks));
    }
}

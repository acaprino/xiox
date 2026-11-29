//! The fixed disks: a notice when the free space gets low, and when what is occupied grows fast.

use crate::size;
use serde::{Deserialize, Serialize};
use xiox_model::Alert;

pub const GB: u64 = 1 << 30;
/// Free space is low below the smaller of a tenth of the disk and this.
pub const LOW_FREE_CAP: u64 = 20 * GB;
/// Told again only once the free space is this much above the threshold, so that a disk at the edge is told once.
const REARM: u64 = 2 * GB;
/// Occupied space grown by this within a day is told.
pub const GROWTH: u64 = 10 * GB;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskSample {
    pub letter: char,
    pub total: u64,
    pub free: u64,
}

/// What is remembered of one disk.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiskState {
    /// `(time, occupied bytes)` of the last day.
    pub samples: Vec<(i64, u64)>,
    /// The low free space was told; told again only after it was no longer low.
    pub low_told: bool,
}

pub fn low_threshold(total: u64) -> u64 {
    (total / 10).min(LOW_FREE_CAP)
}

/// The notices of one new sample; `low` is [`low_threshold`] of the disk.
pub fn check(state: &mut DiskState, sample: &DiskSample, low: u64, now_ms: i64) -> Vec<Alert> {
    let letter = sample.letter;
    let alert = |title: &str, text: String| Alert { at_ms: now_ms, title: title.to_string(), text };
    let mut alerts = Vec::new();
    if sample.free < low {
        if !state.low_told {
            alerts.push(alert("Disk almost full", format!("Disk {letter}: only {} free.", size(sample.free))));
        }
        state.low_told = true;
    } else if sample.free >= low.saturating_add(REARM) {
        state.low_told = false;
    }
    let used = sample.total.saturating_sub(sample.free);
    state.samples.retain(|&(at, _)| at <= now_ms && now_ms - at <= DAY_MS);
    if let Some(&(_, oldest)) = state.samples.first()
        && used.saturating_sub(oldest) >= GROWTH
    {
        alerts.push(alert("Disk filling up", format!("Disk {letter}: {} more occupied within a day.", size(used - oldest))));
        // The next notice needs as much again.
        state.samples.clear();
    }
    state.samples.push((now_ms, used));
    alerts
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 60 * 60 * 1000;

    fn sample(free: u64) -> DiskSample {
        DiskSample { letter: 'D', total: 1000 * GB, free }
    }

    fn texts(state: &mut DiskState, free: u64, at: i64) -> Vec<String> {
        let s = sample(free);
        check(state, &s, low_threshold(s.total), at).into_iter().map(|a| a.text).collect()
    }

    #[test]
    fn low_is_the_smaller_of_a_tenth_and_twenty_gigabytes() {
        assert_eq!(low_threshold(100 * GB), 10 * GB);
        assert_eq!(low_threshold(2000 * GB), 20 * GB);
    }

    #[test]
    fn low_free_space_is_told_once_until_it_recovers() {
        let mut state = DiskState::default();
        assert_eq!(texts(&mut state, 19 * GB, 0), ["Disk D: only 19.0 GB free."]);
        assert!(texts(&mut state, 18 * GB, HOUR).is_empty());
        assert!(texts(&mut state, 21 * GB, HOUR + 1).is_empty(), "just above the threshold");
        assert!(texts(&mut state, 19 * GB, HOUR + 2).is_empty(), "back below: still the same notice");
        assert!(texts(&mut state, 25 * GB, 2 * HOUR).is_empty());
        assert_eq!(texts(&mut state, 15 * GB, 3 * HOUR).len(), 1);
    }

    #[test]
    fn ten_more_gigabytes_within_a_day_are_told_and_then_ten_more_are_needed() {
        let mut state = DiskState::default();
        assert!(texts(&mut state, 500 * GB, 0).is_empty(), "the first sample tells nothing");
        assert!(texts(&mut state, 492 * GB, HOUR).is_empty());
        assert_eq!(texts(&mut state, 488 * GB, 2 * HOUR), ["Disk D: 12.0 GB more occupied within a day."]);
        assert!(texts(&mut state, 480 * GB, 3 * HOUR).is_empty());
        assert_eq!(texts(&mut state, 478 * GB, 4 * HOUR).len(), 1);
    }

    #[test]
    fn growth_spread_over_more_than_a_day_is_not_told() {
        let mut state = DiskState::default();
        assert!(texts(&mut state, 500 * GB, 0).is_empty());
        assert!(texts(&mut state, 494 * GB, 20 * HOUR).is_empty());
        assert!(texts(&mut state, 488 * GB, 40 * HOUR).is_empty());
    }
}

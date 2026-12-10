//! The watcher's thread: one job at a time, as `schedule` says, while the switch is on and it is not paused. It alone
//! writes `sentinel.json`.

use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use xiox_app::prefs::Store;
use xiox_app::tray::{STATE_FILE, WINDOW_EXE, load, load_autoclean_schedule};
use xiox_core::autoclean::Report;
use xiox_model::{Alert, path_key};
use xiox_sentinel::check::{Outcome, alerts};
use xiox_sentinel::disks::{DiskSample, check as check_disk, low_threshold};
use xiox_sentinel::jobs::run_child;
use xiox_sentinel::schedule::{Job, Reason, clean_reason, first_clean, next};
use xiox_sentinel::size;
use xiox_sentinel::state::State;

/// How often the thread looks whether a job is due.
const LOOK_EVERY: Duration = Duration::from_secs(10);
/// This long between two looks means the PC slept.
const RESUMED_AFTER_MS: i64 = 2 * 60 * 1000;
/// A child that takes longer is ended.
const CHILD_LIMIT: Duration = Duration::from_secs(10 * 60);

/// Starts the thread; `tell` gets the new notices.
pub fn start(dir: &Path, paused: Arc<AtomicBool>, tell: impl Fn(Vec<Alert>) + Send + 'static) {
    let path = dir.join(STATE_FILE);
    let window = dir.join(WINDOW_EXE);
    std::thread::spawn(move || {
        let mut started = xiox_app::now_ms();
        let mut looked = started;
        let mut state = State::load(&path);
        loop {
            std::thread::sleep(LOOK_EVERY);
            // A gap in the looks is a sleep: the heavy jobs wait again, as after a start.
            let at = xiox_app::now_ms();
            if at - looked > RESUMED_AFTER_MS {
                started = at;
            }
            looked = at;
            let settings = load(&Store::beside_exe());
            if !settings.in_tray || paused.load(Ordering::SeqCst) {
                continue;
            }
            let now = xiox_app::now_ms();
            let schedule = load_autoclean_schedule(&Store::beside_exe());
            let auto = &schedule.settings;
            let every = i64::from(auto.every_days.max(1)) * 24 * 60 * 60 * 1000;
            if !auto.enabled && state.cleaned_at != 0 {
                // Saved at once: switched on again, the first cleaning waits its hour again.
                state.cleaned_at = 0;
                let _ = state.save(&path);
            } else if auto.enabled && state.cleaned_at == 0 && schedule.enabled_at_ms.is_none() {
                state.cleaned_at = first_clean(every, now);
                let _ = state.save(&path);
            }
            // Never while a window is open: it may be analyzing or cleaning the same folders. Nor while a full-screen
            // program or a presentation has the screen: the cleaning waits for it to end.
            let clean = auto
                .enabled
                .then(|| clean_reason(state.cleaned_at, every, started, now, schedule.enabled_at_ms, profile_disk_low()))
                .flatten()
                .filter(|_| crate::win::running_pid(&window).is_none() && !crate::win::screen_taken());
            let new = if let Some(reason) = clean {
                state.cleaned_at = now;
                run_clean(now, reason)
            } else {
                let Some(job) = settings.watch.then(|| next(&state, started, now)).flatten() else { continue };
                run(&mut state, job, now)
            };
            // A long job is no sleep.
            looked = xiox_app::now_ms();
            state.push(new.iter().cloned());
            // A save that fails is tried again after the next job.
            let _ = state.save(&path);
            if !new.is_empty() {
                tell(new);
            }
        }
    });
}

/// The automatic cleaning, in a child of its own, and what it did.
fn run_clean(now: i64, reason: Reason) -> Vec<Alert> {
    let report: Option<Report> = run_child(&[OsStr::new("--clean")], "", CHILD_LIMIT).and_then(|text| serde_json::from_str(&text).ok());
    let Some(report) = report else {
        return vec![Alert { at_ms: now, title: "Automatic cleaning".into(), text: "Automatic cleaning did not finish.".into() }];
    };
    if report.files == 0 && report.failed == 0 && report.skipped.is_empty() {
        return Vec::new();
    }
    let lead = match reason {
        Reason::Schedule => "Cleaned automatically",
        Reason::LowSpace => "The disk was nearly full, so it was cleaned ahead of schedule",
    };
    let mut text = format!("{lead}: {} freed ({} files).", size(report.freed), report.files);
    if report.failed > 0 {
        text.push_str(&format!(" {} files could not be deleted.", report.failed));
    }
    if !report.skipped.is_empty() {
        text.push_str(&format!(" Left for next time: {}.", report.skipped.join(", ")));
    }
    vec![Alert { at_ms: now, title: "Automatic cleaning".into(), text }]
}

fn run(state: &mut State, job: Job, now: i64) -> Vec<Alert> {
    match job {
        Job::Disks => {
            state.disks_at = now;
            let mut new = Vec::new();
            for sample in samples() {
                let disk = state.disks.entry(sample.letter.to_string()).or_default();
                new.extend(check_disk(disk, &sample, low(sample.total), now));
            }
            new
        }
        Job::Discover => {
            state.discovered_at = now;
            let found = run_child(&[OsStr::new("--discover")], "", CHILD_LIMIT).and_then(|text| serde_json::from_str(&text).ok());
            if let Some(found) = found {
                state.set_candidates(found, now);
            }
            Vec::new()
        }
        Job::Check(path) => {
            state.checked_at = now;
            let watched = state.projects.entry(path_key(&path)).or_default();
            watched.at = now;
            let saved = serde_json::to_string(watched).unwrap_or_default();
            // A check that fails or runs out of time leaves the saved baseline as it is.
            let outcome: Option<Outcome> = run_child(&[OsStr::new("--check"), path.as_os_str()], &saved, CHILD_LIMIT)
                .and_then(|text| serde_json::from_str(&text).ok());
            match outcome {
                Some(outcome) => {
                    let new = alerts(&outcome, now);
                    watched.baseline = Some(outcome.baseline);
                    watched.trees = Some(outcome.trees);
                    new
                }
                None => Vec::new(),
            }
        }
    }
}

/// Below this much free space a disk is nearly full. Debug builds only: `XIOX_SENTINEL_LOW_FREE_GB` replaces it, to
/// see a notice without filling a disk.
fn low(total: u64) -> u64 {
    let forced = cfg!(debug_assertions).then(|| std::env::var("XIOX_SENTINEL_LOW_FREE_GB").ok()?.parse::<u64>().ok()).flatten();
    forced.map_or_else(|| low_threshold(total), |gb| gb.saturating_mul(xiox_sentinel::disks::GB))
}

/// The space free to this user on the disk that holds `folder`, and the size of that disk.
fn space(folder: &Path) -> Option<(u64, u64)> {
    let folder: Vec<u16> = folder.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: a nul-terminated path and two valid out pointers; the third is not asked.
    let ok = unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
    (ok != 0 && total > 0).then_some((free, total))
}

/// The fixed drives that answer, with their size and the space free to this user.
fn samples() -> Vec<DiskSample> {
    xiox_disktree::fixed_drives()
        .iter()
        .filter_map(|drive| space(&drive.root()).map(|(free, total)| DiskSample { letter: drive.letter, total, free }))
        .collect()
}

/// Whether the disk of the profile is nearly full: the one an automatic cleaning relieves, since it works in the
/// profile only.
fn profile_disk_low() -> bool {
    std::env::var_os("USERPROFILE")
        .filter(|profile| !profile.is_empty())
        .and_then(|profile| space(Path::new(&profile)))
        .is_some_and(|(free, total)| free < low(total))
}

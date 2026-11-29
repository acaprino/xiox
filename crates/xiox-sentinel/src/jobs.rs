//! The watcher's heavy jobs: finding the projects to watch and checking one. Each runs in a child process of the
//! sentinel (`--discover`, `--check`), so that the memory it takes goes back when it ends; on Windows the child lives in
//! a job object that ends it, and the git and mukade processes it started, with the sentinel.

use crate::check::{Outcome, evaluate};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use xiox_model::{normalize_path, path_key};
use xiox_observer::{Baseline, measure_bytes};

/// A project is watched while it was used this recently.
const USED_WITHIN_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// The caps of one folder's measure, as `xiox observe` uses, and the time a whole check may measure.
const MEASURE_MAX_ENTRIES: usize = 200_000;
const MEASURE_MAX_TIME: Duration = Duration::from_secs(10);
const MEASURE_BUDGET: Duration = Duration::from_secs(60);

/// The repository of the main working tree that holds `dir`: the nearest folder at or above it with a `.git` folder
/// that has a `HEAD`.
fn repository_of(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|a| a.join(".git").join("HEAD").is_file()).map(normalize_path)
}

/// The projects to watch among the session folders (`(folder, last activity)`) and the `extra` repositories: git
/// repositories with a session or a commit within a week. Never `home` itself, whatever repository it is.
pub fn candidates(
    sessions: &[(PathBuf, i64)],
    extra: &[PathBuf],
    home: Option<&Path>,
    last_commit: &dyn Fn(&Path) -> Option<i64>,
    now_ms: i64,
) -> Vec<PathBuf> {
    let home = home.map(path_key);
    let mut latest: BTreeMap<String, (PathBuf, i64)> = BTreeMap::new();
    let seen = sessions.iter().map(|(dir, at)| (dir, *at)).chain(extra.iter().map(|dir| (dir, i64::MIN)));
    for (dir, at) in seen {
        let Some(repo) = repository_of(dir) else { continue };
        let key = path_key(&repo);
        if home.as_deref() == Some(key.as_str()) {
            continue;
        }
        let entry = latest.entry(key).or_insert((repo, at));
        entry.1 = entry.1.max(at);
    }
    let recent = |at: i64| now_ms.saturating_sub(at) <= USED_WITHIN_MS;
    latest.into_values().filter(|(repo, at)| recent(*at) || last_commit(repo).is_some_and(recent)).map(|(repo, _)| repo).collect()
}

/// [`candidates`] of this PC: the agents' sessions, and Developers' extra folders when their search is on.
pub fn discover() -> Vec<PathBuf> {
    let (sessions, _) = xiox_app::load_sessions(Some(xiox_app::cache_dir()));
    let records: Vec<(PathBuf, i64)> =
        sessions.iter().flat_map(|p| p.loaded.items.iter().map(|r| (r.project_path.clone(), r.last_activity_ms))).collect();
    let settings = xiox_app::load_settings();
    let extra = if settings.scan_roots {
        let roots: Vec<(PathBuf, usize)> = settings.roots.iter().map(|r| (r.clone(), 3)).collect();
        xiox_project::repositories_under(&roots)
    } else {
        Vec::new()
    };
    let home = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map(PathBuf::from);
    candidates(&records, &extra, home.as_deref(), &|repo| xiox_git::last_commit_ms(repo), xiox_app::now_ms())
}

/// One check of the project at `root` against `saved`; `None` when the project cannot be analyzed (gone, say).
pub fn check_project(root: &Path, saved: Option<&Baseline>) -> Option<Outcome> {
    // No drives, no administrator, no history and no sessions: only the project and the folders beside it.
    let opts = xiox_project::Options { drives: false, measure: false, admin: false, history: false };
    let mut scan = xiox_project::analyze_project_without_sessions(root, &opts, &[]).ok()?;
    let started = Instant::now();
    let mut partial = HashSet::new();
    for item in &mut scan.items {
        if started.elapsed() >= MEASURE_BUDGET {
            break;
        }
        let Some(path) = &item.path else { continue };
        if let Some(measured) = measure_bytes(path, MEASURE_MAX_ENTRIES, MEASURE_MAX_TIME) {
            if !measured.complete {
                partial.insert(item.key.clone());
            }
            item.bytes = Some(measured.bytes);
        }
    }
    Some(evaluate(saved, scan, &partial, xiox_app::now_ms()))
}

/// A Windows job object that ends its processes, and theirs, when it is dropped or its owner ends.
#[cfg(windows)]
pub struct Job(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Job {
    pub fn new() -> Option<Job> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        // SAFETY: no attributes and no name; `limits` is a plain struct, valid when zeroed, given with its size.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return None;
            }
            let job = Job(handle);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            (set != 0).then_some(job)
        }
    }

    pub fn add(&self, child: &std::process::Child) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        // SAFETY: both handles are open.
        unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle().cast()) != 0 }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle this value owns.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// Runs this program again with `args`, `input` on its standard input, below normal priority and without a console;
/// its output when it succeeds within `limit`. Whatever it started ends with it.
#[cfg(windows)]
pub fn run_child(args: &[&std::ffi::OsStr], input: &str, limit: Duration) -> Option<String> {
    use std::io::{Read, Write};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

    let job = Job::new()?;
    let mut child = Command::new(std::env::current_exe().ok()?)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .spawn()
        .ok()?;
    if !job.add(&child) {
        let _ = child.kill();
        return None;
    }
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    // Read while waiting: a full pipe would otherwise stop the child.
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        stdout.read_to_string(&mut text).ok().map(|_| text)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(200)),
            _ => break None,
        }
    };
    // Ends the child when it ran out of time, and anything it left: the pipe then closes.
    drop(job);
    let _ = child.wait();
    let text = reader.join().ok().flatten();
    status.filter(|s| s.success()).and(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn repo(base: &Path, name: &str) -> PathBuf {
        let dir = base.join(name);
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
        normalize_path(&dir)
    }

    #[test]
    fn candidates_are_repositories_used_in_the_last_week() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let (recent, old, committed, extra, home) =
            (repo(base, "recent"), repo(base, "old"), repo(base, "committed"), repo(base, "extra"), repo(base, "home"));
        fs::create_dir_all(recent.join("src")).unwrap();
        fs::create_dir_all(base.join("plain")).unwrap();
        let now = 100 * USED_WITHIN_MS;
        let sessions = [
            (recent.join("src"), now - 1),
            (recent.clone(), now - 3 * USED_WITHIN_MS),
            (old.clone(), now - 2 * USED_WITHIN_MS),
            (committed.clone(), now - 2 * USED_WITHIN_MS),
            (home.clone(), now),
            (base.join("plain"), now),
            (base.join("gone"), now),
        ];
        let committed_key = path_key(&committed);
        let extra_key = path_key(&extra);
        let last_commit = |repo: &Path| {
            let key = path_key(repo);
            (key == committed_key || key == extra_key).then_some(now - 1)
        };
        let found = candidates(&sessions, std::slice::from_ref(&extra), Some(&home), &last_commit, now);
        let mut expected = vec![committed, extra, recent];
        expected.sort_by_key(|p| path_key(p));
        assert_eq!(found, expected);
    }

    #[cfg(windows)]
    #[test]
    fn a_dropped_job_ends_its_child() {
        use std::process::{Command, Stdio};
        let mut child = Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        let job = Job::new().unwrap();
        assert!(job.add(&child));
        drop(job);
        let started = Instant::now();
        child.wait().unwrap();
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    }
}

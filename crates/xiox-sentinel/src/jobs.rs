//! The watcher's heavy jobs: finding the projects to watch and checking one. Each runs in a child process of the
//! sentinel (`--discover`, `--check`), so that the memory it takes goes back when it ends; on Windows the child lives in
//! a job object that ends it, and the git and mukade processes it started, with the sentinel.

use crate::check::{Outcome, evaluate};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use xiox_model::{normalize_path, path_key};
use xiox_project::{Category, Item, key_within};
use xiox_observer::{Baseline, measure_bytes};

/// A project is watched while it was used this recently.
const USED_WITHIN_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// The caps of one folder's measure, as `xiox observe` uses, and the time a whole check may measure.
const MEASURE_MAX_ENTRIES: usize = 200_000;
const MEASURE_MAX_TIME: Duration = Duration::from_secs(10);
const MEASURE_BUDGET: Duration = Duration::from_secs(60);

/// The projects to watch among `repos` (what Developers would look at): git repositories with a session inside them or a
/// commit within a week. Only those git may read, and never `home` itself, whatever repository it is.
pub fn candidates(
    repos: &[PathBuf],
    sessions: &[(PathBuf, i64)],
    home: Option<&Path>,
    may_read: &dyn Fn(&Path) -> bool,
    last_commit: &dyn Fn(&Path) -> Option<i64>,
    now_ms: i64,
) -> Vec<PathBuf> {
    let home = home.map(path_key);
    let recent = |at: i64| now_ms.saturating_sub(at) <= USED_WITHIN_MS;
    let sessions: Vec<String> = sessions.iter().filter(|(_, at)| recent(*at)).map(|(dir, _)| path_key(dir)).collect();
    let mut found: BTreeMap<String, PathBuf> = BTreeMap::new();
    for repo in repos {
        let key = path_key(repo);
        if home.as_deref() == Some(key.as_str()) || !may_read(repo) {
            continue;
        }
        if sessions.iter().any(|session| key_within(session, &key)) || last_commit(repo).is_some_and(recent) {
            found.insert(key, normalize_path(repo));
        }
    }
    found.into_values().collect()
}

/// [`candidates`] of this PC, from the folders Developers looks at (`xiox_app::plan_roots`: the agents' sessions when
/// the setting is on, and the extra folders when their search is on; no drive is walked).
pub fn discover() -> Vec<PathBuf> {
    let (sessions, _) = xiox_app::load_sessions(Some(xiox_app::cache_dir()));
    let records: Vec<(PathBuf, i64)> =
        sessions.iter().flat_map(|p| p.loaded.items.iter().map(|r| (r.project_path.clone(), r.last_activity_ms))).collect();
    let home = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map(PathBuf::from);
    let plan = xiox_app::plan_roots(&xiox_app::load_settings(), &sessions, home.as_deref(), &[]);
    let (mut repos, folders): (Vec<PathBuf>, Vec<PathBuf>) = plan.roots.into_iter().partition(|r| r.join(".git").is_dir());
    let folders: Vec<(PathBuf, usize)> = folders.into_iter().map(|folder| (folder, 3)).collect();
    repos.extend(xiox_project::repositories_under(&folders));
    let may_read = |repo: &Path| xiox_project::may_read_repository(repo);
    let last_commit = |repo: &Path| xiox_git::last_commit_ms(repo);
    candidates(&repos, &records, home.as_deref(), &may_read, &last_commit, xiox_app::now_ms())
}

/// What a check measures, new items first: the build folders, and what the baseline holds no size of. The rest keeps
/// its saved size, so that a check does not walk every copy beside the project.
fn to_measure(items: &[Item], saved: Option<&Baseline>) -> Vec<usize> {
    let wanted = |item: &Item| {
        item.path.is_some()
            && (item.category == Category::Builds || saved.is_some_and(|s| s.get(&item.key).copied().flatten().is_none()))
    };
    let mut order: Vec<usize> = (0..items.len()).filter(|&i| wanted(&items[i])).collect();
    order.sort_by_key(|&i| saved.is_some_and(|s| s.contains_key(&items[i].key)));
    order
}

/// One check of the project at `root` against `saved`; `None` when the project cannot be analyzed (gone, say) or git
/// may not read it.
pub fn check_project(root: &Path, saved: Option<&Baseline>, saved_trees: Option<u32>) -> Option<Outcome> {
    if !xiox_project::may_read_repository(root) {
        return None;
    }
    // No drives, no administrator, no history and no sessions: only the project and the folders beside it.
    let opts = xiox_project::Options { drives: false, measure: false, admin: false, history: false };
    let mut scan = xiox_project::analyze_project_without_sessions(root, &opts, &[]).ok()?;
    let started = Instant::now();
    let mut partial = HashSet::new();
    for i in to_measure(&scan.items, saved) {
        if started.elapsed() >= MEASURE_BUDGET {
            break;
        }
        let item = &mut scan.items[i];
        let Some(path) = &item.path else { continue };
        if let Some(measured) = measure_bytes(path, MEASURE_MAX_ENTRIES, MEASURE_MAX_TIME) {
            if !measured.complete {
                partial.insert(item.key.clone());
            }
            item.bytes = Some(measured.bytes);
        }
    }
    Some(evaluate(saved, saved_trees, scan, &partial, xiox_app::now_ms()))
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

    #[test]
    fn candidates_are_repositories_used_in_the_last_week() {
        let repo = |name: &str| PathBuf::from(format!(r"D:\p\{name}"));
        let repos = [repo("recent"), repo("old"), repo("committed"), repo("forbidden"), repo("home")];
        let now = 100 * USED_WITHIN_MS;
        let sessions = [
            (repo(r"recent\src"), now - 1),
            (repo("old"), now - 2 * USED_WITHIN_MS),
            (repo("forbidden"), now),
            (repo("home"), now),
            (repo("recent-not-a-repository"), now),
        ];
        let may_read = |r: &Path| path_key(r) != path_key(&repo("forbidden"));
        let last_commit = |r: &Path| (path_key(r) == path_key(&repo("committed"))).then_some(now - 1);
        let found = candidates(&repos, &sessions, Some(&repo("home")), &may_read, &last_commit, now);
        assert_eq!(found, [repo("committed"), repo("recent")]);
    }

    #[test]
    fn a_check_measures_builds_and_what_has_no_saved_size_new_items_first() {
        let item = |category: Category, name: &str| {
            let path = PathBuf::from(format!(r"D:\p\demo\{name}"));
            Item {
                key: path_key(&path),
                category,
                path: Some(path),
                bytes: None,
                level: xiox_project::Level::Recommended,
                risks: Vec::new(),
                identity: None,
                blocked: Vec::new(),
                why: xiox_project::Why::NameOnly,
                target: xiox_project::Target::Dir { kind: xiox_model::ArtifactKind::Catalog },
                provenance: None,
            }
        };
        let items =
            [item(Category::Builds, "target"), item(Category::Copies, "copy"), item(Category::Copies, "new"), item(Category::Copies, "unsized")];
        let saved = Baseline::from([(items[0].key.clone(), Some(1)), (items[1].key.clone(), Some(1)), (items[3].key.clone(), None)]);
        assert_eq!(to_measure(&items, Some(&saved)), [2, 0, 3]);
        assert_eq!(to_measure(&items, None), [0], "the first check measures the builds");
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

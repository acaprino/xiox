//! After Analyze: repositories anywhere on the PC and folders without git. The optional similarity
//! search adds candidates beyond adjacent folders. Only verified clones can be ticked.
//!
//! Every repository the scan saw (or, without the disk index, the bounded walk finds) gets its identity once, at most
//! [`xiox_project::GIT_AT_ONCE`] git processes at a time, those of the projects first, within [`IDENTITIES_LIMIT`]; then the
//! folders without git are compared with the projects' histories, within [`CONTENT_LIMIT`]; then the projects, within
//! [`PROJECTS_LIMIT`]. Only the repositories of Analyze's projects are expanded into copies. Nothing here can stop Analyze:
//! an error or a panic becomes a warning.

use xiox_app::DevScan;
use super::semantic;
use xiox_model::{ProjectReport, Settings, normalize_path, path_key};
use xiox_project::{
    ProjectScan, RelationsInput, RepoIndex, analyze_relations, config_origin, content_copies, keep_once, key_within, may_read_repository,
    normalize_remote, plain_folders_beside, repositories_under,
};
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

/// How long reading the repositories may take: those of the projects and beside them come first.
pub const IDENTITIES_LIMIT: Duration = Duration::from_secs(45);
/// How long looking at the projects may take, after that (a project started is finished).
pub const PROJECTS_LIMIT: Duration = Duration::from_secs(90);
/// How long reading the folders without git may take, and how long asking the projects' histories about them.
pub const CONTENT_LIMIT: Duration = Duration::from_secs(30);
/// The warning when [`IDENTITIES_LIMIT`] was reached.
pub const STOPPED: &str = "Worktrees and copies: reading the repositories stopped after 45 s; copies far from your projects may be missing.";
/// The warning when the folders without git were not all compared.
pub const CONTENT_STOPPED: &str = "Copies without git: not every folder was compared in time; some copies may be missing.";
/// The warning when the search itself failed.
pub const FAILED: &str = "Worktrees and copies could not be looked for: internal error.";

/// What the search found: one scan per repository of Analyze's projects, each folder listed once.
#[derive(Clone, Debug, Default)]
pub struct Relations {
    pub scans: Vec<ProjectScan>,
    pub(super) semantic: Option<semantic::Review>,
    pub warnings: Vec<String>,
    /// Every repository got its identity, every folder was compared and every project was looked at in time.
    pub complete: bool,
    pub elapsed_ms: u64,
    /// The repositories of Analyze's projects, and how many of them were looked at.
    pub projects: usize,
    pub looked: usize,
}

/// The copies of the projects of `scan`. Never panics: a failure is a warning.
pub fn find_relations(scan: &DevScan, settings: &Settings, step: &dyn Fn(&str, f32)) -> Relations {
    find_cancellable(scan, settings, step, &xiox_app::Cancel::default())
}

pub(super) fn find_cancellable(scan: &DevScan, settings: &Settings, step: &dyn Fn(&str, f32), cancel: &xiox_app::Cancel) -> Relations {
    find_relations_within(scan, settings, step, IDENTITIES_LIMIT, PROJECTS_LIMIT, cancel)
}

fn find_relations_within(scan: &DevScan, settings: &Settings, step: &dyn Fn(&str, f32), identities: Duration, projects: Duration, cancel: &xiox_app::Cancel) -> Relations {
    let started = Instant::now();
    let mut found = catch_unwind(AssertUnwindSafe(|| find(scan, settings, step, identities, projects, cancel)))
        .unwrap_or_else(|_| Relations { warnings: vec![FAILED.to_string()], ..Relations::default() });
    found.elapsed_ms = started.elapsed().as_millis() as u64;
    found
}

/// The repository a folder belongs to: the nearest folder at or above it that holds a `.git` folder with a `HEAD` (a
/// main working tree). No git call.
fn repository_of(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|a| a.join(".git").join("HEAD").is_file()).map(normalize_path)
}

/// The repositories the sessions worked in, with their latest activity: only those git may read, and never the home
/// folder's own.
fn session_repositories(sessions: &[xiox_app::Preloaded], inside_only: &dyn Fn(&Path) -> bool) -> Vec<(PathBuf, i64)> {
    // A project has thousands of sessions: each folder is looked at once.
    let mut folders: HashMap<String, (&Path, i64)> = HashMap::new();
    for record in sessions.iter().flat_map(|p| p.loaded.items.iter()) {
        let entry = folders.entry(path_key(&record.project_path)).or_insert((&record.project_path, i64::MIN));
        entry.1 = entry.1.max(record.last_activity_ms);
    }
    let home = std::env::var_os("USERPROFILE").map(|v| path_key(Path::new(&v)));
    let mut repositories: HashMap<String, (PathBuf, i64)> = HashMap::new();
    for (dir, at) in folders.into_values() {
        let Some(top) = repository_of(dir) else { continue };
        let entry = repositories.entry(path_key(&top)).or_insert((top, i64::MIN));
        entry.1 = entry.1.max(at);
    }
    repositories
        .into_iter()
        .filter(|(key, (top, _))| home.as_ref() != Some(key) && inside_only(top) && may_read_repository(top))
        .map(|(_, found)| found)
        .collect()
}

fn find(scan: &DevScan, settings: &Settings, step: &dyn Fn(&str, f32), identities: Duration, projects: Duration, cancel: &xiox_app::Cancel) -> Relations {
    let only = settings.only_root.as_deref().map(path_key);
    let inside_only = |p: &Path| only.as_deref().is_none_or(|o| key_within(&path_key(p), o));

    // 1. The person's repositories, with their latest activity: those of Analyze's projects, and those a session worked
    // in. Analyze lists only projects with something to clean; the copies of the others are looked for all the same.
    // With `--only-root`, a repository above the folder is outside it: not looked at.
    let mut known: Vec<(PathBuf, i64)> = scan
        .projects
        .iter()
        .filter(|r| inside_only(&r.root))
        .filter_map(|r| repository_of(&r.root).filter(|t| inside_only(t)).map(|top| (top, last_activity(r))))
        .collect();
    if settings.session_projects {
        known.extend(session_repositories(&scan.sessions, &inside_only));
    }
    let mut activity: HashMap<String, i64> = HashMap::new();
    let mut tops: Vec<PathBuf> = Vec::new();
    for (top, at) in known {
        let key = path_key(&top);
        if !activity.contains_key(&key) {
            tops.push(top);
        }
        let latest = activity.entry(key).or_insert(i64::MIN);
        *latest = (*latest).max(at);
    }
    // The most recently used first: what runs out of time is what matters least.
    tops.sort_by_key(|t| (std::cmp::Reverse(activity.get(&path_key(t)).copied()), path_key(t)));

    // 2. The repositories to look at, those that matter first: the projects', those beside them (where each search
    // looks), then every other one the disk index knows or, without it, the bounded walk finds. The disk index of the
    // whole PC holds far more repositories than the time can read.
    if cancel.is_cancelled() { return Relations::default(); }
    let mut roots: Vec<PathBuf> = tops.clone();
    let beside: Vec<(PathBuf, usize)> = tops.iter().filter_map(|t| t.parent()).map(|p| (p.to_path_buf(), 1)).collect();
    roots.extend(repositories_under(&beside));
    let mut others: Vec<PathBuf> = scan.repo_roots.clone();
    if scan.repo_roots.is_empty() {
        step("Looking for repositories…", 0.9);
        others.extend(repositories_under(&walk_roots(settings, &tops)));
    }
    roots.extend(likely_first(&tops, others));
    roots.retain(|r| inside_only(r));

    // 3. Their identities, within the limit.
    step("Looking for worktrees and copies…", 0.92);
    if cancel.is_cancelled() { return Relations::default(); }
    let (index, index_complete) = RepoIndex::build_within(&roots, Instant::now() + identities);

    // 4. In each group that holds a project of Analyze, the most recent of those projects is the reference.
    let top_keys: HashSet<String> = tops.iter().map(|t| path_key(t)).collect();
    let mut references: HashSet<String> = HashSet::new();
    for group in index.groups() {
        let ours: Vec<usize> = group.iter().copied().filter(|&i| top_keys.contains(&path_key(&index.repos[i].root))).collect();
        if ours.is_empty() {
            continue;
        }
        let at = |p: &Path| activity.get(&path_key(p)).copied();
        references.insert(path_key(&index.repos[index.reference(&ours, &at)].root));
    }

    // 5. Compare history first, including newly discovered folders. Model results stay outside ProjectScan.
    if cancel.is_cancelled() { return Relations::default(); }
    let mut warnings = Vec::new();
    let mut extra = Vec::new();
    let model = if settings.embedding_gemma && !tops.is_empty() {
        step("Looking for working copies without Git…", 0.92);
        match catch_unwind(AssertUnwindSafe(|| semantic::discover(scan, settings, cancel))) {
            Ok(Ok((model, found, complete))) => {
                extra = found;
                if !complete { warnings.push(semantic::LIMIT.into()); }
                Some(model)
            }
            Ok(Err(message)) => { warnings.push(message.into()); None }
            Err(_) => { warnings.push(semantic::FAILED.into()); None }
        }
    } else { None };
    if cancel.is_cancelled() { return Relations::default(); }
    step("Comparing the folders without git…", 0.92);
    let (content, content_complete, folders, readable) = catch_unwind(AssertUnwindSafe(|| {
        let mut folders: Vec<PathBuf> = plain_folders_beside(&tops).into_iter().filter(|f| inside_only(f)).collect();
        let mut seen: HashSet<_> = folders.iter().map(|p| path_key(p)).collect();
        folders.extend(extra.into_iter().filter(|p| inside_only(p) && seen.insert(path_key(p))));
        let readable: Vec<PathBuf> = tops.iter().filter(|t| may_read_repository(t)).cloned().collect();
        let (content, complete) = content_copies(&folders, &readable, CONTENT_LIMIT);
        (content, complete, folders, readable)
    }))
    .unwrap_or_default();
    let semantic = model.and_then(|model| {
        if cancel.is_cancelled() { return None; }
        step("Comparing projects with EmbeddingGemma 2…", 0.92);
        let projects: Vec<_> = readable.into_iter()
            .filter(|p| index.group_of(p).is_none() || references.contains(&path_key(p))).collect();
        let result = catch_unwind(AssertUnwindSafe(|| semantic::review(&model, &projects, &folders, &content, cancel)))
            .unwrap_or(Err(semantic::FAILED));
        match result {
            Ok(review) => {
                if review.limited && !warnings.iter().any(|w| w == semantic::LIMIT) { warnings.push(semantic::LIMIT.into()); }
                if !review.cache_saved { warnings.push("EmbeddingGemma could not save its local cache.".into()); }
                Some(review)
            }
            Err(message) => { warnings.push(message.into()); None }
        }
    });

    // 6. The relations of each project's repository, a few at a time, with a time of their own: reading the
    // identities never leaves the projects with none.
    let deadline = Instant::now() + projects;
    let input = RelationsInput {
        sessions: &scan.sessions,
        sessions_failed: scan.sessions_failed,
        now_ms: xiox_app::now_ms(),
        index: Some(&index),
        content: &content,
        // The window's Worktrees list is the engine's still: nothing here would show them.
        worktrees: false,
    };
    let known_of = |top: &Path| -> Vec<PathBuf> {
        let key = path_key(top);
        index
            .group_of(top)
            .map(|g| g.iter().map(|&i| index.repos[i].root.clone()).filter(|r| path_key(r) != key).collect())
            .unwrap_or_default()
    };
    let next = AtomicUsize::new(0);
    let (tx, rx) = channel::<(usize, Result<ProjectScan, String>)>();
    let mut results: Vec<(usize, Result<ProjectScan, String>)> = Vec::new();
    std::thread::scope(|s| {
        for _ in 0..xiox_project::GIT_AT_ONCE.min(tops.len()) {
            let tx = tx.clone();
            let (next, tops, input, known_of) = (&next, &tops, &input, &known_of);
            s.spawn(move || {
                // No project is started after the deadline: what was found so far is shown, and a warning says so.
                while !cancel.is_cancelled() && Instant::now() < deadline {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(top) = tops.get(at) else { break };
                    // One project that fails does not take the others with it.
                    let result = catch_unwind(AssertUnwindSafe(|| analyze_relations(top, &known_of(top), input)))
                        .map_or_else(|_| Err("internal error".to_string()), |found| found.map_err(|e| e.to_string()));
                    if tx.send((at, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        for result in rx.iter() {
            results.push(result);
            let (done, total) = (results.len(), tops.len());
            step(&format!("Looking for worktrees and copies… {done} of {total}"), 0.92 + 0.08 * done as f32 / total as f32);
        }
    });
    results.sort_by_key(|(at, _)| *at);
    let looked = results.len();

    if !index_complete {
        warnings.push(STOPPED.to_string());
    }
    if !content_complete {
        warnings.push(CONTENT_STOPPED.to_string());
    }
    if looked < tops.len() {
        warnings.push(format!("Worktrees and copies: {} of {} projects were not looked at in time.", tops.len() - looked, tops.len()));
    }
    let mut scans: Vec<ProjectScan> = Vec::new();
    for (at, result) in results {
        match result {
            Ok(scan) => scans.push(scan),
            Err(e) => warnings.push(format!("Worktrees and copies of {}: {e}", tops[at].display())),
        }
    }

    // 7. Each folder once; with `--only-root`, nothing outside the folder (the search looks beside each repository).
    keep_once(&mut scans, &references);
    for s in &mut scans {
        s.items.retain(|i| i.path.as_ref().is_none_or(|p| inside_only(p)));
    }
    let complete = index_complete && content_complete && looked == tops.len();
    Relations { scans, semantic, warnings, complete, elapsed_ms: 0, projects: tops.len(), looked }
}

/// `others` with the likely copies first: those whose origin, as their config names it, is a project's origin or a
/// project's folder (a local clone). Reading a config costs no git call. Nothing is left out.
fn likely_first(tops: &[PathBuf], others: Vec<PathBuf>) -> Vec<PathBuf> {
    let origins: HashSet<String> = tops.iter().filter_map(|t| config_origin(t)).map(|o| normalize_remote(&o)).collect();
    let folders: HashSet<String> = tops.iter().map(|t| path_key(t)).collect();
    let (mut first, rest): (Vec<PathBuf>, Vec<PathBuf>) = others.into_iter().partition(|repo| {
        config_origin(repo).is_some_and(|o| origins.contains(&normalize_remote(&o)) || folders.contains(&path_key(Path::new(&o))))
    });
    first.extend(rest);
    first
}

fn last_activity(report: &ProjectReport) -> i64 {
    report.last_activity_ms.unwrap_or(i64::MIN)
}

/// Where the bounded walk looks when the disk index gave nothing: `--only-root`'s folder; every fixed drive and the home
/// when Analyze looks at every drive; else the extra folders and the folders that hold the projects.
fn walk_roots(settings: &Settings, tops: &[PathBuf]) -> Vec<(PathBuf, usize)> {
    if let Some(only) = &settings.only_root {
        return vec![(only.clone(), 3)];
    }
    if settings.all_drives {
        let home = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map(PathBuf::from);
        return xiox_disktree::fixed_drives().iter().map(|d| (d.root(), 3)).chain(home.map(|h| (h, 3))).collect();
    }
    settings.roots.iter().map(|r| (r.clone(), 3)).chain(tops.iter().filter_map(|t| t.parent()).map(|p| (p.to_path_buf(), 1))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiox_model::{Artifact, ArtifactKind, GitState, ProjectStatus, SizeInfo};
    use xiox_project::Category;
    use std::fs;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "core.autocrlf=false"])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("git must be installed to run these tests");
        assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn canon(p: &Path) -> PathBuf {
        normalize_path(&fs::canonicalize(p).unwrap())
    }

    /// A repository whose first commit is its own (the file is named after the folder).
    fn repo(dir: &Path) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        fs::write(dir.join(format!("{name}.txt")), &name).unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "first"]);
        canon(dir)
    }

    fn clone(src: &Path, dest: &Path) -> PathBuf {
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        git(src, &["clone", "-q", &src.to_string_lossy(), &dest.to_string_lossy()]);
        canon(dest)
    }

    fn project(root: &Path, last: i64) -> ProjectReport {
        ProjectReport {
            id: path_key(root),
            root: root.to_path_buf(),
            name: root.file_name().unwrap().to_string_lossy().into_owned(),
            ecosystems: vec![],
            agents: vec![],
            last_activity_ms: Some(last),
            last_activity_source: None,
            inactive_days: None,
            status: ProjectStatus::Inactive,
            blocked_by: vec![],
            reason: String::new(),
            artifacts: vec![Artifact {
                id: path_key(&root.join("target")),
                path: root.join("target"),
                kind: ArtifactKind::RustTarget,
                label: "Build Rust (target)".into(),
                size: SizeInfo { logical_bytes: 1, allocated_bytes: None, file_count: 1 },
                verified: true,
                class: xiox_model::Class::Build,
                level: xiox_model::Level::Recommended,
                note: String::new(),
                ambiguous: false,
                preselected: false,
            }],
            reclaimable_bytes: 1,
            preselected: false,
            is_agent_worktree: false,
            git: GitState { is_repo: true, ..GitState::default() },
        }
    }

    fn settings_walking_nothing() -> Settings {
        Settings {
            session_projects: false,
            roots: Vec::new(),
            scan_roots: false,
            inactive_days: 14,
            remove_mode: xiox_model::RemoveMode::Recycle,
            all_drives: false,
            layout: xiox_model::ProjectLayout::Tree,
            copy_share: xiox_model::DEFAULT_COPY_SHARE,
            embedding_gemma: false,
            only_root: None,
        }
    }

    /// A folder without git that holds the files `proj` had in an old version of it.
    fn old_version(proj: &Path, dir: &Path) -> PathBuf {
        for root in [proj, dir] {
            fs::create_dir_all(root.join("src")).unwrap();
            for n in 0..10 {
                fs::write(root.join("src").join(format!("{n}.txt")), format!("file number {n}\n").repeat(8)).unwrap();
            }
        }
        git(proj, &["add", "-A"]);
        git(proj, &["commit", "-q", "-m", "old version"]);
        fs::remove_dir_all(proj.join("src")).unwrap();
        git(proj, &["add", "-A"]);
        git(proj, &["commit", "-q", "-m", "rewritten"]);
        canon(dir)
    }

    fn items(rel: &Relations, cat: Category) -> Vec<PathBuf> {
        rel.scans.iter().flat_map(|s| s.items.iter()).filter(|i| i.category == cat).filter_map(|i| i.path.clone()).collect()
    }

    #[test]
    fn a_clone_of_an_analyze_project_is_a_copy_and_a_broken_git_folder_is_nothing() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let copy = clone(&proj, &base.join("elsewhere").join("copy"));
        let junk = base.join("tmp").join("junk");
        fs::create_dir_all(junk.join(".git").join("objects")).unwrap();
        let scan = DevScan { projects: vec![project(&proj, 1)], repo_roots: vec![copy.clone(), junk], ..DevScan::default() };

        let rel = find_relations(&scan, &settings_walking_nothing(), &|_, _| {});
        assert_eq!(items(&rel, Category::Copies), vec![copy]);
        assert!(rel.warnings.is_empty() && rel.complete, "{:?}", rel.warnings);
    }

    #[test]
    fn two_analyze_projects_that_are_copies_show_once_under_the_most_recent() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let proj2 = clone(&proj, &base.join("Projects").join("proj2"));
        let scan = DevScan { projects: vec![project(&proj, 2), project(&proj2, 1)], ..DevScan::default() };

        let rel = find_relations(&scan, &settings_walking_nothing(), &|_, _| {});
        let holders: Vec<PathBuf> = rel
            .scans
            .iter()
            .filter(|s| s.items.iter().any(|i| i.category == Category::Copies))
            .map(|s| s.project.root.clone())
            .collect();
        assert_eq!(holders, vec![proj]);
        assert_eq!(items(&rel, Category::Copies), vec![proj2]);
    }

    #[test]
    fn only_root_keeps_copies_outside_the_folder_out() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let copy = clone(&proj, &base.join("elsewhere").join("copy"));
        let scan = DevScan { projects: vec![project(&proj, 1)], repo_roots: vec![copy], ..DevScan::default() };
        let settings = Settings { only_root: Some(base.join("Projects")), ..settings_walking_nothing() };

        let rel = find_relations(&scan, &settings, &|_, _| {});
        assert!(items(&rel, Category::Copies).is_empty());
    }

    #[test]
    fn a_folder_is_listed_for_what_it_holds_never_for_its_name() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let tools = repo(&base.join("Projects").join("proj-tools"));
        let ads = base.join("Projects").join("proj-ads");
        fs::create_dir_all(&ads).unwrap();
        for n in 0..20 {
            fs::write(ads.join(format!("{n}.txt")), format!("campaign {n}\n").repeat(8)).unwrap();
        }
        let old = old_version(&proj, &base.join("Projects").join("another name"));
        let scan = DevScan { projects: vec![project(&proj, 1)], repo_roots: vec![tools.clone()], ..DevScan::default() };

        let rel = find_relations(&scan, &settings_walking_nothing(), &|_, _| {});
        let named = items(&rel, Category::Named);
        assert!(!named.contains(&tools) && !items(&rel, Category::Copies).contains(&tools), "{:?}", rel.scans);
        assert_eq!(named, vec![old], "{:?}", rel.warnings);
        assert!(rel.complete && rel.warnings.is_empty(), "{:?}", rel.warnings);
    }

    #[test]
    fn when_the_project_is_only_root_nothing_beside_it_is_listed() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let sibling = clone(&proj, &base.join("Projects").join("proj-clone"));
        fs::create_dir_all(base.join("Projects").join("proj-old")).unwrap();
        let scan = DevScan { projects: vec![project(&proj, 1)], repo_roots: vec![sibling], ..DevScan::default() };
        let settings = Settings { only_root: Some(proj.clone()), ..settings_walking_nothing() };

        let rel = find_relations(&scan, &settings, &|_, _| {});
        assert!(rel.scans.iter().all(|s| s.items.is_empty()), "{:?}", rel.scans);
    }

    #[test]
    fn a_project_whose_repository_is_above_only_root_is_not_looked_at() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let checkout = repo(&base.join("Projects").join("checkout"));
        let demo = checkout.join("fixtures").join("demo");
        fs::create_dir_all(&demo).unwrap();
        fs::create_dir_all(base.join("Projects").join("checkout-old")).unwrap();
        let scan = DevScan { projects: vec![project(&demo, 1)], ..DevScan::default() };
        let settings = Settings { only_root: Some(demo), ..settings_walking_nothing() };

        let rel = find_relations(&scan, &settings, &|_, _| {});
        assert!(rel.scans.is_empty(), "{:?}", rel.scans);
    }

    #[test]
    fn a_linked_worktree_of_another_clone_beside_the_project_is_not_a_copy() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let far = clone(&proj, &base.join("elsewhere").join("far"));
        let wt = base.join("Projects").join("proj-wt9");
        git(&far, &["worktree", "add", "-q", "-b", "x", &wt.to_string_lossy()]);
        let scan = DevScan { projects: vec![project(&proj, 1)], repo_roots: vec![far.clone()], ..DevScan::default() };

        let rel = find_relations(&scan, &settings_walking_nothing(), &|_, _| {});
        assert!(!items(&rel, Category::Copies).contains(&canon(&wt)), "{:?}", rel.scans);
        assert!(!items(&rel, Category::Named).contains(&canon(&wt)), "{:?}", rel.scans);
        assert_eq!(items(&rel, Category::Copies), vec![far], "the clone itself is a copy");
    }

    #[test]
    fn past_the_limit_nothing_more_is_looked_at_and_a_warning_says_so() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let scan = DevScan { projects: vec![project(&proj, 1)], ..DevScan::default() };

        let rel = find_relations_within(&scan, &settings_walking_nothing(), &|_, _| {}, Duration::ZERO, Duration::ZERO, &xiox_app::Cancel::default());
        assert!(!rel.complete && rel.scans.is_empty());
        assert_eq!((rel.projects, rel.looked), (1, 0));
        assert_eq!(rel.warnings, [STOPPED, "Worktrees and copies: 1 of 1 projects were not looked at in time."]);
    }

    #[test]
    fn repositories_not_read_in_time_never_leave_the_projects_unlooked() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let old = old_version(&proj, &base.join("Projects").join("proj-work-0.3.5"));
        let scan = DevScan { projects: vec![project(&proj, 1)], ..DevScan::default() };

        // No time at all for the identities, as when the disk index holds more repositories than can be read.
        let rel = find_relations_within(&scan, &settings_walking_nothing(), &|_, _| {}, Duration::ZERO, PROJECTS_LIMIT, &xiox_app::Cancel::default());
        assert_eq!(items(&rel, Category::Named), vec![old], "{:?}", rel.warnings);
        assert_eq!((rel.projects, rel.looked), (1, 1));
        assert!(!rel.complete);
    }

    #[test]
    fn a_repository_with_nothing_to_clean_is_searched_when_a_session_worked_in_it() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let old = old_version(&proj, &base.join("Projects").join("proj-work-0.3.5"));
        fs::create_dir_all(proj.join("src")).unwrap();
        let record = xiox_model::SessionRecord {
            agent: xiox_model::Agent::Claude,
            session_id: Some("s1".into()),
            project_path: proj.join("src"),
            last_activity_ms: 1,
            archived: false,
            live: false,
        };
        let sessions = vec![xiox_app::Preloaded {
            agent: xiox_model::Agent::Claude,
            loaded: xiox_model::Loaded { items: vec![record], warnings: Vec::new() },
            worktrees: Vec::new(),
        }];
        // No project of Analyze's: it found nothing to clean there.
        let scan = DevScan { sessions, ..DevScan::default() };
        let settings = Settings { session_projects: true, ..settings_walking_nothing() };

        let rel = find_relations(&scan, &settings, &|_, _| {});
        assert_eq!(items(&rel, Category::Named), vec![old], "{:?}", rel.warnings);
        let off = find_relations(&scan, &settings_walking_nothing(), &|_, _| {});
        assert!(off.scans.is_empty(), "session projects switched off");
    }

    #[test]
    fn clones_of_a_project_far_away_are_read_before_other_repositories() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        git(&proj, &["remote", "add", "origin", "https://github.com/a/proj.git"]);
        let unrelated = repo(&base.join("x").join("unrelated"));
        let same_origin = repo(&base.join("y").join("elsewhere"));
        git(&same_origin, &["remote", "add", "origin", "https://github.com/a/proj"]);
        let local_clone = clone(&proj, &base.join("z").join("local"));

        let ordered = likely_first(std::slice::from_ref(&proj), vec![unrelated.clone(), same_origin.clone(), local_clone.clone()]);
        assert_eq!(ordered, [same_origin, local_clone, unrelated]);
    }

    #[test]
    fn the_progress_counts_the_projects() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let scan = DevScan { projects: vec![project(&proj, 1)], ..DevScan::default() };
        let steps = std::cell::RefCell::new(Vec::new());

        find_relations(&scan, &settings_walking_nothing(), &|t, _| steps.borrow_mut().push(t.to_string()));
        assert_eq!(steps.borrow().last().map(String::as_str), Some("Looking for worktrees and copies… 1 of 1"));
    }

    /// Moves the modified date of `dir` three days back: the folder is no longer recent activity (as `xiox-cli`'s tests).
    fn age(dir: &Path) {
        let mut open = std::fs::OpenOptions::new();
        open.write(true);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut open, 0x0200_0000); // FILE_FLAG_BACKUP_SEMANTICS
        let three_days_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 24 * 60 * 60);
        open.open(dir).unwrap().set_times(fs::FileTimes::new().set_modified(three_days_ago)).unwrap();
    }

    /// Copies in the window, end to end on real repositories: a clone is ticked, the engine chooses it as
    /// `xiox clean --include` does, every copy is a warning to read, and its removal (a dry run: nothing is touched)
    /// checks it again and would remove it. A clone changed in the last day has no box and says why.
    #[test]
    fn a_ticked_clone_is_chosen_by_the_engine_and_its_removal_checks_it_again() {
        use crate::dev::{DevState, Section, COPY_CAUTION};
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let copy = clone(&proj, &base.join("elsewhere").join("copy"));
        let fresh = clone(&proj, &base.join("elsewhere").join("fresh"));
        age(&copy);
        let scan = DevScan {
            projects: vec![project(&proj, 1)],
            repo_roots: vec![copy.clone(), fresh.clone()],
            scanned_at_ms: xiox_app::now_ms(),
            ..DevScan::default()
        };
        let rel = find_relations(&scan, &settings_walking_nothing(), &|_, _| {});
        let mut st = DevState::with_settings(settings_walking_nothing(), Section::Projects);
        st.set_scan(scan);
        st.persist = false;
        st.relations = Some(std::sync::Arc::new(rel));
        st.select_category(crate::view::DevCategory::Copies).unwrap();

        let refused = st.toggle(&format!("c:{}", path_key(&fresh))).unwrap_err();
        assert!(refused.starts_with("used or changed in the last 24 hours"), "{refused}");
        st.toggle(&format!("c:{}", path_key(&copy))).unwrap();
        st.open_copies_confirm(xiox_app::now_ms(), |_| None);
        let c = st.confirm.as_ref().expect("the confirmation opens");
        assert_eq!(c.error, None);
        assert_eq!(c.cautions.iter().map(|(_, why)| why.as_str()).collect::<Vec<_>>(), [COPY_CAUTION]);
        let [(chosen_scan, chosen)] = c.copies.as_slice() else { panic!("one project: {:?}", c.copies.len()) };
        assert_eq!(chosen.keys, [path_key(&copy)]);

        let done = xiox_project::clean_without_sessions(chosen_scan, chosen, xiox_model::RemoveMode::Recycle, true, &[]);
        assert!(
            matches!(done.items.as_slice(), [item] if matches!(item.outcome, xiox_project::Outcome::Removed { .. })),
            "{done:?}"
        );
        assert!(copy.join("proj.txt").exists(), "a dry run touches nothing");
    }
}

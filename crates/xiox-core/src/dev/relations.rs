//! After Analyze: the copies and the folders named after its projects, anywhere on the PC (look only, plan 2a).
//!
//! Every repository the scan saw (or, without the disk index, the bounded walk finds) gets its identity once, at most
//! [`xiox_project::GIT_AT_ONCE`] git processes at a time and within [`SEARCH_LIMIT`]; only the repositories of
//! Analyze's projects are expanded into copies and named folders. Nothing here can stop Analyze: an error or a panic
//! becomes a warning.

use xiox_app::DevScan;
use xiox_model::{ProjectReport, Settings, normalize_path, path_key};
use xiox_project::{ProjectScan, RelationsInput, RepoIndex, analyze_relations, keep_once, key_within, repositories_under};
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// How long the identities of the PC's repositories may take.
pub const SEARCH_LIMIT: Duration = Duration::from_secs(60);
/// The warning when [`SEARCH_LIMIT`] was reached.
pub const STOPPED: &str = "Worktrees and copies: the search stopped after 60 s; some copies may be missing.";
/// The warning when the search itself failed.
pub const FAILED: &str = "Worktrees and copies could not be looked for: internal error.";

/// What the search found: one scan per repository of Analyze's projects, each folder listed once.
#[derive(Clone, Debug, Default)]
pub struct Relations {
    pub scans: Vec<ProjectScan>,
    pub warnings: Vec<String>,
    /// Every repository got its identity before [`SEARCH_LIMIT`].
    pub complete: bool,
    pub elapsed_ms: u64,
}

/// The copies and named folders of the projects of `scan`. Never panics: a failure is a warning.
pub fn find_relations(scan: &DevScan, settings: &Settings, step: &dyn Fn(&str, f32)) -> Relations {
    let started = Instant::now();
    let mut found = catch_unwind(AssertUnwindSafe(|| find(scan, settings, step)))
        .unwrap_or_else(|_| Relations { warnings: vec![FAILED.to_string()], ..Relations::default() });
    found.elapsed_ms = started.elapsed().as_millis() as u64;
    found
}

/// The repository a project belongs to: the nearest folder at or above its root that holds a `.git` folder (a main
/// working tree). No git call.
fn repository_of(root: &Path) -> Option<PathBuf> {
    root.ancestors().find(|a| a.join(".git").is_dir()).map(normalize_path)
}

fn find(scan: &DevScan, settings: &Settings, step: &dyn Fn(&str, f32)) -> Relations {
    let only = settings.only_root.as_deref().map(path_key);
    let inside_only = |p: &Path| only.as_deref().is_none_or(|o| key_within(&path_key(p), o));

    // 1. The repositories of Analyze's projects, with the most recent activity of the projects in each.
    let mut activity: HashMap<String, i64> = HashMap::new();
    let mut tops: Vec<PathBuf> = Vec::new();
    for report in scan.projects.iter().filter(|r| inside_only(&r.root)) {
        let Some(top) = repository_of(&report.root) else { continue };
        let key = path_key(&top);
        if !activity.contains_key(&key) {
            tops.push(top);
        }
        let at = activity.entry(key).or_insert(i64::MIN);
        *at = (*at).max(last_activity(report));
    }
    tops.sort_by_key(|t| path_key(t));

    // 2. The repositories to look at: the disk index's, the projects', or the bounded walk's.
    let mut roots: Vec<PathBuf> = scan.repo_roots.clone();
    roots.extend(tops.iter().cloned());
    if scan.repo_roots.is_empty() {
        step("Looking for repositories…", 0.9);
        roots.extend(repositories_under(&walk_roots(settings, &tops)));
    }
    roots.retain(|r| inside_only(r));

    // 3. Their identities, within the limit.
    step("Looking for worktrees and copies…", 0.92);
    let (index, complete) = RepoIndex::build_within(&roots, Instant::now() + SEARCH_LIMIT);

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

    // 5. The relations of each project's repository, a few at a time.
    let input = RelationsInput {
        sessions: &scan.sessions,
        sessions_failed: scan.sessions_failed,
        now_ms: xiox_app::now_ms(),
        index: Some(&index),
    };
    let known_of = |top: &Path| -> Vec<PathBuf> {
        let key = path_key(top);
        index
            .group_of(top)
            .map(|g| g.iter().map(|&i| index.repos[i].root.clone()).filter(|r| path_key(r) != key).collect())
            .unwrap_or_default()
    };
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, Result<ProjectScan, String>)>> = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..xiox_project::GIT_AT_ONCE.min(tops.len().max(1)) {
            s.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(top) = tops.get(at) else { break };
                    let result = analyze_relations(top, &known_of(top), &input).map_err(|e| e.to_string());
                    results.lock().unwrap_or_else(|e| e.into_inner()).push((at, result));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    results.sort_by_key(|(at, _)| *at);

    let mut warnings = Vec::new();
    if !complete {
        warnings.push(STOPPED.to_string());
    }
    let mut scans: Vec<ProjectScan> = Vec::new();
    for (at, result) in results {
        match result {
            Ok(scan) => scans.push(scan),
            Err(e) => warnings.push(format!("Worktrees and copies of {}: {e}", tops[at].display())),
        }
    }

    // 6. Each folder once; a named folder that is a repository is another project, not one of these.
    keep_once(&mut scans, &references);
    for s in &mut scans {
        s.items.retain(|i| i.category != xiox_project::Category::Named || !i.path.as_ref().is_some_and(|p| p.join(".git").exists()));
    }
    Relations { scans, warnings, complete, elapsed_ms: 0 }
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
            only_root: None,
        }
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
    fn a_named_folder_that_is_a_repository_is_not_listed() {
        let t = tempfile::tempdir().unwrap();
        let base = canon(t.path());
        let proj = repo(&base.join("Projects").join("proj"));
        let tools = repo(&base.join("Projects").join("proj-tools"));
        let old = base.join("Projects").join("proj-old");
        fs::create_dir_all(&old).unwrap();
        let scan = DevScan { projects: vec![project(&proj, 1)], repo_roots: vec![tools.clone()], ..DevScan::default() };

        let rel = find_relations(&scan, &settings_walking_nothing(), &|_, _| {});
        let named = items(&rel, Category::Named);
        assert!(!named.contains(&tools) && !items(&rel, Category::Copies).contains(&tools), "{:?}", rel.scans);
        assert_eq!(named, vec![canon(&old)], "a plain folder named after the project is listed");
    }
}

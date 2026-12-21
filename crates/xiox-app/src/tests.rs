use super::*;
use xiox_model::{
    Artifact, ArtifactKind, Class, GitState, IndexedDir, ItemOutcome, ItemResult, Level, PlanAction, PlanItem,
    ProjectCandidate, ProjectStatus, Remover, SizeInfo,
};
use std::path::Path;
use std::sync::Mutex;

fn report(root: &str, agent_worktree: bool, linked: bool) -> ProjectReport {
    let root = PathBuf::from(root);
    ProjectReport {
        id: path_key(&root),
        name: root.file_name().unwrap().to_string_lossy().into_owned(),
        ecosystems: vec!["rust".into()],
        agents: vec![],
        last_activity_ms: None,
        last_activity_source: None,
        inactive_days: Some(100),
        status: ProjectStatus::Inactive,
        blocked_by: vec![],
        reason: "Inactive for 100 days".into(),
        artifacts: vec![Artifact {
            id: path_key(&root.join("target")),
            path: root.join("target"),
            kind: ArtifactKind::RustTarget,
            label: "Build Rust (target)".into(),
            size: SizeInfo { logical_bytes: 10 << 20, allocated_bytes: None, file_count: 3 },
            verified: true,
            class: Class::Build,
            level: Level::Recommended,
            note: String::new(),
            ambiguous: false,
            preselected: true,
        }],
        reclaimable_bytes: 10 << 20,
        preselected: true,
        is_agent_worktree: agent_worktree,
        git: GitState { is_repo: true, is_linked_worktree: linked, ..Default::default() },
        root,
    }
}

fn item(path: &Path, kind: ArtifactKind) -> PlanItem {
    PlanItem {
        path: path.to_path_buf(),
        kind,
        action: PlanAction::RemoveDir,
        expected_bytes: 1,
        project_id: String::new(),
        reason: String::new(),
    }
}

/// A plan item as a caller would send it for `project` (by root).
fn item_for(project: &Path, path: &Path, kind: ArtifactKind, action: PlanAction) -> PlanItem {
    PlanItem { action, project_id: path_key(project), ..item(path, kind) }
}

/// An agent worktree the engine plans as a whole (`GitWorktreeRemove { repo }`): inactive,
/// known clean, with a main worktree other than itself.
fn whole_worktree(root: &str, repo: &str) -> ProjectReport {
    let mut r = report(root, true, true);
    r.git.dirty = Some(false);
    r.git.main_worktree = Some(PathBuf::from(repo));
    r
}

fn plan_of(items: Vec<PlanItem>) -> CleanPlan {
    CleanPlan { id: "t".into(), mode: RemoveMode::Permanent, items, expected_bytes: 0 }
}

// ───────────────────────────── execute_plan allow-list ─────────────────────────────

#[test]
fn execute_plan_refuses_paths_not_in_the_last_scan() {
    let scan = DevScan {
        projects: vec![report(r"C:\xiox-app-test-missing\proj", false, false)],
        worktrees: vec![report(r"C:\xiox-app-test-missing\wt", true, true)],
        other_worktrees: vec![report(r"C:\xiox-app-test-missing\other", false, true)],
        scanned_at_ms: now_ms(),
        ..Default::default()
    };
    let refused = [
        // Never seen by the scan.
        item(Path::new(r"C:\xiox-app-test-missing\elsewhere\target"), ArtifactKind::RustTarget),
        // The root of an ordinary project: only its artifacts are ever removed.
        item(Path::new(r"C:\xiox-app-test-missing\proj"), ArtifactKind::WorktreeDir),
        // Worktrees that are not the agents' own are shown, never cleaned.
        item(Path::new(r"C:\xiox-app-test-missing\other\target"), ArtifactKind::RustTarget),
        item(Path::new(r"C:\xiox-app-test-missing\other"), ArtifactKind::WorktreeDir),
    ];
    for bad in refused {
        let shown = bad.path.display().to_string();
        let ok = item(Path::new(r"C:\xiox-app-test-missing\proj\target"), ArtifactKind::RustTarget);
        let err = execute_plan(&scan, &plan_of(vec![ok, bad]), &|_| {}, &Cancel::default()).expect_err(&shown);
        assert!(err.contains("refused"), "{shown}: {err}");
        assert!(err.contains(&shown), "{shown}: {err}");
    }
}

#[test]
fn execute_plan_passes_scanned_paths_to_the_remover() {
    // The paths do not exist: the remover reports them as skipped and touches nothing.
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("missing");
    let proj = base.join("proj");
    let wt = base.join("wt");
    let repo = base.join("repo");
    let scan = DevScan {
        projects: vec![report(proj.to_str().unwrap(), false, false)],
        worktrees: vec![whole_worktree(wt.to_str().unwrap(), repo.to_str().unwrap())],
        scanned_at_ms: now_ms(),
        ..Default::default()
    };
    // Different case and a trailing separator: compared through `path_key`.
    let upper = PathBuf::from(format!("{}\\", proj.join("TARGET").display()));
    let repo_upper = PathBuf::from(repo.to_string_lossy().to_uppercase());
    let plan = plan_of(vec![
        item_for(&proj, &upper, ArtifactKind::RustTarget, PlanAction::RemoveDir),
        item_for(&wt, &wt, ArtifactKind::WorktreeDir, PlanAction::GitWorktreeRemove { repo: repo_upper }),
    ]);
    let res = execute_plan(&scan, &plan, &|_| {}, &Cancel::default()).expect("allowed");
    assert!(!res.dry_run);
    // The canonical paths are executed, not the caller's spelling.
    let paths: Vec<_> = res.items.iter().map(|i| i.path.clone()).collect();
    assert_eq!(paths, vec![proj.join("target"), wt.clone()]);
    assert!(res.items.iter().all(|i| matches!(i.outcome, ItemOutcome::Skipped { .. })), "{res:?}");
}

/// Agent worktree planned whole + ordinary project; all under a folder that does not exist.
fn canonical_scan() -> (DevScan, PathBuf, PathBuf) {
    let base = PathBuf::from(r"C:\xiox-app-test-missing");
    let (proj, wt, repo) = (base.join("proj"), base.join("wt"), base.join("repo"));
    let scan = DevScan {
        projects: vec![report(proj.to_str().unwrap(), false, false)],
        worktrees: vec![whole_worktree(wt.to_str().unwrap(), repo.to_str().unwrap())],
        scanned_at_ms: now_ms(),
        ..Default::default()
    };
    (scan, proj, wt)
}

#[derive(Default)]
struct CountingRemover {
    runs: Mutex<usize>,
}

impl Remover for CountingRemover {
    /// Counts the runs; always a dry run, so a test can never remove anything.
    fn execute(&self, plan: &CleanPlan, _dry_run: bool) -> CleanResult {
        *self.runs.lock().unwrap() += 1;
        xiox_cleaner::DefaultRemover.execute(plan, true)
    }
}

#[test]
fn recursive_cleanup_never_crosses_a_known_project_boundary() {
    let (mut scan, project, _) = canonical_scan();
    let sel = selection_for_projects(&scan, &[path_key(&project)]);
    let target = project.join("target");
    scan.repo_roots.push(project.join("target-old"));
    let plan = build_plan(&scan, &sel, RemoveMode::Recycle).unwrap();
    assert_eq!(plan.items[0].path, target);
    let nested = target.join("tools").join("editor");
    let child = report(nested.to_str().unwrap(), false, false);
    let remover = CountingRemover::default();
    for kind in ["project", "worktree", "manual", "repository", "root"] {
        let mut current = scan.clone();
        match kind {
            "project" => current.projects.push(child.clone()),
            "worktree" => current.worktrees.push(child.clone()),
            "manual" => current.other_worktrees.push(child.clone()),
            "repository" => current.repo_roots.push(nested.clone()),
            _ => current.repo_roots.push(target.clone()),
        }
        let reason = build_plan(&current, &sel, RemoveMode::Permanent).unwrap_err();
        assert!(reason.contains(&target.display().to_string()), "{kind}: {reason}");
        assert!(execute_plan_with(&current, &plan, now_ms(), &remover).is_err());
    }
    assert_eq!(*remover.runs.lock().unwrap(), 0);
}

#[test]
fn a_plan_from_an_old_analysis_is_refused_before_anything_runs() {
    let (mut scan, proj, _) = canonical_scan();
    let t = 1_800_000_000_000;
    scan.scanned_at_ms = t;
    let plan = plan_of(vec![item_for(&proj, &proj.join("target"), ArtifactKind::RustTarget, PlanAction::RemoveDir)]);
    let remover = CountingRemover::default();

    // Dialog opened at T, «Continua» pressed 31 minutes later.
    let err = execute_plan_with(&scan, &plan, t + 31 * 60 * 1000, &remover).unwrap_err();
    assert_eq!(err, STALE_ANALYSIS);
    assert_eq!(err, "The analysis is too old: press “Analyze” again.");
    assert_eq!(*remover.runs.lock().unwrap(), 0, "nothing executed");
    let late = execute_plan_at(&scan, &plan, t + 31 * 60 * 1000, &|_| {}, &Cancel::default());
    assert_eq!(late.unwrap_err(), STALE_ANALYSIS);
    // Unknown age: refused too.
    let unknown = DevScan { scanned_at_ms: 0, ..scan.clone() };
    assert_eq!(execute_plan_with(&unknown, &plan, t, &remover).unwrap_err(), STALE_ANALYSIS);
    assert_eq!(*remover.runs.lock().unwrap(), 0);

    // Within the half hour the plan runs (the paths do not exist: nothing is touched).
    execute_plan_with(&scan, &plan, t + 29 * 60 * 1000, &remover).expect("fresh enough");
    assert_eq!(*remover.runs.lock().unwrap(), 1);
}

/// Refused by both `checked_plan` and `execute_plan`, with the same "rifiutato" error.
fn refused(scan: &DevScan, items: Vec<PlanItem>) -> String {
    let err = checked_plan(scan, &plan_of(items.clone())).expect_err("must be refused");
    assert!(err.contains("refused"), "{err}");
    assert_eq!(execute_plan(scan, &plan_of(items), &|_| {}, &Cancel::default()).unwrap_err(), err);
    err
}

#[test]
fn a_canonical_plan_and_any_subset_of_it_are_accepted() {
    let (scan, proj, wt) = canonical_scan();
    let ids = [path_key(&proj), path_key(&wt)];
    let canonical = build_plan(&scan, &selection_for_projects(&scan, &ids), RemoveMode::Recycle).unwrap();
    assert_eq!(canonical.items.len(), 2);
    let checked = checked_plan(&scan, &canonical).unwrap();
    assert_eq!(checked.id, canonical.id);
    assert_eq!(checked.mode, RemoveMode::Recycle);
    assert_eq!(checked.expected_bytes, canonical.expected_bytes);
    let key = |v: &[PlanItem]| v.iter().map(|i| (path_key(&i.path), i.kind, i.action.clone())).collect::<Vec<_>>();
    assert_eq!(key(&checked.items), key(&canonical.items));
    // Only the worktree, sent twice: executed once.
    let wt_item = canonical.items.iter().find(|i| i.path == wt).unwrap().clone();
    let one = checked_plan(&scan, &plan_of(vec![wt_item.clone(), wt_item])).unwrap();
    assert_eq!(one.items.len(), 1);
}

#[test]
fn execute_plan_refuses_a_swapped_action_or_kind() {
    let (scan, proj, wt) = canonical_scan();
    // The worktree root as a plain delete: git would keep a dangling worktree entry.
    let err = refused(&scan, vec![item_for(&wt, &wt, ArtifactKind::WorktreeDir, PlanAction::RemoveDir)]);
    assert!(err.contains("does not match the latest analysis"), "{err}");
    let target = proj.join("target");
    // Another kind for a real artifact (the remover checks the folder name against the kind).
    refused(&scan, vec![item_for(&proj, &target, ArtifactKind::NodeModules, PlanAction::RemoveDir)]);
    // A worktree removal on an artifact path.
    let repo = PathBuf::from(r"C:\xiox-app-test-missing\repo");
    let action = PlanAction::GitWorktreeRemove { repo };
    refused(&scan, vec![item_for(&proj, &target, ArtifactKind::RustTarget, action)]);
    // The artifact of a worktree planned whole is not a canonical item.
    refused(&scan, vec![item_for(&wt, &wt.join("target"), ArtifactKind::RustTarget, PlanAction::RemoveDir)]);
}

#[test]
fn execute_plan_refuses_a_wrong_repo() {
    let (scan, _, wt) = canonical_scan();
    let action = PlanAction::GitWorktreeRemove { repo: PathBuf::from(r"C:\xiox-app-test-missing\other-repo") };
    let err = refused(&scan, vec![item_for(&wt, &wt, ArtifactKind::WorktreeDir, action)]);
    assert!(err.contains("does not match the latest analysis"), "{err}");
}

#[test]
fn execute_plan_refuses_artifacts_of_projects_in_use_or_blocked() {
    let (mut scan, _, _) = canonical_scan();
    let mut busy = report(r"C:\xiox-app-test-missing\busy", false, false);
    busy.status = ProjectStatus::InUse;
    busy.preselected = false;
    let mut locked = report(r"C:\xiox-app-test-missing\locked", false, false);
    locked.status = ProjectStatus::Blocked;
    locked.blocked_by = vec![xiox_model::BlockReason::TrackedArtifact];
    locked.preselected = false;
    scan.projects.extend([busy.clone(), locked.clone()]);
    for r in [&busy, &locked] {
        let a = &r.artifacts[0];
        refused(&scan, vec![item_for(&r.root, &a.path, a.kind, PlanAction::RemoveDir)]);
    }
}

#[test]
fn execute_plan_refuses_a_child_path_or_a_forged_project_id() {
    let (scan, proj, wt) = canonical_scan();
    let child = proj.join("target").join("debug");
    let err = refused(&scan, vec![item_for(&proj, &child, ArtifactKind::RustTarget, PlanAction::RemoveDir)]);
    assert!(err.contains(&child.display().to_string()), "{err}");
    // A real artifact filed under another project, or under no known project.
    let target = proj.join("target");
    refused(&scan, vec![item_for(&wt, &target, ArtifactKind::RustTarget, PlanAction::RemoveDir)]);
    refused(&scan, vec![item(&target, ArtifactKind::RustTarget)]);
}

// ───────────────────────────── archived sessions ─────────────────────────────

#[derive(Default)]
struct FakeCli {
    calls: Mutex<Vec<String>>,
}

impl HarnessCli for FakeCli {
    fn codex_delete(&self, id: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(format!("codex_delete {id}"));
        Ok(())
    }
    fn opencode_export(&self, id: &str, _out: &Path) -> Result<(), String> {
        self.calls.lock().unwrap().push(format!("opencode_export {id}"));
        Ok(())
    }
    fn opencode_delete(&self, id: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(format!("opencode_delete {id}"));
        Ok(())
    }
}

#[derive(Default)]
struct FakeTrash {
    calls: Mutex<Vec<PathBuf>>,
}

impl Trash for FakeTrash {
    fn to_bin(&self, path: &Path) -> Result<(), String> {
        self.calls.lock().unwrap().push(path.to_path_buf());
        Ok(())
    }
}

fn archived(agent: Agent, id: &str, blocked: Option<&str>) -> ArchivedSession {
    ArchivedSession {
        agent,
        id: id.into(),
        title: None,
        cwd: None,
        updated_ms: None,
        file: None,
        store: None,
        bytes: 0,
        blocked: blocked.map(Into::into),
    }
}

fn pick(agent: Agent, id: &str) -> (Agent, String) {
    (agent, id.to_string())
}

#[test]
fn delete_archived_refuses_unknown_or_blocked_ids() {
    let scan = DevScan {
        archived: vec![
            archived(Agent::Codex, "free", None),
            archived(Agent::Codex, "busy", Some("session in use")),
        ],
        ..Default::default()
    };
    let cli = FakeCli::default();
    let trash = FakeTrash::default();
    let refused: [Vec<(Agent, String)>; 4] = [
        vec![pick(Agent::Codex, "unknown")],
        // Same id, other harness: not the session the scan listed.
        vec![pick(Agent::Claude, "free")],
        vec![pick(Agent::Codex, "busy")],
        // One bad pick refuses the whole request, before anything is deleted.
        vec![pick(Agent::Codex, "free"), pick(Agent::Codex, "busy")],
    ];
    for picked in refused {
        let res = delete_archived(&scan, &picked, RemoveMode::Permanent, &cli, &trash);
        assert!(res.is_err(), "{picked:?}");
    }
    assert!(cli.calls.lock().unwrap().is_empty());
    assert!(trash.calls.lock().unwrap().is_empty());
}

#[test]
fn delete_archived_refuses_a_session_listed_twice() {
    let scan = DevScan {
        archived: vec![archived(Agent::Opencode, "twin", None), archived(Agent::Opencode, "twin", None)],
        ..Default::default()
    };
    let cli = FakeCli::default();
    let trash = FakeTrash::default();
    let picked = [pick(Agent::Opencode, "twin")];
    let err = delete_archived(&scan, &picked, RemoveMode::Permanent, &cli, &trash).unwrap_err();
    assert!(err.contains("refused"), "{err}");
    assert!(cli.calls.lock().unwrap().is_empty());
    assert!(trash.calls.lock().unwrap().is_empty());
}

#[test]
fn delete_archived_deletes_listed_sessions_once() {
    let scan = DevScan { archived: vec![archived(Agent::Codex, "free", None)], ..Default::default() };
    let cli = FakeCli::default();
    let trash = FakeTrash::default();
    let picked = [pick(Agent::Codex, "free"), pick(Agent::Codex, "free")];
    let out = delete_archived(&scan, &picked, RemoveMode::Permanent, &cli, &trash).unwrap();
    assert_eq!(out.len(), 1);
    assert!(matches!(out[0].outcome, ItemOutcome::Removed { .. }), "{:?}", out[0].outcome);
    assert_eq!(*cli.calls.lock().unwrap(), vec!["codex_delete free".to_string()]);
}

fn with_file(mut s: ArchivedSession, file: &str) -> ArchivedSession {
    s.file = Some(PathBuf::from(file));
    s
}

#[test]
fn revalidation_refuses_a_session_that_moved_to_another_store() {
    let mut original = archived(Agent::Opencode, "oc", None);
    original.store = Some(PathBuf::from(r"C:\archive\opencode.db"));
    let fresh = ArchivedSession {
        store: Some(PathBuf::from(r"D:\archive\opencode.db")),
        ..original.clone()
    };
    let scan = DevScan {
        archived: vec![original],
        ..Default::default()
    };
    let checked = revalidate_archived(&scan, &[pick(Agent::Opencode, "oc")], &|_| {
        vec![fresh.clone()]
    })
    .unwrap();
    assert!(checked.keep.is_empty());
    assert_eq!(checked.skipped.len(), 1);
}

#[test]
fn revalidation_keeps_only_sessions_still_archived_and_free() {
    // The kept session's rollout must exist: xiox-sessions refuses one that vanished.
    let td = tempfile::tempdir().unwrap();
    let fine = td.path().join("fine.jsonl");
    std::fs::write(&fine, "x").unwrap();
    let fine_other_spelling = fine.to_string_lossy().to_uppercase().replace('\\', "/");
    let scan = DevScan {
        archived: vec![
            with_file(archived(Agent::Codex, "fine", None), fine.to_str().unwrap()),
            with_file(archived(Agent::Codex, "reopened", None), r"C:\s\reopened.jsonl"),
            with_file(archived(Agent::Codex, "gone", None), r"C:\s\gone.jsonl"),
            with_file(archived(Agent::Codex, "moved", None), r"C:\s\moved.jsonl"),
            archived(Agent::Opencode, "oc", None),
        ],
        ..Default::default()
    };
    let calls = Mutex::new(Vec::new());
    let fresh = |agent: Agent| {
        calls.lock().unwrap().push(agent);
        match agent {
            Agent::Codex => vec![
                with_file(archived(Agent::Codex, "fine", None), &fine_other_spelling),
                // Reopened (live) or with an open descendant since the analysis.
                with_file(archived(Agent::Codex, "reopened", Some("session in use")), r"C:\s\reopened.jsonl"),
                // Continued into a new rollout: not the session the analysis saw.
                with_file(archived(Agent::Codex, "moved", None), r"C:\s\moved-2.jsonl"),
            ],
            // A failed or empty listing: nothing of that harness may go.
            _ => vec![],
        }
    };
    let picked = [
        pick(Agent::Codex, "fine"),
        pick(Agent::Codex, "reopened"),
        pick(Agent::Codex, "gone"),
        pick(Agent::Codex, "moved"),
        pick(Agent::Opencode, "oc"),
        pick(Agent::Codex, "fine"),
    ];
    let r = revalidate_archived(&scan, &picked, &fresh).unwrap();
    assert_eq!(r.keep, vec![pick(Agent::Codex, "fine")]);
    let skipped: Vec<&str> = r.skipped.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(skipped, vec!["reopened", "gone", "moved", "oc"]);
    for o in &r.skipped {
        assert!(
            matches!(&o.outcome, ItemOutcome::Skipped { reason } if reason == NO_LONGER_ARCHIVED),
            "{:?}",
            o.outcome
        );
    }
    assert_eq!(*calls.lock().unwrap(), vec![Agent::Codex, Agent::Opencode], "one listing per harness");

    // Only the kept picks reach the deletion.
    let cli = FakeCli::default();
    let trash = FakeTrash::default();
    let out = delete_archived(&scan, &r.keep, RemoveMode::Permanent, &cli, &trash).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(*cli.calls.lock().unwrap(), vec!["codex_delete fine".to_string()]);
}

#[test]
fn revalidation_refuses_a_pick_the_scan_never_listed() {
    let scan = DevScan { archived: vec![archived(Agent::Codex, "free", None)], ..Default::default() };
    let fresh = |_: Agent| vec![archived(Agent::Codex, "other", None)];
    let err = revalidate_archived(&scan, &[pick(Agent::Codex, "other")], &fresh).unwrap_err();
    assert!(err.contains("refused"), "{err}");
}

#[test]
fn an_analysis_older_than_half_an_hour_is_stale() {
    let at = 1_800_000_000_000;
    let scan = DevScan { scanned_at_ms: at, ..Default::default() };
    assert!(!scan.is_stale(at));
    assert!(!scan.is_stale(at + MAX_SCAN_AGE_MS));
    assert!(scan.is_stale(at + MAX_SCAN_AGE_MS + 1));
    assert!(!scan.is_stale(at - 5_000), "a clock that went back is not a reason to refuse");
    assert!(DevScan::default().is_stale(at), "unknown age");
    assert_eq!(MAX_SCAN_AGE_MS, 30 * 60 * 1000);
}

// ───────────────────────────── reports split ─────────────────────────────

#[test]
fn reports_are_split_into_projects_worktrees_and_other_worktrees() {
    let reports = vec![
        report(r"C:\x\plain", false, false),
        report(r"C:\x\agent-linked", true, true),
        report(r"C:\x\agent-unlinked", true, false),
        report(r"C:\x\user-worktree", false, true),
    ];
    let (projects, worktrees, others) = split_reports(reports);
    let names = |v: &[ProjectReport]| v.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&projects), ["plain"]);
    assert_eq!(names(&worktrees), ["agent-linked", "agent-unlinked"]);
    assert_eq!(names(&others), ["user-worktree"]);
}

/// A project with a `Recommended` folder (`target`), an `Optional` one (`node_modules`) and a
/// `Caution` one (`build`, e.g. tracked by git).
fn mixed_project(root: &Path) -> (ProjectReport, Artifact, Artifact) {
    let mut proj = report(root.to_str().unwrap(), false, false);
    let folder = |name: &str, kind, class: Class, level| Artifact {
        id: path_key(&root.join(name)),
        path: root.join(name),
        kind,
        label: name.into(),
        class,
        level,
        preselected: false,
        ..proj.artifacts[0].clone()
    };
    let nm = folder("node_modules", ArtifactKind::NodeModules, Class::Dependency, Level::Optional);
    let tracked = folder("build", ArtifactKind::CMake, Class::Build, Level::Caution);
    proj.artifacts.extend([nm.clone(), tracked.clone()]);
    (proj, nm, tracked)
}

fn picked(artifacts: &[&Artifact]) -> Selection {
    Selection { artifacts: artifacts.iter().map(|a| a.id.clone()).collect(), worktrees: vec![] }
}

#[test]
fn a_project_tick_plans_only_its_recommended_folders() {
    let (proj, nm, _) = mixed_project(Path::new(r"C:\xiox-app-test-missing\mixed"));
    let scan = DevScan { projects: vec![proj.clone()], scanned_at_ms: now_ms(), ..Default::default() };

    let sel = selection_for_projects(&scan, std::slice::from_ref(&proj.id));
    assert_eq!(sel.artifacts, vec![proj.artifacts[0].id.clone()]);
    assert!(sel.worktrees.is_empty());
    let plan = build_plan(&scan, &sel, RemoveMode::Recycle).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].path, proj.root.join("target"));
    // Nothing Recommended: nothing to plan.
    let mut only_deps = proj.clone();
    only_deps.artifacts = vec![nm];
    assert!(!plans_something(&only_deps));
    assert!(plans_something(&proj));
}

#[test]
fn selection_for_projects_sends_whole_worktrees_aside_and_keeps_unknown_ids_to_be_refused() {
    let (scan, proj, wt) = canonical_scan();
    let sel = selection_for_projects(&scan, &[path_key(&proj), path_key(&wt)]);
    assert_eq!(sel.worktrees, vec![path_key(&wt)]);
    assert_eq!(sel.artifacts, vec![path_key(&proj.join("target"))]);
    let sel = selection_for_projects(&scan, &[path_key(Path::new(r"C:\xiox-app-test-missing\nope"))]);
    assert!(build_plan(&scan, &sel, RemoveMode::Recycle).is_err());
}

#[test]
fn build_plan_ignores_worktrees_that_are_not_the_agents() {
    let scan = DevScan {
        projects: vec![report(r"C:\x\plain", false, false)],
        other_worktrees: vec![report(r"C:\x\user-worktree", false, true)],
        ..Default::default()
    };
    let plain = path_key(Path::new(r"C:\x\plain"));
    let plan =
        build_plan(&scan, &selection_for_projects(&scan, std::slice::from_ref(&plain)), RemoveMode::Recycle).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.mode, RemoveMode::Recycle);
    // Neither the project id of a user worktree nor its folder id is selectable.
    let other = path_key(Path::new(r"C:\x\user-worktree"));
    assert!(build_plan(&scan, &selection_for_projects(&scan, &[other]), RemoveMode::Recycle).is_err());
    let folder = path_key(Path::new(r"C:\x\user-worktree\target"));
    let sel = Selection { artifacts: vec![folder], ..Default::default() };
    assert!(build_plan(&scan, &sel, RemoveMode::Recycle).is_err());
}

// ───────────────────────────── plans by folder ─────────────────────────────

#[test]
fn one_folder_of_a_project_with_two_is_accepted_and_only_it_is_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("proj");
    let (target, nm) = (root.join("target"), root.join("node_modules"));
    for d in [&target, &nm] {
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("sub").join("f.bin"), b"x").unwrap();
    }
    let (proj, nm_art, _) = mixed_project(&root);
    let scan = DevScan { projects: vec![proj.clone()], scanned_at_ms: now_ms(), ..Default::default() };

    // Only node_modules (Optional): picked by id, planned, accepted, removed; target stays.
    let plan = build_plan(&scan, &picked(&[&nm_art]), RemoveMode::Permanent).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].path, nm);
    assert_eq!(checked_plan(&scan, &plan).unwrap().items.len(), 1);
    let res = execute_plan(&scan, &plan, &|_| {}, &Cancel::default()).expect("accepted");
    assert_eq!(res.items.len(), 1);
    assert!(matches!(res.items[0].outcome, ItemOutcome::Removed { .. }), "{res:?}");
    assert!(!nm.exists(), "the picked folder is gone");
    assert!(target.join("sub").join("f.bin").exists(), "the other folder stays");
}

#[test]
fn caution_and_optional_folders_picked_by_id_are_planned_and_accepted() {
    let (proj, nm, tracked) = mixed_project(Path::new(r"C:\xiox-app-test-missing\mixed"));
    let scan = DevScan { projects: vec![proj.clone()], scanned_at_ms: now_ms(), ..Default::default() };
    let plan = build_plan(&scan, &picked(&[&nm, &tracked]), RemoveMode::Recycle).unwrap();
    let paths: Vec<_> = plan.items.iter().map(|i| i.path.clone()).collect();
    assert_eq!(paths, vec![nm.path.clone(), tracked.path.clone()]);
    let checked = checked_plan(&scan, &plan).unwrap();
    assert_eq!(checked.items.len(), 2);
    assert_eq!(checked.mode, RemoveMode::Recycle);
    // Each of them alone, too.
    for a in [&nm, &tracked] {
        let one = build_plan(&scan, &picked(&[a]), RemoveMode::Recycle).unwrap();
        assert_eq!(checked_plan(&scan, &one).unwrap().items[0].path, a.path);
    }
}

#[test]
fn a_forged_child_of_a_picked_folder_or_a_changed_kind_is_refused() {
    let (proj, _, _) = mixed_project(Path::new(r"C:\xiox-app-test-missing\mixed"));
    let scan = DevScan { projects: vec![proj.clone()], scanned_at_ms: now_ms(), ..Default::default() };
    let plan = build_plan(&scan, &picked(&[&proj.artifacts[0]]), RemoveMode::Recycle).unwrap();
    assert_eq!(plan.items.len(), 1);

    let mut child = plan.clone();
    child.items[0].path = proj.root.join("target").join("debug");
    let err = checked_plan(&scan, &child).unwrap_err();
    assert!(err.contains("Path not in the latest analysis, refused"), "{err}");
    assert_eq!(execute_plan(&scan, &child, &|_| {}, &Cancel::default()).unwrap_err(), err);

    let mut kind = plan.clone();
    kind.items[0].kind = ArtifactKind::NodeModules;
    let err = checked_plan(&scan, &kind).unwrap_err();
    assert!(err.contains("Plan refused: the item does not match the latest analysis"), "{err}");
    assert_eq!(execute_plan(&scan, &kind, &|_| {}, &Cancel::default()).unwrap_err(), err);
}

// ───────────────────────────── report ─────────────────────────────

#[test]
fn report_sums_by_label_largest_first_and_splits_recycled_from_freed() {
    let base = Path::new(r"C:\xiox-app-test-missing\report");
    let (p1, p2, wt) = (base.join("p1"), base.join("p2"), base.join("wt"));
    let mut proj1 = report(p1.to_str().unwrap(), false, false);
    let mut nm = proj1.artifacts[0].clone();
    nm.path = p1.join("node_modules");
    nm.id = path_key(&nm.path);
    nm.label = "npm dependencies".into();
    proj1.artifacts.push(nm);
    let scan = DevScan {
        projects: vec![proj1, report(p2.to_str().unwrap(), false, false)],
        worktrees: vec![whole_worktree(wt.to_str().unwrap(), base.join("repo").to_str().unwrap())],
        scanned_at_ms: now_ms(),
        ..Default::default()
    };
    let repo = PlanAction::GitWorktreeRemove { repo: base.join("repo") };
    let plan = CleanPlan {
        id: "r".into(),
        mode: RemoveMode::Recycle,
        items: vec![
            item_for(&p1, &p1.join("target"), ArtifactKind::RustTarget, PlanAction::RemoveDir),
            item_for(&p2, &p2.join("target"), ArtifactKind::RustTarget, PlanAction::RemoveDir),
            item_for(&p1, &p1.join("node_modules"), ArtifactKind::NodeModules, PlanAction::RemoveDir),
            item_for(&wt, &wt, ArtifactKind::WorktreeDir, repo),
        ],
        expected_bytes: 0,
    };
    let removed = |p: PathBuf, b: u64| ItemResult { path: p, outcome: ItemOutcome::Removed { bytes_freed: b } };
    let res = CleanResult {
        items: vec![
            removed(p1.join("target"), 300),
            removed(p2.join("target"), 200),
            removed(p1.join("node_modules"), 400),
            removed(wt.clone(), 1000),
            ItemResult {
                path: p2.join("node_modules"),
                outcome: ItemOutcome::Skipped { reason: "Cancelled: 7 B freed".into() },
            },
            ItemResult {
                path: p1.join("dist"),
                outcome: ItemOutcome::Failed { error: "locked".into(), locked_by: vec!["code.exe (pid 4)".into()] },
            },
        ],
        bytes_freed: 1900,
        files_removed: 1234,
        dirs_removed: 56,
        elapsed_ms: 789,
        cancelled: true,
        recycled_bytes: 900,
        ..Default::default()
    };
    let r = super::report(&scan, &plan, &res);
    assert_eq!(
        r.by_category,
        vec![
            (WORKTREE_CATEGORY.to_string(), 1000),
            ("Build Rust (target)".to_string(), 500),
            ("npm dependencies".to_string(), 400),
        ]
    );
    // Recycle plan: the folders went to the Recycle Bin, the worktree was removed by git.
    assert_eq!((r.recycled_bytes, r.freed_bytes), (900, 1000));
    assert_eq!((r.files, r.dirs, r.elapsed_ms, r.cancelled), (1234, 56, 789, true));
    assert_eq!(r.skipped, vec![(p2.join("node_modules"), "Cancelled: 7 B freed".to_string())]);
    assert_eq!(r.failed, vec![(p1.join("dist"), "locked (in use by: code.exe (pid 4))".to_string())]);

    // A permanent run: nothing went to the Recycle Bin, everything is freed.
    let permanent = CleanPlan { mode: RemoveMode::Permanent, ..plan };
    let res = CleanResult { recycled_bytes: 0, ..res };
    let r = super::report(&scan, &permanent, &res);
    assert_eq!((r.recycled_bytes, r.freed_bytes), (0, 1900));
}

// ───────────────────────────── roots ─────────────────────────────

fn settings_walking(roots: Vec<PathBuf>) -> Settings {
    Settings {
        session_projects: false,
        roots,
        scan_roots: true,
        inactive_days: 14,
        remove_mode: RemoveMode::Recycle,
        all_drives: false,
        layout: ProjectLayout::Tree,
        copy_share: xiox_model::DEFAULT_COPY_SHARE,
        embedding_gemma: false,
        only_root: None,
    }
}

#[test]
fn plan_roots_keeps_only_the_outer_root() {
    let tmp = tempfile::tempdir().unwrap();
    let outer = tmp.path().join("outer");
    let inner = outer.join("inner");
    std::fs::create_dir_all(&inner).unwrap();
    let plan = plan_roots(&settings_walking(vec![inner.clone(), outer.clone()]), &[], None, &[]);
    assert_eq!(plan.roots, vec![normalize_path(&outer)]);
}

#[test]
fn plan_roots_drops_a_session_root_inside_a_walked_folder_and_missing_worktrees() {
    let tmp = tempfile::tempdir().unwrap();
    let outer = tmp.path().join("outer");
    let proj = outer.join("proj");
    // Its own `.git`: the temp folder may itself lie inside a repository.
    std::fs::create_dir_all(proj.join(".git")).unwrap();
    std::fs::write(proj.join("Cargo.toml"), "[package]\nname = \"p\"\n").unwrap();
    let wt = tmp.path().join("wt");
    std::fs::create_dir_all(&wt).unwrap();
    let sessions = [Preloaded {
        agent: Agent::Claude,
        loaded: Loaded {
            items: vec![SessionRecord {
                agent: Agent::Claude,
                session_id: None,
                project_path: proj.clone(),
                last_activity_ms: 0,
                archived: false,
                live: false,
            }],
            warnings: vec![],
        },
        worktrees: vec![wt.clone(), tmp.path().join("gone")],
    }];
    let mut settings = settings_walking(vec![outer.clone()]);
    settings.session_projects = true;
    let plan = plan_roots(&settings, &sessions, None, &[]);
    assert_eq!(plan.from_sessions.roots, vec![normalize_path(&proj)]);
    let mut want = vec![normalize_path(&outer), normalize_path(&wt)];
    want.sort_by_key(|p| path_key(p));
    assert_eq!(plan.roots, want);
}

/// A drive searched whole (here a temp folder standing in for `X:\`) swallows the roots on it;
/// without drives the roots are those of today.
#[test]
fn plan_roots_with_a_drive_keeps_only_the_drive() {
    let tmp = tempfile::tempdir().unwrap();
    let drive = tmp.path().join("X");
    let proj = drive.join("p");
    std::fs::create_dir_all(proj.join(".git")).unwrap();
    std::fs::write(proj.join("Cargo.toml"), "[package]\nname = \"p\"\n").unwrap();
    let sessions = [Preloaded {
        agent: Agent::Claude,
        loaded: Loaded {
            items: vec![SessionRecord {
                agent: Agent::Claude,
                session_id: None,
                project_path: proj.clone(),
                last_activity_ms: 0,
                archived: false,
                live: false,
            }],
            warnings: vec![],
        },
        worktrees: vec![],
    }];
    let mut settings = settings_walking(vec![]);
    settings.session_projects = true;
    let plan = plan_roots(&settings, &sessions, None, std::slice::from_ref(&drive));
    assert_eq!(plan.roots, vec![normalize_path(&drive)]);
    assert!(plan.container_roots.contains(&normalize_path(&drive)));
    let plan = plan_roots(&settings, &sessions, None, &[]);
    assert_eq!(plan.roots, vec![normalize_path(&proj)]);
    // a drive that does not exist is no root
    let plan = plan_roots(&settings, &sessions, None, &[tmp.path().join("gone")]);
    assert_eq!(plan.roots, vec![normalize_path(&proj)]);
}

#[test]
fn default_settings_search_every_fixed_drive() {
    assert!(default_settings_for(None).all_drives);
}

#[test]
fn key_within_is_component_aware() {
    assert!(key_within(r"c:\a\b", r"c:\a"));
    assert!(key_within(r"c:\a", r"c:\a"));
    assert!(key_within(r"c:\a", r"c:\"));
    assert!(!key_within(r"c:\ab", r"c:\a"));
}

// ───────────────────────────── index / walker split ─────────────────────────────

struct FakeIndex {
    known: Vec<String>,
}

impl DirIndex for FakeIndex {
    fn backend_name(&self) -> &'static str {
        "fake"
    }
    fn size_of(&self, dir: &Path) -> Option<SizeInfo> {
        self.known.contains(&path_key(dir)).then(SizeInfo::default)
    }
    fn find_dirs_named(&self, _names: &[&str], _roots: &[PathBuf]) -> Vec<IndexedDir> {
        Vec::new()
    }
}

#[derive(Default)]
struct Recording {
    calls: Mutex<Vec<(Vec<PathBuf>, bool)>>,
}

impl ProjectScanner for Recording {
    fn scan(&self, roots: &[PathBuf], _opts: &ScanOptions, index: Option<&dyn DirIndex>) -> Loaded<ProjectCandidate> {
        self.calls.lock().unwrap().push((roots.to_vec(), index.is_some()));
        Loaded {
            items: roots
                .iter()
                .map(|r| ProjectCandidate {
                    root: r.clone(),
                    name: String::new(),
                    ecosystems: vec![],
                    artifacts: vec![],
                    source_mtime_ms: None,
                })
                .collect(),
            warnings: vec![format!("{} roots", roots.len())],
        }
    }
}

#[test]
fn roots_missing_from_the_index_are_walked() {
    let indexed = PathBuf::from(r"C:\dev\indexed");
    let link = PathBuf::from(r"C:\dev\onedrive-or-unreadable");
    let index = FakeIndex { known: vec![path_key(&indexed)] };
    let rec = Recording::default();
    let out = SplitScanner { inner: &rec }.scan(
        &[link.clone(), indexed.clone()],
        &ScanOptions::default(),
        Some(&index),
    );
    assert_eq!(*rec.calls.lock().unwrap(), vec![(vec![indexed], true), (vec![link], false)]);
    assert_eq!(out.items.len(), 2);
    assert_eq!(out.warnings, ["1 roots", "1 roots"]);
}

#[test]
fn without_an_index_every_root_is_walked_once() {
    let roots = vec![PathBuf::from(r"C:\dev\a"), PathBuf::from(r"C:\dev\b")];
    let rec = Recording::default();
    let out = SplitScanner { inner: &rec }.scan(&roots, &ScanOptions::default(), None);
    assert_eq!(*rec.calls.lock().unwrap(), vec![(roots, false)]);
    assert_eq!(out.items.len(), 2);
}

// ───────────────────────────── settings ─────────────────────────────

#[test]
fn default_settings_delete_for_good_and_sessions_only() {
    let s = default_settings();
    assert_eq!(s.remove_mode, RemoveMode::Permanent);
    assert!(s.session_projects);
    assert!(!s.scan_roots);
    assert_eq!(s.inactive_days, xiox_model::DEFAULT_INACTIVE_DAYS);
    // Only folders under the user's home, never a fixed drive path.
    let home = path_key(&home_dir().expect("USERPROFILE"));
    assert!(s.roots.iter().all(|r| key_within(&path_key(r), &home) && path_key(r) != home), "{:?}", s.roots);
}

#[test]
fn default_roots_are_the_conventional_home_folders_that_exist() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    assert!(default_settings_for(Some(home)).roots.is_empty(), "no home fallback");
    assert!(default_settings_for(None).roots.is_empty());
    let dirs: [&[&str]; 4] = [&["code"], &["source", "repos"], &["Documents", "GitHub"], &["Downloads"]];
    for d in dirs {
        std::fs::create_dir_all(d.iter().fold(home.to_path_buf(), |p, c| p.join(c))).unwrap();
    }
    std::fs::write(home.join("dev"), "a file, not a folder").unwrap();
    let want = vec![
        home.join("source").join("repos"),
        home.join("source"),
        home.join("code"),
        home.join("Documents").join("GitHub"),
    ];
    assert_eq!(default_settings_for(Some(home)).roots, want);
}

// ───────────────────────────── panics ─────────────────────────────

#[test]
fn a_panicking_index_build_falls_back_to_the_walker() {
    let mut warnings = vec!["before".to_string()];
    let ix: Option<u8> = guarded_index(|| panic!("mft"), &mut warnings);
    assert!(ix.is_none());
    assert_eq!(warnings, ["before", "Fast disk read failed: using the normal scan."]);
    let ok = guarded_index(|| (Some(7u8), vec!["Drive E: not available".to_string()]), &mut warnings);
    assert_eq!(ok, Some(7));
    assert_eq!(warnings.last().unwrap(), "Drive E: not available");
}

#[test]
fn a_panicking_analysis_gives_no_reports_and_a_warning() {
    let r = guarded_analysis(|| panic!("engine"));
    assert!(r.reports.is_empty());
    assert_eq!(r.warnings, ["Internal error while analyzing the projects."]);
    let ok = guarded_analysis(|| AnalysisResult { reports: vec![report(r"C:\x\p", false, false)], warnings: vec![] });
    assert_eq!(ok.reports.len(), 1);
}

#[test]
fn settings_and_cache_live_under_xiox() {
    let t = tempfile::tempdir().unwrap();
    assert_eq!(settings_path_in(t.path()), t.path().join("Xiox").join("settings.json"));
    assert_eq!(cache_dir_in(t.path()), t.path().join("Xiox").join("mukade"));
}

#[test]
fn settings_round_trip_and_fall_back_to_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let store = prefs::Store::at(tmp.path().join("nested").join("pref.json"));
    let legacy = tmp.path().join("settings.json");
    assert_eq!(load_settings_from(&store, &legacy).remove_mode, RemoveMode::Permanent, "neither file: the defaults");
    let mut s = settings_walking(vec![PathBuf::from(r"D:\Projects")]);
    s.inactive_days = 30;
    s.remove_mode = RemoveMode::Recycle;
    store.write(prefs::DEVELOPERS, &s).unwrap();
    let back = load_settings_from(&store, &legacy);
    assert_eq!(back.inactive_days, 30);
    assert_eq!(back.remove_mode, RemoveMode::Recycle);
    assert_eq!(back.roots, vec![PathBuf::from(r"D:\Projects")]);
    assert!(back.scan_roots);
}

/// The settings.json of an older version is read while pref.json has no Developers section, and pref.json wins once it has one.
#[test]
fn the_old_settings_file_is_read_until_pref_json_has_its_section() {
    let tmp = tempfile::tempdir().unwrap();
    let store = prefs::Store::at(tmp.path().join("pref.json"));
    let legacy = tmp.path().join("settings.json");
    let mut old = settings_walking(vec![]);
    old.inactive_days = 45;
    std::fs::write(&legacy, serde_json::to_string(&old).unwrap()).unwrap();
    store.write(prefs::CLEANUP, &serde_json::json!({ "onlyOld": false })).unwrap();
    assert_eq!(load_settings_from(&store, &legacy).inactive_days, 45, "another section is not the Developers one");
    old.inactive_days = 7;
    store.write(prefs::DEVELOPERS, &old).unwrap();
    assert_eq!(load_settings_from(&store, &legacy).inactive_days, 7);
    std::fs::write(&legacy, "{ not json").unwrap();
    assert_eq!(load_settings_from(&store, &legacy).inactive_days, 7, "the old file no longer matters");
}

/// Files written before the layout existed have no such field: they read, and the layout is the tree.
#[test]
fn settings_without_a_layout_read_as_the_tree_and_a_layout_round_trips() {
    let tmp = tempfile::tempdir().unwrap();
    let store = prefs::Store::at(tmp.path().join("pref.json"));
    let legacy = tmp.path().join("settings.json");
    let mut old = serde_json::to_value(settings_walking(vec![])).unwrap();
    old["inactiveDays"] = 45.into();
    old.as_object_mut().unwrap().remove("layout").expect("Settings writes its layout");
    std::fs::write(&legacy, old.to_string()).unwrap();
    let back = load_settings_from(&store, &legacy);
    assert_eq!((back.inactive_days, back.layout), (45, ProjectLayout::Tree), "the old settings.json");
    store.write(prefs::DEVELOPERS, &old).unwrap();
    let back = load_settings_from(&store, &legacy);
    assert_eq!((back.inactive_days, back.layout), (45, ProjectLayout::Tree), "a pref.json section without the field");
    let mut flat = settings_walking(vec![]);
    flat.layout = ProjectLayout::Flat;
    store.write(prefs::DEVELOPERS, &flat).unwrap();
    assert_eq!(load_settings_from(&store, &legacy).layout, ProjectLayout::Flat);
}

/// A Developers section written before a field existed keeps its other values: the missing field takes its default,
/// and the old settings.json is not read.
#[test]
fn a_developers_section_without_a_new_field_keeps_the_others() {
    let tmp = tempfile::tempdir().unwrap();
    let store = prefs::Store::at(tmp.path().join("pref.json"));
    let legacy = tmp.path().join("settings.json");
    let mut old = settings_walking(vec![]);
    old.inactive_days = 99;
    std::fs::write(&legacy, serde_json::to_string(&old).unwrap()).unwrap();
    let mut saved = serde_json::to_value(settings_walking(vec![PathBuf::from(r"D:\Work")])).unwrap();
    saved["inactiveDays"] = 12.into();
    saved.as_object_mut().unwrap().remove("allDrives").expect("the field exists today");
    saved.as_object_mut().unwrap().remove("embeddingGemma").unwrap();
    store.write(prefs::DEVELOPERS, &saved).unwrap();
    let back = load_settings_from(&store, &legacy);
    assert_eq!(back.inactive_days, 12, "the saved value, not the old file's");
    assert_eq!(back.roots, vec![PathBuf::from(r"D:\Work")]);
    assert_eq!(back.all_drives, default_settings().all_drives, "the missing field takes its default");
    assert_eq!(back.copy_share, 80);
    assert!(!back.embedding_gemma);
    store.write(prefs::DEVELOPERS, &serde_json::json!({ "inactiveDays": "not a number" })).unwrap();
    assert_eq!(load_settings_from(&store, &legacy).inactive_days, default_settings().inactive_days, "unreadable: the defaults, never the old file");
}

/// A write replaces its own section only: the others, also one this version does not know, stay as they were.
#[test]
fn a_section_write_keeps_every_other_section() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("pref.json");
    std::fs::write(&path, r#"{ "future": { "x": 1 }, "cleanup": { "onlyOld": false } }"#).unwrap();
    let store = prefs::Store::at(path.clone());
    store.write("theme", &"dark").unwrap();
    store.write(prefs::CLEANUP, &serde_json::json!({ "onlyOld": true })).unwrap();
    assert_eq!(store.read::<String>("theme").as_deref(), Some("dark"));
    assert_eq!(store.read::<serde_json::Value>("future"), Some(serde_json::json!({ "x": 1 })));
    assert_eq!(store.read::<serde_json::Value>(prefs::CLEANUP), Some(serde_json::json!({ "onlyOld": true })));
    assert_eq!(store.read::<u32>(prefs::CLEANUP), None, "a section of another shape is no section");
    assert!(!path.with_extension("json.tmp").exists(), "the temporary file is renamed over pref.json");
}

/// A file broken by hand is kept as pref.json.bad, and the next write starts a new one.
#[test]
fn a_broken_file_is_kept_aside_before_a_new_one_is_written() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("pref.json");
    std::fs::write(&path, "{ broken").unwrap();
    let store = prefs::Store::at(path.clone());
    assert_eq!(store.read::<String>("theme"), None);
    store.write("theme", &"light").unwrap();
    assert_eq!(std::fs::read_to_string(path.with_extension("json.bad")).unwrap(), "{ broken");
    assert_eq!(store.read::<String>("theme").as_deref(), Some("light"));
}

/// The file sits beside the program, so a portable copy keeps its own settings.
#[test]
fn pref_json_is_beside_the_executable() {
    let exe = std::env::current_exe().unwrap();
    assert_eq!(prefs::Store::beside_exe().path(), exe.parent().unwrap().join("pref.json"));
}

// ───────────────────────────── recycle_shortfall ─────────────────────────────

fn sized(path: &str, bytes: u64) -> PlanItem {
    PlanItem { expected_bytes: bytes, ..item(Path::new(path), ArtifactKind::RustTarget) }
}

fn recycle_plan(items: Vec<PlanItem>) -> CleanPlan {
    CleanPlan { mode: RemoveMode::Recycle, ..plan_of(items) }
}

const GB: u64 = 1 << 30;

#[test]
fn recycle_shortfall_sums_per_drive_letter() {
    let plan = recycle_plan(vec![
        sized(r"C:\p\a\target", 4 * GB),
        sized(r"\\?\c:\p\b\target", 6 * GB),
        sized(r"D:\q\target", GB),
        sized(r"\\server\share\target", 50 * GB),
        sized(r"relative\target", 50 * GB),
    ]);
    let seen = Mutex::new(Vec::new());
    let out = recycle_shortfall_with(&plan, |v| {
        seen.lock().unwrap().push(v);
        Some(2 * GB)
    });
    assert_eq!(out, vec![('C', 10 * GB, 2 * GB)]);
    assert_eq!(*seen.lock().unwrap(), vec!['C', 'D']);
}

#[test]
fn recycle_shortfall_empty_when_the_bin_is_big_enough_or_unknown() {
    let plan = recycle_plan(vec![sized(r"C:\p\target", 10 * GB)]);
    assert!(recycle_shortfall_with(&plan, |_| Some(20 * GB)).is_empty());
    assert!(recycle_shortfall_with(&plan, |_| None).is_empty());
}

#[test]
fn recycle_shortfall_ignores_worktree_removals() {
    let wt = PlanItem {
        action: PlanAction::GitWorktreeRemove { repo: PathBuf::from(r"C:\p\repo") },
        ..sized(r"C:\p\wt", 10 * GB)
    };
    let plan = recycle_plan(vec![wt.clone()]);
    assert!(recycle_shortfall_with(&plan, |_| Some(GB)).is_empty(), "git removes worktrees for good");
    let plan = recycle_plan(vec![wt, sized(r"C:\p\wt\target", 3 * GB)]);
    assert_eq!(recycle_shortfall_with(&plan, |_| Some(GB)), vec![('C', 3 * GB, GB)]);
}

#[test]
fn recycle_shortfall_empty_for_a_permanent_plan() {
    let plan = plan_of(vec![sized(r"C:\p\target", 10 * GB)]);
    assert!(recycle_shortfall_with(&plan, |_| panic!("not asked for a permanent plan")).is_empty());
}

// ── the bar of the project probe: 45% → 90%, moving as the projects are probed ──

#[test]
fn the_probe_bar_runs_from_45_to_90_percent_and_only_forward() {
    assert_eq!(analysis_fraction(0, 139), 0.45);
    assert!((analysis_fraction(139, 139) - 0.9).abs() < 1e-6);
    let mut last = 0.0;
    for done in 0..=139 {
        let f = analysis_fraction(done, 139);
        assert!(f >= last && (0.45..=0.9 + 1e-6).contains(&f), "{done}: {f}");
        last = f;
    }
    // A count past the total, or none at all, stays inside the range.
    assert!((analysis_fraction(500, 139) - 0.9).abs() < 1e-6);
    assert_eq!(analysis_fraction(0, 0), 0.45);
}

#[test]
fn the_probe_label_counts_the_projects_once_there_is_a_total() {
    assert_eq!(analysis_text(0, 0), "Analyzing projects…");
    assert_eq!(analysis_text(37, 139), "Analyzing projects… 37 of 139");
}

#[test]
fn a_panicking_listing_becomes_a_warning_and_no_sessions() {
    let panicked = guarded_listing(Agent::Pi, || panic!("boom"));
    assert!(panicked.items.is_empty());
    assert_eq!(panicked.warnings, ["Pi: internal error while listing the sessions, ignored"]);

    let fine = guarded_listing(Agent::Pi, Loaded::default);
    assert!(fine.items.is_empty() && fine.warnings.is_empty());
}

/// The repositories of the disk index: the folders that hold a `.git` folder, each once, in path order.
#[test]
fn repo_roots_come_from_the_git_folders_of_the_index() {
    struct Gits(Vec<PathBuf>);
    impl DirIndex for Gits {
        fn backend_name(&self) -> &'static str {
            "fake"
        }
        fn size_of(&self, _dir: &Path) -> Option<SizeInfo> {
            None
        }
        fn find_dirs_named(&self, names: &[&str], _roots: &[PathBuf]) -> Vec<IndexedDir> {
            assert_eq!(names, [".git"]);
            self.0.iter().map(|p| IndexedDir { path: p.clone(), size: SizeInfo::default() }).collect()
        }
    }
    let index = Gits(vec![PathBuf::from(r"D:\b\.git"), PathBuf::from(r"D:\a\x\.git"), PathBuf::from(r"d:\B\.git")]);
    let roots = repo_roots_from(&index, &[PathBuf::from(r"D:\")]);
    assert_eq!(roots, vec![PathBuf::from(r"D:\a\x"), PathBuf::from(r"D:\b")]);
}

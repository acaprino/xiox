//! Builds, worktrees and sessions of a project.

use crate::resolve::resolve_full;
use crate::{
    Block, Category, Env, Error, Item, Level, Note, Options, Project, ProjectScan, SCHEMA, StaleBranch, Target,
    Why,
};
use xiox_git::{GitCli, WorktreeEntry};
use xiox_model::{
    Agent, Artifact, ArtifactKind, Class, EngineConfig, GitProbe, ProjectReport, ProjectStatus, ScanOptions,
    SessionSource, normalize_path, path_key,
};
use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub(crate) fn analyze_with(
    path: &Path,
    opts: &Options,
    env: &Env,
    budget: crate::history::Budget,
    known: &[PathBuf],
) -> Result<ProjectScan, Error> {
    let started = Instant::now();
    let (project, entries) = resolve_full(path)?;
    let mut notes = Vec::new();
    if !project.is_repo {
        notes.push(if xiox_git::git_available() { Note::NotARepository } else { Note::GitMissing });
    }

    if env.health.live_failed || env.health.archived_failed {
        notes.push(Note::SessionsNotRead);
    }

    let reports = engine_reports(&project, env, &mut notes);
    if crate::container::container_root(&project, project_roots(&project, &reports)) {
        notes.push(Note::ContainerRoot);
    }
    let mut items = builds(&project, &reports, opts);
    let build_dirs: Vec<PathBuf> = items.iter().filter_map(|i| i.path.clone()).collect();
    items.extend(crate::logs::log_items(&project, &build_dirs, &mut notes));
    items.extend(worktrees(&project, &entries, &reports, env, opts, &mut notes));
    items.extend(sessions(&project, &entries, env));
    let mut history = crate::history::History::start(&project, opts, env).map(|h| h.with_budget(budget));
    let mut listed = history.as_mut().map(|h| h.listed_roots(&project)).unwrap_or_default();
    listed.extend(known.iter().cloned());
    let found = crate::search::search(&project, opts, env, &listed, None);
    items.extend(found.items);
    notes.extend(found.notes);
    if let Some(h) = history.as_mut() {
        h.read(&project, &mut items, &mut |dirs| crate::search::verify_dirs(&project, opts, env, dirs, None));
        let scratch = h.scratch(&project, &items, env, opts);
        items.extend(scratch);
        h.attach(&mut items);
        h.conflicts(&mut items);
    }
    let none = HashSet::new();
    let risk_context = match &history {
        Some(h) => h.risk_context(env.now_ms),
        None => crate::history::RiskContext { partial: false, unchecked: &none, now_ms: env.now_ms },
    };
    crate::history::assess(&mut items, &risk_context);
    sort_items(&mut items);

    let branches = if project.is_repo {
        xiox_git::stale_branches(&project.root)
            .into_iter()
            .map(|b| StaleBranch { name: b.name, merged: b.merged, worktree_missing: b.worktree_missing })
            .collect()
    } else {
        Vec::new()
    };
    let history = history.map(crate::history::History::into_report);
    // Nothing listed is stronger than "in part": the partial note would understate it.
    match &history {
        Some(h) if h.not_read() => notes.push(Note::HistoryNotRead),
        Some(h) if h.partial() => notes.push(Note::HistoryPartial),
        _ => {}
    }
    Ok(ProjectScan {
        schema: SCHEMA,
        project,
        items,
        branches,
        notes,
        search: found.mode,
        scanned_at_ms: env.now_ms,
        elapsed_ms: started.elapsed().as_millis() as u64,
        history,
    })
}

/// Category order; then bytes descending (unmeasured last) and key, except `scratch`, which goes
/// by observed activity, most recent first and the undated last, and key.
pub(crate) fn sort_items(items: &mut [Item]) {
    let observed = |i: &Item| {
        let at = i.provenance.as_ref().and_then(|p| p.last_activity_ms);
        (at.is_none(), Reverse(at))
    };
    items.sort_by(|a, b| {
        a.category.cmp(&b.category).then_with(|| match a.category {
            Category::Scratch => observed(a).cmp(&observed(b)),
            _ => Reverse(a.bytes).cmp(&Reverse(b.bytes)),
        })
        .then_with(|| a.key.cmp(&b.key))
    });
}

// ───────────────────────────────── helpers ─────────────────────────────────

/// How many project roots the engine found at or below the project root and its worktrees.
fn project_roots(project: &Project, reports: &[ProjectReport]) -> usize {
    let roots: Vec<String> = scan_roots(project).iter().map(|r| path_key(r)).collect();
    let mut found: Vec<String> =
        reports.iter().filter(|r| within_any(&r.root, &roots)).map(|r| path_key(&r.root)).collect();
    found.sort();
    found.dedup();
    found.len()
}

/// Component-aware "`child` is `parent` or inside it", on `path_key` strings.
pub fn key_within(child: &str, parent: &str) -> bool {
    if parent.is_empty() {
        return false;
    }
    child == parent
        || child.strip_prefix(parent).is_some_and(|rest| {
            parent.ends_with(['\\', '/']) || rest.starts_with(['\\', '/'])
        })
}

fn within_any(p: &Path, roots: &[String]) -> bool {
    let k = path_key(p);
    roots.iter().any(|r| key_within(&k, r))
}

/// The project root and every existing linked worktree: where the engine looks for builds.
fn scan_roots(project: &Project) -> Vec<PathBuf> {
    std::iter::once(project.root.clone()).chain(project.worktrees.iter().cloned()).collect()
}

pub(crate) fn agent_slug(a: Agent) -> &'static str {
    match a {
        Agent::Claude => "claude",
        Agent::Codex => "codex",
        Agent::Opencode => "opencode",
        Agent::Pi => "pi",
    }
}

/// English label of a catalog folder from its kind (or class and folder name).
fn label_en(a: &Artifact) -> String {
    let fixed = match a.kind {
        ArtifactKind::RustTarget => "Rust build",
        ArtifactKind::NodeModules => "Node modules",
        ArtifactKind::PythonVenv => "Python virtual environment",
        ArtifactKind::PythonCache => "Python cache",
        ArtifactKind::Gradle => "Gradle build",
        ArtifactKind::Maven => "Maven build",
        ArtifactKind::DotNet => ".NET build",
        ArtifactKind::CMake => "CMake build",
        ArtifactKind::WorktreeDir => "Worktree",
        ArtifactKind::Catalog | ArtifactKind::Other | ArtifactKind::ProjectFolder => "",
    };
    if !fixed.is_empty() {
        return fixed.to_string();
    }
    let class = match a.class {
        Class::Cache => "Cache",
        Class::Build => "Build output",
        Class::Dependency => "Dependencies",
        Class::Log => "Logs",
        Class::Personal => "Personal data",
    };
    match a.path.file_name() {
        Some(n) => format!("{class} ({})", n.to_string_lossy()),
        None => class.to_string(),
    }
}

// ───────────────────────────────── builds ──────────────────────────────────

/// The engine over the project root and its existing worktrees. Its warnings are Italian: one
/// `Note::EngineWarning` stands for all of them.
fn engine_reports(project: &Project, env: &Env, notes: &mut Vec<Note>) -> Vec<ProjectReport> {
    let cfg = EngineConfig {
        roots: scan_roots(project),
        container_roots: Vec::new(),
        inactive_days: xiox_app::default_settings().inactive_days,
        scan: ScanOptions::default(),
        now_ms: env.now_ms,
    };
    let sources: Vec<&dyn SessionSource> = env.sessions.iter().map(|s| s as &dyn SessionSource).collect();
    let res = xiox_engine::analyze(&cfg, &xiox_scanner::DefaultScanner, None, &sources, &GitCli);
    if !res.warnings.is_empty() {
        notes.push(Note::EngineWarning);
    }
    res.reports
}

/// Level of a build folder as if the project were inactive. The engine's `assess`
/// (`xiox_engine`, private) sets `artifact.level` from `class.base_level()`, then `Caution` when
/// git tracks it, it is not verified, or its name is ambiguous and git does not ignore it; the
/// project's activity only decides `preselected`, never `level`. So the engine's level already
/// is that recomputation; the unverified rule is re-applied here so a scanner placeholder can
/// never come out stronger than the rules allow.
fn build_level(a: &Artifact) -> Level {
    if !a.verified || a.level == xiox_model::Level::Caution {
        Level::Caution
    } else {
        Level::from(a.level)
    }
}

pub(crate) fn builds(project: &Project, reports: &[ProjectReport], opts: &Options) -> Vec<Item> {
    let roots: Vec<String> = scan_roots(project).iter().map(|r| path_key(r)).collect();
    let mut out: Vec<Item> = Vec::new();
    for r in reports.iter().filter(|r| within_any(&r.root, &roots)) {
        let blocked: Vec<Block> = match r.status {
            ProjectStatus::InUse => vec![Block::LiveSession],
            ProjectStatus::Unreachable => vec![Block::Unreachable],
            _ => Vec::new(),
        };
        for a in r.artifacts.iter().filter(|a| a.kind != ArtifactKind::WorktreeDir) {
            let key = path_key(&a.path);
            if out.iter().any(|i| i.key == key) {
                continue;
            }
            out.push(Item {
                key,
                category: Category::Builds,
                path: Some(normalize_path(&a.path)),
                bytes: opts.measure.then(|| a.size.effective_bytes()),
                level: build_level(a),
                risks: Vec::new(),
                identity: None,
                blocked: blocked.clone(),
                why: Why::CatalogFolder { label_en: label_en(a) },
                target: Target::Dir { kind: a.kind },
                provenance: None,
            });
        }
    }
    out
}

// ──────────────────────────────── worktrees ────────────────────────────────

/// A live session record that works at or inside `dir`.
pub(crate) fn live_session_in(dir: &Path, env: &Env) -> bool {
    let k = [path_key(dir)];
    env.sessions.iter().flat_map(|p| p.loaded.items.iter()).any(|s| s.live && within_any(&s.project_path, &k))
}

/// A live session in `dir`: an engine report at or inside it is `InUse`, or a live session
/// record works there (a worktree without build folders has no engine report).
fn live_in(dir: &Path, reports: &[ProjectReport], env: &Env) -> bool {
    let k = [path_key(dir)];
    reports.iter().any(|r| r.status == ProjectStatus::InUse && within_any(&r.root, &k)) || live_session_in(dir, env)
}

pub(crate) fn worktrees(
    project: &Project,
    entries: &[WorktreeEntry],
    reports: &[ProjectReport],
    env: &Env,
    opts: &Options,
    notes: &mut Vec<Note>,
) -> Vec<Item> {
    let mut out = Vec::new();
    for e in entries.iter().filter(|e| !e.is_main) {
        let path = normalize_path(&e.path);
        if e.prunable {
            notes.push(Note::PrunableWorktree { path });
            continue;
        }
        let mut blocked = Vec::new();
        if e.locked {
            blocked.push(Block::WorktreeLocked);
        }
        if GitCli.state(&path).dirty != Some(false) {
            blocked.push(Block::DirtyGit);
        }
        // Its commits are only on the branch checked out here: `git worktree remove` keeps the branch, so nothing is
        // lost, but the person decides (caution). On a detached HEAD, or when git cannot tell, they would be lost.
        let kept = xiox_git::head_kept_elsewhere(&path);
        let own_branch = kept == Some(false) && e.branch.is_some();
        if kept != Some(true) && !own_branch {
            blocked.push(Block::UnpushedCommits);
        }
        if live_in(&path, reports, env) {
            blocked.push(Block::LiveSession);
        }
        out.push(Item {
            key: path_key(&path),
            category: Category::Worktrees,
            bytes: opts.measure.then(|| xiox_cleaner::measure_dir(&path).effective_bytes()),
            level: if blocked.is_empty() && !own_branch { Level::Recommended } else { Level::Caution },
            risks: Vec::new(),
            identity: crate::identity::folder_id(&path),
            blocked,
            why: Why::LinkedWorktree {
                branch: e.branch.clone(),
                head: e.head.clone(),
                own_commits: if own_branch { xiox_git::own_commits(&path) } else { None },
            },
            target: Target::Worktree { repo: project.root.clone() },
            path: Some(path),
            provenance: None,
        });
    }
    out
}

// ──────────────────────────────── sessions ─────────────────────────────────

/// Archived sessions whose working folder is the project or one of its worktrees (also a
/// worktree whose folder is gone: the session still belongs to the project).
fn sessions(project: &Project, entries: &[WorktreeEntry], env: &Env) -> Vec<Item> {
    let mut roots = vec![path_key(&project.root)];
    roots.extend(entries.iter().filter(|e| !e.is_main).map(|e| path_key(&e.path)));
    env.archived
        .iter()
        .filter(|s| s.cwd.as_deref().is_some_and(|c| within_any(c, &roots)))
        .map(|s| Item {
            key: format!("session:{}:{}", agent_slug(s.agent), s.id),
            category: Category::Sessions,
            path: None,
            bytes: Some(s.bytes),
            level: Level::Optional,
            risks: Vec::new(),
            identity: None,
            blocked: if s.blocked.is_some() { vec![Block::SessionLocked] } else { Vec::new() },
            why: Why::ArchivedSession { agent: s.agent, title: s.title.clone() },
            target: Target::Session { agent: s.agent, id: s.id.clone() },
            provenance: None,
        })
        .collect()
}

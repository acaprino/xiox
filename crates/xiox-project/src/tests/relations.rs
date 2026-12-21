//! `analyze_relations` (worktrees and copies of one repository) and `keep_once`.

use super::fixtures::*;
use crate::*;
use xiox_model::RemoveMode;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

/// base/proj (a repository with a plain `target` folder), a worktree far from it, a clone elsewhere, and beside it a folder
/// without git named after it.
struct World {
    _t: tempfile::TempDir,
    proj: PathBuf,
    wt: PathBuf,
    copy: PathBuf,
    old: PathBuf,
}

fn world() -> World {
    let (t, base) = tmp();
    let proj = repo(&base.join("proj"));
    rust_build(&proj, 1000);
    let wt = worktree(&proj, &base.join("far").join("proj-wt"), "feature");
    let copy = clone(&proj, &base.join("elsewhere").join("copy"));
    let old = base.join("proj-old");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("notes.txt"), "old").unwrap();
    World { _t: t, proj, wt, old: canon(&old), copy }
}

fn input() -> RelationsInput<'static> {
    // The clock of the fixtures, two days ahead: nothing made by the test is recent activity.
    RelationsInput { sessions: &[], sessions_failed: false, now_ms: env().now_ms, index: None, content: &[], worktrees: true }
}

#[test]
fn relations_list_worktrees_and_copies_and_nothing_else() {
    let w = world();
    let content = [
        ContentCopy { folder: w.old.clone(), repo: w.proj.clone(), sampled: 20, found: 18 },
        ContentCopy { folder: w.wt.clone(), repo: w.copy.clone(), sampled: 20, found: 20 },
    ];
    let scan = analyze_relations(&w.proj, &[w.copy.clone()], &RelationsInput { content: &content, ..input() }).unwrap();
    let cats: HashSet<Category> = scan.items.iter().map(|i| i.category).collect();
    assert_eq!(cats, HashSet::from([Category::Worktrees, Category::Copies, Category::Named]), "{:?}", scan.items);
    let has = |cat: Category, p: &PathBuf| scan.items.iter().any(|i| i.category == cat && i.path.as_ref() == Some(p));
    assert!(has(Category::Worktrees, &w.wt), "a worktree outside the folder: {:?}", scan.items);
    assert!(has(Category::Copies, &w.copy), "a copy far away, given as known: {:?}", scan.items);
    let named: Vec<&Item> = scan.items.iter().filter(|i| i.category == Category::Named).collect();
    assert_eq!(named.len(), 1, "this repository's only: {named:?}");
    assert_eq!((named[0].path.as_ref(), &named[0].why), (Some(&w.old), &Why::SameContent { sampled: 20, found: 18 }));
    assert!(named[0].risks.contains(&Risk::NoGit) && named[0].level == Level::Danger, "nothing keeps what only it holds: {named:?}");
    assert_eq!(scan.search, SearchMode::ParentOnly);
    assert!(scan.history.is_none());
    assert!(scan.branches.is_empty());
}

#[test]
fn a_folder_is_not_listed_for_its_name() {
    let w = world();
    // Its own first commit: two made by `repo` in the same second are the same one.
    let tools = w.proj.with_file_name("proj-tools");
    fs::create_dir_all(&tools).unwrap();
    git(&tools, &["init", "-q", "-b", "main"]);
    commit(&tools, "tools.md");
    let scan = analyze_relations(&w.proj, std::slice::from_ref(&tools), &input()).unwrap();
    let listed: Vec<&PathBuf> = scan.items.iter().filter_map(|i| i.path.as_ref()).collect();
    assert!(!listed.contains(&&w.old) && !listed.contains(&&tools), "{:?}", scan.items);
}

#[test]
fn an_indexed_scan_never_rediscovers_siblings_outside_the_supplied_candidates() {
    let w = world();
    let sibling = clone(&w.proj, &w.proj.with_file_name("sibling"));
    let index = RepoIndex::build(&[w.proj.clone(), sibling.clone()]);
    let input = RelationsInput { index: Some(&index), ..input() };
    let empty = analyze_relations(&w.proj, &[], &input).unwrap();
    assert!(!empty.items.iter().any(|i| i.category == Category::Copies));
    let scan = analyze_relations(&w.proj, &[sibling], &input).unwrap();
    assert_eq!(scan.items.iter().filter(|i| i.category == Category::Copies).count(), 1);
}

#[test]
fn a_relations_scan_round_trips_through_select_and_clean_dry_run() {
    let w = world();
    // The real clock, the one `clean` checks again with: the copy made a moment ago is recent activity, so `danger`, and
    // it goes only with its own confirmation, as the desktop will ask for it.
    let input = RelationsInput { sessions: &[], sessions_failed: false, now_ms: xiox_app::now_ms(), index: None, content: &[], worktrees: true };
    let scan = analyze_relations(&w.proj, &[w.copy.clone()], &input).unwrap();
    let listed = scan.items.iter().find(|i| i.path.as_ref() == Some(&w.copy)).unwrap();
    assert_eq!(listed.level, Level::Danger, "{listed:?}");
    let req = CleanRequest { categories: vec![], include: vec![w.copy.clone()], confirm_danger: vec![w.copy.clone()], mode: RemoveMode::Recycle };
    let chosen = select(&scan, &req).unwrap();
    let out = clean_without_sessions(&scan, &chosen, RemoveMode::Recycle, true, &[]);
    let item = out.items.iter().find(|o| o.path.as_ref() == Some(&w.copy)).unwrap();
    assert!(!matches!(item.outcome, Outcome::Skipped { .. }), "the copy is found again, not skipped as changed: {:?}", item.outcome);
    assert!(w.copy.exists(), "a dry run removes nothing");
}

#[test]
fn a_relations_scan_round_trips_for_a_caution_copy_and_a_worktree() {
    let w = world();
    // Three days old: no recent activity with the real clock that `clean` checks again with.
    let old = xiox_app::now_ms() - 3 * 24 * 60 * 60 * 1000;
    for dir in [&w.copy, &w.wt] {
        set_times(dir, None, old);
    }
    let input = RelationsInput { sessions: &[], sessions_failed: false, now_ms: xiox_app::now_ms(), index: None, content: &[], worktrees: true };
    let scan = analyze_relations(&w.proj, &[w.copy.clone()], &input).unwrap();
    let level = |p: &PathBuf| scan.items.iter().find(|i| i.path.as_ref() == Some(p)).unwrap().level;
    assert_eq!((level(&w.copy), level(&w.wt)), (Level::Caution, Level::Recommended));
    let req = CleanRequest {
        categories: vec![],
        include: vec![w.copy.clone(), w.wt.clone()],
        confirm_danger: vec![],
        mode: RemoveMode::Recycle,
    };
    let chosen = select(&scan, &req).unwrap();
    let out = clean_without_sessions(&scan, &chosen, RemoveMode::Recycle, true, &[]);
    for p in [&w.copy, &w.wt] {
        let item = out.items.iter().find(|o| o.path.as_ref() == Some(p)).unwrap();
        assert!(matches!(item.outcome, Outcome::Removed { .. }), "{} was not taken: {:?}", p.display(), item.outcome);
        assert!(p.exists(), "a dry run removes nothing");
    }
}

#[test]
fn the_index_identity_wins_over_asking_git() {
    let w = world();
    // An index that says the copy is another repository: classify must believe it, not git.
    let mut index = RepoIndex::build(&[w.proj.clone(), w.copy.clone()]);
    let copy = index.repos.iter_mut().find(|r| r.root == w.copy).unwrap();
    copy.root_commits = vec!["not-the-same".into()];
    copy.origin = None;
    let input = RelationsInput { sessions: &[], sessions_failed: false, now_ms: env().now_ms, index: Some(&index), content: &[], worktrees: true };
    let scan = analyze_relations(&w.proj, &[w.copy.clone()], &input).unwrap();
    assert!(!scan.items.iter().any(|i| i.category == Category::Copies && i.path.as_ref() == Some(&w.copy)), "{:?}", scan.items);
}

#[test]
fn a_candidate_the_index_does_not_hold_is_not_a_copy() {
    let w = world();
    // The index knows the project only: the copy, even given as known, is not asked about.
    let index = RepoIndex::build(&[w.proj.clone()]);
    let input = RelationsInput { sessions: &[], sessions_failed: false, now_ms: env().now_ms, index: Some(&index), content: &[], worktrees: false };
    let scan = analyze_relations(&w.proj, &[w.copy.clone()], &input).unwrap();
    assert!(!scan.items.iter().any(|i| i.category == Category::Copies), "{:?}", scan.items);
    assert!(!scan.items.iter().any(|i| i.category == Category::Worktrees), "worktrees only when asked: {:?}", scan.items);
}

// ───────────────────────────── keep_once ─────────────────────────────

fn listed(cat: Category, path: &str) -> Item {
    let p = PathBuf::from(path);
    Item {
        key: xiox_model::path_key(&p),
        category: cat,
        path: Some(p),
        bytes: Some(1),
        level: Level::Caution,
        risks: Vec::new(),
        identity: None,
        blocked: Vec::new(),
        why: match cat {
            Category::Worktrees => Why::LinkedWorktree { branch: None, head: None, own_commits: None },
            Category::Copies => Why::SameRepository { shared_root_commit: true, same_origin: false, has_own_work: Some(false) },
            _ => Why::NameOnly,
        },
        target: Target::Dir { kind: xiox_model::ArtifactKind::ProjectFolder },
        provenance: None,
    }
}

fn scan_at(root: &str, items: Vec<Item>) -> ProjectScan {
    let root = PathBuf::from(root);
    ProjectScan {
        schema: SCHEMA,
        project: Project {
            name: root.file_name().unwrap().to_string_lossy().into_owned(),
            root,
            is_repo: true,
            origin: None,
            worktrees: Vec::new(),
        },
        items,
        branches: Vec::new(),
        notes: Vec::new(),
        history: None,
        search: SearchMode::ParentOnly,
        scanned_at_ms: 0,
        elapsed_ms: 0,
    }
}

fn paths(scan: &ProjectScan) -> Vec<String> {
    scan.items.iter().map(|i| i.path.as_ref().unwrap().display().to_string()).collect()
}

fn keys(roots: &[&str]) -> HashSet<String> {
    roots.iter().map(|r| xiox_model::path_key(std::path::Path::new(r))).collect()
}

#[test]
fn keep_once_leaves_each_folder_in_one_scan() {
    // The scan that is not a reference comes first: only the reference rank can give the copy to the reference.
    let mut scans = vec![
        scan_at(r"D:\q\supads", vec![listed(Category::Copies, r"D:\x\supads-copy")]),
        scan_at(r"D:\p\supads", vec![listed(Category::Copies, r"D:\x\supads-copy"), listed(Category::Named, r"D:\p\supads-work")]),
        scan_at(r"D:\x\supads-copy", vec![listed(Category::Copies, r"D:\p\supads")]),
        scan_at(r"D:\p\supads-studio", vec![listed(Category::Named, r"D:\p\supads-studio-old")]),
    ];
    keep_once(&mut scans, &keys(&[r"D:\p\supads"]));
    assert!(paths(&scans[0]).is_empty(), "the reference's scan keeps the copy");
    assert_eq!(paths(&scans[1]), [r"D:\x\supads-copy", r"D:\p\supads-work"]);
    assert!(paths(&scans[2]).is_empty(), "the reference is never a copy");
    assert_eq!(paths(&scans[3]), [r"D:\p\supads-studio-old"]);
}

#[test]
fn a_folder_that_is_named_here_and_a_copy_there_stays_a_copy() {
    let mut scans = vec![
        scan_at(r"D:\p\supads", vec![listed(Category::Named, r"D:\p\supads-x")]),
        scan_at(r"D:\q\other", vec![listed(Category::Copies, r"D:\p\supads-x")]),
    ];
    keep_once(&mut scans, &HashSet::new());
    assert!(paths(&scans[0]).is_empty());
    assert_eq!(paths(&scans[1]), [r"D:\p\supads-x"]);
    assert_eq!(scans[1].items[0].category, Category::Copies);
}

#[test]
fn a_folder_named_after_two_projects_goes_to_the_longer_name() {
    let mut scans = vec![
        scan_at(r"D:\p\supads", vec![listed(Category::Named, r"D:\p\supads-work-build")]),
        scan_at(r"D:\p\supads-work", vec![listed(Category::Named, r"D:\p\supads-work-build")]),
    ];
    keep_once(&mut scans, &HashSet::new());
    assert!(paths(&scans[0]).is_empty());
    assert_eq!(paths(&scans[1]), [r"D:\p\supads-work-build"]);
}

#[test]
fn a_worktree_listed_as_a_copy_elsewhere_stays_a_worktree() {
    let mut scans = vec![
        scan_at(r"D:\p\supads", vec![listed(Category::Copies, r"D:\w\clone-wt")]),
        scan_at(r"D:\x\clone", vec![listed(Category::Worktrees, r"D:\w\clone-wt")]),
    ];
    keep_once(&mut scans, &keys(&[r"D:\p\supads"]));
    assert!(paths(&scans[0]).is_empty(), "never removed as a folder: git would keep a broken registration");
    assert_eq!(paths(&scans[1]), [r"D:\w\clone-wt"]);
    assert_eq!(scans[1].items[0].category, Category::Worktrees);
}

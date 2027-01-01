use super::hints::Hints;
use super::scan::{
    scan, scan_filtered, CoveredPaths, DriveScanPrefs, File, Group, Kind, Limits, Scan, Search,
};
use super::{
    clean_selected, guard, row as drive_row, DriveCleaned, DriveCleanedItem, DriveJob,
    MAX_SHOWN_GROUPS,
};
use crate::cleanup::{
    apply_drive_cleaned, CleanEnd, CleanJob, CleanMsg, CleanView, CleanupState, CleanupWorkers,
    Timing, DRIVE_SCAN_GROUP,
};
use crate::confirmations::Confirmations;
use crate::notify::{NoNotifier, Outbox};
use crate::view::{Check, DriveScanKind, OptionView, RowKind, Tone};
use std::fs;
use std::path::PathBuf;
use std::sync::{atomic::AtomicBool, Arc};
use std::time::{Duration, Instant};
use xiox_app::prefs::Store;
use xiox_rules::{Env, Guard};

/// Hermetic worker that runs only the real full-disk scan and clean stages against the injected
/// temp roots, without touching host categories or rules.
fn drive_only_job(job: CleanJob, out: Outbox<CleanMsg>) {
    match job.drive_scan {
        Some(DriveJob::Analyze {
            roots,
            prefs,
            limits,
        }) => {
            let roots = roots.unwrap_or_default();
            let found = scan_filtered(
                &roots,
                &guard(),
                &job.cancel,
                limits,
                prefs,
                &CoveredPaths::default(),
                |_, _| {},
            );
            out.send(CleanMsg::DriveScanned(found));
        }
        Some(DriveJob::Clean { groups }) => {
            let cleaned = clean_selected(&groups, &job.cancel, |_, _| {});
            out.send(CleanMsg::DriveCleaned(cleaned));
        }
        None => {}
    }
    out.send(CleanMsg::Done);
}

fn state_for(root: PathBuf) -> CleanupState {
    let mut state = CleanupState::with(
        Vec::new(),
        Vec::new(),
        CleanupWorkers {
            job: drive_only_job,
        },
    )
    .with_drive_roots(vec![root]);
    state.clean_sel.fill(false);
    state
}

fn wait_idle(state: &mut CleanupState) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.busy() && Instant::now() < deadline {
        state.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!state.busy(), "cleanup worker did not finish in time");
}

#[test]
fn global_scan_groups_files_and_keeps_conversation_data_read_only() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for (name, contents) in [
        ("remote-app/events.log.1", "log"),
        ("remote-app/session.tmp", "temporary"),
        ("remote-app/settings.json", "settings"),
        ("scratch/tmp/pytest/result.txt", "test output"),
        ("workspace/.cache/engine/blob", "cache"),
        ("workspace/GPUCache/index", "browser cache"),
        ("workspace/GPUCache/settings.bak", "backup"),
        ("workspace/GPUCache/state_backup/blob", "retained state"),
        ("webapp/Service Worker/CacheStorage/response", "offline content"),
        ("MSTeams_8wekyb3d8bbwe/LocalCache/Microsoft/MSTeams/EBWebView/WV2Profile_tfw/Service Worker/CacheStorage/index", "teams cache"),
        ("workspace/.git/cache/a.tmp", "git data"),
        (
            ".gemini/antigravity/conversations/thread.db",
            "conversation",
        ),
        ("app/sessions/activity.log", "session"),
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    let guard = Guard::new(&Env::default());
    let found = scan(
        &[root.to_path_buf()],
        &guard,
        &AtomicBool::new(false),
        Limits::DEFAULT,
        |_, _| {},
    );
    let paths = found
        .groups
        .iter()
        .map(|g| (g.folder.as_path(), g.kind, g.count))
        .collect::<Vec<_>>();
    for (path, kind) in [
        ("remote-app", Kind::Logs),
        ("remote-app", Kind::Temporary),
        ("scratch/tmp/pytest", Kind::Temporary),
        ("workspace/.cache/engine", Kind::Cache),
        ("workspace/GPUCache", Kind::Cache),
        ("workspace/GPUCache", Kind::Backup),
        ("workspace/GPUCache/state_backup", Kind::Backup),
        ("webapp/Service Worker/CacheStorage", Kind::WebData),
        ("MSTeams_8wekyb3d8bbwe/LocalCache/Microsoft/MSTeams/EBWebView/WV2Profile_tfw/Service Worker/CacheStorage", Kind::Cache),
        (".gemini/antigravity/conversations", Kind::AppData),
        ("app/sessions", Kind::History),
    ] {
        assert!(
            paths.contains(&(root.join(path).as_path(), kind, 1)),
            "{path}: {paths:?}"
        );
    }
    assert_eq!(found.groups.len(), 11);
    let admitted = found
        .groups
        .iter()
        .flat_map(|group| &group.files)
        .map(|file| file.path.file_name().unwrap().to_string_lossy())
        .collect::<Vec<_>>();
    assert_eq!(admitted.len(), 4);
    assert!(["events.log.1", "session.tmp", "index"]
        .iter()
        .all(|wanted| admitted.iter().any(|name| name.as_ref() == *wanted)));
    let history = found
        .groups
        .iter()
        .find(|g| g.kind == Kind::AppData)
        .unwrap();
    assert!(history.files.is_empty());
    assert!(root.join("remote-app/settings.json").is_file());
}

#[test]
fn scan_filtered_respects_selected_types_and_deduplicates_covered_paths() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for (name, contents) in [
        ("app/one.tmp", "tmp"),
        ("app/covered.tmp", "already in catalog"),
        ("app/one.log", "log"),
        ("covered-dir/two.log", "inside covered dir"),
        ("workspace/GPUCache/index", "cache"),
        ("app/old.bak", "backup"),
        ("app/sessions/a.log", "session"),
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    let mut covered = CoveredPaths::default();
    covered.insert(&root.join("app/covered.tmp"));
    covered.insert(&root.join("covered-dir"));

    let guard = Guard::new(&Env::default());
    let default_found = scan_filtered(
        &[root.to_path_buf()],
        &guard,
        &AtomicBool::new(false),
        Limits::DEFAULT,
        DriveScanPrefs::default(),
        &covered,
        |_, _| {},
    );
    let kinds: Vec<Kind> = default_found.groups.iter().map(|g| g.kind).collect();
    assert!(kinds.contains(&Kind::Temporary));
    assert!(kinds.contains(&Kind::Logs));
    assert!(kinds.contains(&Kind::Cache));
    assert!(
        !kinds.contains(&Kind::Backup) && !kinds.contains(&Kind::History),
        "review-only kinds stay off by default: {kinds:?}"
    );
    let files: Vec<PathBuf> = default_found
        .groups
        .iter()
        .flat_map(|g| &g.files)
        .map(|f| f.path.clone())
        .collect();
    assert!(files.contains(&root.join("app/one.tmp")));
    assert!(files.contains(&root.join("app/one.log")));
    assert!(!files.contains(&root.join("app/covered.tmp")));
    assert!(!files.contains(&root.join("covered-dir/two.log")));

    let only_temp = DriveScanPrefs {
        enabled: true,
        temporary: true,
        logs: false,
        caches: false,
        disk_sage: false,
        review_only: false,
    };
    let temp_found = scan_filtered(
        &[root.to_path_buf()],
        &guard,
        &AtomicBool::new(false),
        Limits::DEFAULT,
        only_temp,
        &covered,
        |_, _| {},
    );
    assert_eq!(temp_found.groups.len(), 1);
    assert_eq!(temp_found.groups[0].kind, Kind::Temporary);
}

#[test]
fn overflow_folders_remain_visible_without_review_and_storage_includes_verified_files() {
    let dir = tempfile::tempdir().unwrap();
    write_tree(dir.path(), &[("a/one.log", b"xx"), ("b/two.log", b"yy")]);
    let roots = [dir.path().to_path_buf()];
    let scan = scan_filtered(&roots, &guard(), &AtomicBool::new(false),
        Limits { files_per_root: 1 }, DriveScanPrefs::default(), &CoveredPaths::default(), |_, _| {});
    assert_eq!(scan.groups.len(), 2);
    assert_eq!(scan.groups.iter().filter_map(|g| g.limited_bytes).sum::<u64>(), 2);
    let mut state = state_for(roots[0].clone());
    state.drive_found = scan;
    state.drive_ran = true;
    state.clean_view = CleanView::Analyzed;
    state.clean_end = Some(CleanEnd::Done);
    let matches = state.preview_in(dir.path()).unwrap();
    assert_eq!((matches.len(), matches[0].files, matches[0].bytes), (1, 1, 2));
}

#[test]
fn reaching_the_preview_limit_still_lists_other_drives_and_files() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    fs::write(first.path().join("one.log"), "x").unwrap();
    fs::write(first.path().join("two.log"), "y").unwrap();
    fs::write(second.path().join("one.tmp"), "z").unwrap();
    let roots = [first.path().to_path_buf(), second.path().to_path_buf()];
    let guard = Guard::new(&Env::default());
    let result = scan(
        &roots,
        &guard,
        &AtomicBool::new(false),
        Limits { files_per_root: 1 },
        |_, _| {},
    );
    assert_eq!(result.groups.iter().map(|g| g.count).sum::<u64>(), 3);
    assert_eq!(
        result.groups.iter().map(|g| g.files.len()).sum::<usize>(),
        2
    );
    assert!(result.limited);
}

#[test]
fn unified_cleanup_requires_current_selection_and_explicit_confirmation_for_drive_rows() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("old.log");
    fs::write(&path, "log").unwrap();
    let mut state = state_for(temp.path().to_path_buf());
    let notifier = Arc::new(NoNotifier);

    // One Analyze action in the bar, full-disk options in Options, All drives group visible before Analyze.
    let idle = state.view(false);
    assert!(idle.actions.iter().any(|a| a.id == "analyze"));
    assert!(!idle.actions.iter().any(|a| a.id == "openGlobal"));
    assert!(idle.nav.iter().any(|n| n.id == DRIVE_SCAN_GROUP));
    assert!(idle
        .options
        .iter()
        .any(|o| matches!(o, OptionView::Toggle { id, on: true, .. } if id == "driveScan")));
    assert!(idle
        .options
        .iter()
        .any(|o| matches!(o, OptionView::Toggle { id, on: false, .. } if id == "driveReviewOnly")));

    state.analyze(notifier.clone()).unwrap();
    wait_idle(&mut state);

    // Stale scan ids are refused; bulk select-all never ticks drive Caution rows.
    assert!(state.toggle("drive:0:0").is_err());
    assert!(state.toggle(DRIVE_SCAN_GROUP).is_err());
    let row = state
        .view(false)
        .rows
        .into_iter()
        .find(|r| r.id.starts_with("drive:"))
        .unwrap();
    assert_eq!(row.check, Check::Off);
    assert!(state.request_clean().is_err());

    state.toggle(&row.id).unwrap();
    // Even with a remembered confirmation store, drive items always open the dialog.
    let confirmed = Confirmations::in_memory();
    state
        .open_or_skip_confirm(notifier.clone(), &confirmed)
        .unwrap();
    let dialog = state.view(false).dialog.unwrap();
    assert!(dialog.permanent);
    assert!(dialog.remember.is_none());
    assert_eq!(dialog.ack, Some(false));
    assert!(state.set_remember(true).is_err());
    assert!(state.confirm(notifier.clone()).is_err());
    assert!(state.toggle(&row.id).is_err());

    state.close_confirm();
    assert_eq!(fs::read_to_string(path).unwrap(), "log");
}

#[test]
fn confirmed_unified_cleanup_preserves_new_changed_busy_and_unselected_files() {
    let temp = tempfile::tempdir().unwrap();
    let chosen = temp.path().join("chosen");
    let other = temp.path().join("other");
    fs::create_dir(&chosen).unwrap();
    fs::create_dir(&other).unwrap();
    let removed = chosen.join("old.log");
    let changed = chosen.join("changed.log");
    let busy = chosen.join("in-use.log");
    let added = chosen.join("new.log");
    let untouched = other.join("untouched.log");
    for path in [&removed, &changed, &busy, &untouched] {
        fs::write(path, "old").unwrap();
    }

    let mut state = state_for(temp.path().to_path_buf());
    let notifier = Arc::new(NoNotifier);
    state.analyze(notifier.clone()).unwrap();
    wait_idle(&mut state);

    let row = state
        .view(false)
        .rows
        .into_iter()
        .find(|r| r.id.starts_with("drive:") && r.name.ends_with("chosen"))
        .unwrap()
        .id;
    state.toggle(&row).unwrap();
    state.request_clean().unwrap();

    fs::write(&changed, "updated after the scan").unwrap();
    fs::write(&added, "new after the scan").unwrap();
    let writing = fs::OpenOptions::new().write(true).open(&busy).unwrap();

    state.set_ack(true).unwrap();
    state.confirm(notifier).unwrap();
    wait_idle(&mut state);

    let report = state.view(false).report.unwrap();
    assert_eq!(report.files, 1, "{:?}", report.failed);
    assert!(report.can_save);
    assert!(!removed.exists());
    for path in [&changed, &busy, &added, &untouched] {
        assert!(path.is_file(), "{path:?}");
    }
    drop(writing);
}

#[test]
fn all_files_in_a_large_drive_selection_can_be_reviewed_in_unified_confirm() {
    let temp = tempfile::tempdir().unwrap();
    for i in 0..51 {
        fs::write(temp.path().join(format!("{i:02}.log")), "log").unwrap();
    }

    let mut state = state_for(temp.path().to_path_buf());
    let notifier = Arc::new(NoNotifier);
    state.analyze(notifier).unwrap();
    wait_idle(&mut state);

    let row = state
        .view(false)
        .rows
        .into_iter()
        .find(|r| r.id.starts_with("drive:"))
        .unwrap()
        .id;
    state.toggle(&row).unwrap();
    state.request_clean().unwrap();

    let first = state.view(false).dialog.unwrap();
    assert_eq!(first.rows.len(), 50);
    assert!(first
        .buttons
        .iter()
        .any(|b| b.id == "nextFiles" && b.enabled));
    state.set_review_page(true).unwrap();
    let last = state.view(false).dialog.unwrap();
    assert_eq!(last.rows.len(), 1);
    assert!(!first.rows.contains(&last.rows[0]));
    state.set_review_page(false).unwrap();
    assert_eq!(state.view(false).dialog.unwrap().rows.len(), 50);
}

#[test]
fn drive_scan_options_persist_while_drive_row_selections_do_not() {
    let temp = tempfile::tempdir().unwrap();
    let pref_path = temp.path().join("pref.json");
    let scan_root = temp.path().join("scan");
    fs::create_dir(&scan_root).unwrap();
    fs::write(scan_root.join("extra.tmp"), "temp").unwrap();

    let mut state = state_for(scan_root).persisted(Store::at(pref_path.clone()));
    state.set_drive_type(DriveScanKind::Logs, false).unwrap();
    assert!(!state.drive_prefs.disk_sage);
    state.set_drive_type(DriveScanKind::DiskSage, true).unwrap();
    state
        .set_drive_type(DriveScanKind::ReviewOnly, true)
        .unwrap();
    state.set_drive_scan(false).unwrap();

    let reloaded = CleanupState::with(
        Vec::new(),
        Vec::new(),
        CleanupWorkers {
            job: drive_only_job,
        },
    )
    .persisted(Store::at(pref_path.clone()));
    assert!(!reloaded.drive_prefs.enabled);
    assert!(!reloaded.drive_prefs.logs);
    assert!(reloaded.drive_prefs.disk_sage);
    assert!(reloaded.drive_prefs.review_only);
    assert!(reloaded.drive_prefs.temporary);
    assert!(reloaded.drive_prefs.caches);

    // Selecting a discovered drive row never writes its id into pref.json.
    state.set_drive_scan(true).unwrap();
    state.analyze(Arc::new(NoNotifier)).unwrap();
    wait_idle(&mut state);
    let row = state
        .view(false)
        .rows
        .into_iter()
        .find(|r| r.id.starts_with("drive:"))
        .unwrap()
        .id;
    state.toggle(&row).unwrap();
    let raw = fs::read_to_string(&pref_path).unwrap();
    assert!(!raw.contains("drive:"));
}

#[test]
fn deselected_extensions_inside_matching_folders_are_excluded() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for (name, contents) in [
        ("app/tmp/sub/server.log", "log inside tmp"),
        ("app/tmp/sub/work.tmp", "tmp inside tmp"),
        ("app/GPUCache/app.log", "log inside cache"),
        ("app/GPUCache/index", "cache blob"),
        ("app/GPUCache/scratch.tmp", "tmp inside cache"),
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    let guard = Guard::new(&Env::default());
    let no_logs = DriveScanPrefs {
        enabled: true,
        temporary: true,
        logs: false,
        caches: true,
        disk_sage: false,
        review_only: false,
    };
    let found = scan_filtered(
        &[root.to_path_buf()],
        &guard,
        &AtomicBool::new(false),
        Limits::DEFAULT,
        no_logs,
        &CoveredPaths::default(),
        |_, _| {},
    );
    let names: Vec<String> = found
        .groups
        .iter()
        .flat_map(|g| &g.files)
        .map(|f| f.path.file_name().unwrap().to_string_lossy().to_string())
        .collect();
    assert!(names.contains(&"work.tmp".to_string()), "{names:?}");
    assert!(names.contains(&"index".to_string()), "{names:?}");
    assert!(
        !names.iter().any(|n| n.ends_with(".log")),
        "logs were disabled in Options: {names:?}"
    );

    let only_caches = DriveScanPrefs {
        enabled: true,
        temporary: false,
        logs: false,
        caches: true,
        disk_sage: false,
        review_only: false,
    };
    let cache_found = scan_filtered(
        &[root.to_path_buf()],
        &guard,
        &AtomicBool::new(false),
        Limits::DEFAULT,
        only_caches,
        &CoveredPaths::default(),
        |_, _| {},
    );
    let cache_names: Vec<String> = cache_found
        .groups
        .iter()
        .flat_map(|g| &g.files)
        .map(|f| f.path.file_name().unwrap().to_string_lossy().to_string())
        .collect();
    assert_eq!(cache_names, vec!["index".to_string()]);
}

#[test]
fn unselectable_groups_are_filtered_when_review_only_is_off_and_show_accurate_reasons_when_on() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for (name, contents) in [
        ("game/Cache/big.pak", "unrecognized cache blob"),
        ("pkg/__pycache__/mod.pyc", "bytecode"),
        ("app/ok.tmp", "removable"),
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    let guard = Guard::new(&Env::default());
    let without_review = scan_filtered(
        &[root.to_path_buf()],
        &guard,
        &AtomicBool::new(false),
        Limits::DEFAULT,
        DriveScanPrefs::default(),
        &CoveredPaths::default(),
        |_, _| {},
    );
    assert_eq!(without_review.groups.len(), 1);
    assert_eq!(without_review.groups[0].kind, Kind::Temporary);

    let with_review = scan_filtered(
        &[root.to_path_buf()],
        &guard,
        &AtomicBool::new(false),
        Limits::DEFAULT,
        DriveScanPrefs::all(),
        &CoveredPaths::default(),
        |_, _| {},
    );
    assert_eq!(with_review.groups.len(), 3);

    // Accurate reason for system-area vs unverified groups, and no duplicate reason inside `lines`.
    let sys_group = Group {
        folder: PathBuf::from(r"C:\ProgramData\Vendor"),
        kind: Kind::Logs,
        count: 2,
        bytes: 100,
        files: Vec::new(),
        system_area: true,
        unverified: 0,
        review: None,
        limited_bytes: None,
    };
    let sys_row = drive_row("drive:1:0".into(), &sys_group, false, true);
    assert!(sys_row
        .why
        .as_deref()
        .unwrap()
        .contains("Protected system location"));
    assert!(sys_row.lines.is_empty());

    let unverified_group = Group {
        folder: PathBuf::from(r"D:\Locked\Logs"),
        kind: Kind::Logs,
        count: 1,
        bytes: 50,
        files: Vec::new(),
        system_area: false,
        unverified: 1,
        review: None,
        limited_bytes: None,
    };
    let unverified_row = drive_row("drive:1:1".into(), &unverified_group, false, true);
    assert!(unverified_row
        .why
        .as_deref()
        .unwrap()
        .contains("could not verify"));
    assert!(unverified_row.lines.is_empty());
}

#[test]
fn covered_paths_canonicalizes_and_skips_covered_temp_trees() {
    let temp = tempfile::tempdir().unwrap();
    let user_temp = temp.path().join("Temp");
    let other = temp.path().join("Other");
    fs::create_dir_all(&user_temp).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(user_temp.join("recent.tmp"), "fresh").unwrap();
    fs::write(other.join("extra.tmp"), "outside temp").unwrap();

    let mut covered = CoveredPaths::default();
    covered.insert_dir(&user_temp);
    assert!(covered.contains(&user_temp));

    let found = scan_filtered(
        &[temp.path().to_path_buf()],
        &Guard::new(&Env::default()),
        &AtomicBool::new(false),
        Limits::DEFAULT,
        DriveScanPrefs::default(),
        &covered,
        |_, _| {},
    );
    assert_eq!(found.groups.len(), 1);
    assert_eq!(found.groups[0].folder, other);
}

#[test]
fn selected_drive_rows_beyond_200_cap_stay_visible_and_clear_on_select_all_false() {
    let total_groups = MAX_SHOWN_GROUPS + 5;
    let mut state = state_for(PathBuf::from(r"D:\Empty"));
    state.clean_view = CleanView::Analyzed;
    state.drive_scan_id = 1;
    state.drive_ran = true;
    state.drive_found = Scan {
        groups: (0..total_groups)
            .map(|i| {
                let bytes = (total_groups - i) as u64 * 10;
                let folder = PathBuf::from(format!(r"D:\Folders\dir_{i:03}"));
                let path = folder.join(format!("leftover-{i}.tmp"));
                Group {
                    folder,
                    kind: Kind::Temporary,
                    count: 1,
                    bytes,
                    files: vec![File {
                        path,
                        identity: format!("id-{i}"),
                        bytes,
                    }],
                    system_area: false,
                    unverified: 0,
                    review: None,
                    limited_bytes: None,
                }
            })
            .collect(),
        ..Scan::default()
    };

    // Search for the smallest folder (ranked beyond 200), tick it, then clear Search.
    let target_index = total_groups - 1;
    let target_id = format!("drive:1:{target_index}");
    state.set_search(&format!("LEFTOVER-{target_index}.tmp"));
    assert!(state.view(false).rows.iter().any(|r| r.id == target_id));
    state.set_search(&format!("dir_{target_index:03}"));
    assert!(state.view(false).rows.iter().any(|r| r.id == target_id));
    state.toggle(&target_id).unwrap();
    state.set_search("");

    let view = state.view(false);
    assert!(
        view.rows
            .iter()
            .any(|r| r.id == target_id && r.check == Check::On),
        "selected row beyond the 200 cap must stay visible after clearing search"
    );
    let nav_bytes = view
        .nav
        .iter()
        .find(|n| n.id == DRIVE_SCAN_GROUP)
        .unwrap()
        .bytes;
    let group_bytes = view
        .rows
        .iter()
        .find(|r| r.id == DRIVE_SCAN_GROUP)
        .unwrap()
        .bytes;
    assert_eq!(nav_bytes, group_bytes);

    state.select_all(false).unwrap();
    assert!(state.drive_selected.is_empty());
}

#[test]
fn mixed_confirmation_shows_drive_files_on_page_one_before_catalog_rows() {
    let mut state = state_for(PathBuf::from(r"D:\Empty"));
    state.clean_end = Some(CleanEnd::Done);
    state.clean_view = CleanView::Analyzed;
    state.drive_scan_id = 1;
    state.drive_ran = true;
    state.drive_found = Scan {
        groups: vec![Group {
            folder: PathBuf::from(r"D:\App"),
            kind: Kind::Logs,
            count: 1,
            bytes: 42,
            files: vec![File {
                path: PathBuf::from(r"D:\App\crash.log"),
                identity: "id".into(),
                bytes: 42,
            }],
            system_area: false,
            unverified: 0,
            review: None,
            limited_bytes: None,
        }],
        ..Scan::default()
    };
    state.toggle("drive:1:0").unwrap();
    state.request_clean().unwrap();
    state.confirm_rows = (0..55)
        .map(|i| (format!("Catalog item {i}"), "1 KB".into()))
        .collect();

    let dialog = state.view(false).dialog.unwrap();
    assert_eq!(dialog.rows.len(), 50);
    assert_eq!(dialog.rows[0].0, r"D:\App\crash.log");
}

#[test]
fn the_drive_filter_narrows_the_folders_and_keeps_what_is_ticked() {
    let folder = |path: &str| Group {
        folder: PathBuf::from(path),
        kind: Kind::Logs,
        count: 1,
        bytes: 42,
        files: vec![File {
            path: PathBuf::from(path).join("crash.log"),
            identity: "id".into(),
            bytes: 42,
        }],
        system_area: false,
        unverified: 0,
        review: None,
        limited_bytes: None,
    };
    let mut state = state_for(PathBuf::from(r"D:\Empty"));
    state.clean_end = Some(CleanEnd::Done);
    state.clean_view = CleanView::Analyzed;
    state.drive_scan_id = 1;
    state.drive_ran = true;
    state.drive_found = Scan {
        groups: vec![folder(r"C:\App"), folder(r"D:\App"), folder(r"\\?\d:\Other")],
        ..Scan::default()
    };
    let folders = |state: &CleanupState| -> Vec<String> {
        let mut ids: Vec<String> = state
            .view(false)
            .rows
            .iter()
            .filter(|row| row.id.starts_with("drive:"))
            .map(|row| row.id.clone())
            .collect();
        ids.sort();
        ids
    };

    let view = state.view(false);
    assert_eq!(view.drive, None);
    assert_eq!(
        view.drives.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
        ["C", "D"]
    );
    assert_eq!(folders(&state).len(), 3);

    state.toggle("drive:1:0").unwrap();
    state.set_drive(Some('d'));
    assert_eq!(state.view(false).drive, Some('D'));
    assert_eq!(folders(&state), ["drive:1:1", "drive:1:2"]);
    // Clearing the boxes of what is shown leaves the folder ticked on the drive that is not shown.
    state.toggle("drive:1:1").unwrap();
    state.select_all(false).unwrap();
    state.set_drive(None);
    assert_eq!(folders(&state).len(), 3);
    assert!(state.drive_selected.contains(&0));
    assert!(!state.drive_selected.contains(&1));

    // A drive the next analysis finds nothing on stays a choice while it is the chosen one.
    state.set_drive(Some('E'));
    assert!(folders(&state).is_empty());
    assert!(state.view(false).drives.iter().any(|d| d.id == "E"));
}

#[test]
fn disk_sage_reports_are_visible_but_never_selectable_even_by_row_id() {
    let mut state = state_for(PathBuf::from(r"D:\Empty"));
    state.set_drive_type(DriveScanKind::DiskSage, true).unwrap();
    state.clean_view = CleanView::Analyzed;
    state.drive_scan_id = 7;
    state.drive_ran = true;
    state.drive_found.groups.push(Group {
        folder: PathBuf::from(r"D:\OldScratch"),
        kind: Kind::Potential,
        count: 1,
        bytes: 42,
        files: Vec::new(),
        review: Some(super::disksage::Review {
            summary: "Check ownership".into(),
            examples: vec![r"D:\OldScratch\one.cache".into()],
        }),
        system_area: false,
        unverified: 0,
        limited_bytes: None,
    });
    let id = "drive:7:0";
    let row = state.view(false).rows.into_iter().find(|r| r.id == id).unwrap();
    assert!(!row.enabled);
    assert_eq!(row.check, Check::None);
    assert_eq!(row.why.as_deref(), Some("Check ownership"));
    assert_eq!(row.lines, [r"D:\OldScratch\one.cache"]);
    assert!(state.toggle(id).is_err());
    let _ = state.select_all(true);
    assert!(state.drive_selected.is_empty());
    state.set_drive_type(DriveScanKind::DiskSage, false).unwrap();
    assert!(!state.view(false).rows.iter().any(|r| r.id == id));
}

#[test]
fn disabling_drive_options_prunes_selections_and_hides_rows() {
    let mut state = state_for(PathBuf::from(r"D:\Empty"));
    state.clean_view = CleanView::Analyzed;
    state.drive_scan_id = 1;
    state.drive_ran = true;
    state.drive_found = Scan {
        groups: vec![
            Group {
                folder: PathBuf::from(r"D:\Logs"),
                kind: Kind::Logs,
                count: 1,
                bytes: 10,
                files: vec![File {
                    path: PathBuf::from(r"D:\Logs\a.log"),
                    identity: "a".into(),
                    bytes: 10,
                }],
                system_area: false,
                unverified: 0,
                review: None,
                limited_bytes: None,
            },
            Group {
                folder: PathBuf::from(r"D:\Temp"),
                kind: Kind::Temporary,
                count: 1,
                bytes: 10,
                files: vec![File {
                    path: PathBuf::from(r"D:\Temp\b.tmp"),
                    identity: "b".into(),
                    bytes: 10,
                }],
                system_area: false,
                unverified: 0,
                review: None,
                limited_bytes: None,
            },
        ],
        ..Scan::default()
    };
    state.toggle("drive:1:0").unwrap();
    state.toggle("drive:1:1").unwrap();

    state.set_drive_type(DriveScanKind::Logs, false).unwrap();
    assert!(!state.drive_selected.contains(&0));
    assert!(state.drive_selected.contains(&1));
    assert!(!state.view(false).rows.iter().any(|r| r.id == "drive:1:0"));

    state.set_drive_scan(false).unwrap();
    assert!(state.drive_selected.is_empty());
    assert!(!state
        .view(false)
        .rows
        .iter()
        .any(|r| r.id.starts_with("drive:")));
}

#[test]
fn cancelled_scan_panic_report_overflow_failures_and_corrupt_prefs_surface_honestly() {
    let mut state = state_for(PathBuf::from(r"D:\Empty"));
    state.hide_empty = false;
    state.clean_view = CleanView::Analyzed;
    state.drive_ran = true;
    state.drive_found = Scan {
        cancelled: true,
        ..Scan::default()
    };
    let cancelled_view = state.view(false);
    let status_row = cancelled_view
        .rows
        .iter()
        .find(|r| r.id == "drive-scan:status")
        .unwrap();
    assert_eq!(status_row.name, "Full-disk scan stopped early");
    // Cancelling before the drive scan starts also shows the stopped-early status.
    state.drive_ran = false;
    state.drive_found = Scan::default();
    state.clean_end = Some(CleanEnd::Cancelled);
    assert_eq!(
        state
            .view(false)
            .rows
            .iter()
            .find(|r| r.id == "drive-scan:status")
            .unwrap()
            .name,
        "Full-disk scan stopped early"
    );
    // Status row is excluded from the subtitle item count.
    let real_items = cancelled_view
        .rows
        .iter()
        .filter(|r| matches!(r.kind, RowKind::Item | RowKind::Child) && r.id != "drive-scan:status")
        .count();
    assert!(cancelled_view
        .subtitle
        .starts_with(&format!("{real_items} ")));

    // Worker panic before DriveCleaned reports chosen drive folders under skipped.
    let mut panic_state = state_for(PathBuf::from(r"D:\Empty"));
    panic_state.clean_view = CleanView::Cleaned;
    panic_state.clean_chosen.drive = vec![r"D:\App (Logs and diagnostics)".into()];
    panic_state.finish(true);
    let panic_report = panic_state.view(false).report.unwrap();
    assert!(panic_report
        .skipped
        .iter()
        .any(|line| line.item == r"D:\App (Logs and diagnostics)"
            && line.why.contains("internal error")));

    // >50 failed files include a summary line for the omitted count.
    let mut report = xiox_model::CleanReport::default();
    let dc = DriveCleaned {
        freed: 0,
        removed: 0,
        failed: (0..50)
            .map(|i| (PathBuf::from(format!(r"D:\App\{i}.log")), "in use".into()))
            .collect(),
        unreached: 0,
        items: vec![DriveCleanedItem {
            name: r"D:\App".into(),
            kind_label: "Logs and diagnostics",
            freed: 0,
            removed: 0,
            failed: 55,
            note: Some("in use".into()),
        }],
        by_kind: Vec::new(),
    };
    apply_drive_cleaned(&mut report, &dc);
    assert_eq!(report.failed.len(), 51);
    assert!(report.failed[50].1.contains("5 files not listed above"));

    // Corrupted pref.json falls back to defaults and surfaces an error notice in Options.
    let tmp = tempfile::tempdir().unwrap();
    let bad = tmp.path().join("pref.json");
    fs::write(&bad, "{ broken").unwrap();
    let loaded = state_for(tmp.path().to_path_buf()).persisted(Store::at(bad));
    assert!(loaded.drive_prefs.enabled);
    assert!(loaded
        .view(false)
        .options
        .iter()
        .any(|o| matches!(o, OptionView::Text { text, tone: Tone::Error, .. } if text.starts_with("Saved choices could not be loaded:"))));
}

/// The names of the files admitted for removal, sorted.
fn admitted(found: &Scan) -> Vec<String> {
    let mut names: Vec<String> = found
        .groups
        .iter()
        .flat_map(|group| &group.files)
        .map(|file| file.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn write_tree(root: &std::path::Path, files: &[(&str, &[u8])]) {
    for (name, contents) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
}

#[test]
fn a_database_journal_is_not_a_log_and_a_dump_is_told_by_its_content() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_tree(
        root,
        &[
            ("browser/Local Storage/leveldb/000003.log", b"journal"),
            ("browser/Local Storage/leveldb/CURRENT", b"MANIFEST-000001"),
            ("browser/Local Storage/leveldb/MANIFEST-000001", b"manifest"),
            ("search/edb.log", b"journal"),
            ("search/edb00001.log", b"journal"),
            ("search/edb.chk", b"checkpoint"),
            ("search/Windows.edb", b"store"),
            ("app/setup.log", b"a log"),
            // A folder named as a marker is no marker: only a file says a database is here.
            ("app/current/run.log", b"a log"),
            ("dumps/crash.dmp", b"MDMP\x93\xa7\0\0the rest"),
            ("dumps/kernel.dmp", b"PAGEDU64the rest"),
            ("dumps/export.dmp", b"\x03\x01EXPORT:V19.00"),
            ("dumps/short.dmp", b"MD"),
            ("downloads/setup.exe.crdownload", b"half a file"),
        ],
    );
    let found = scan(
        &[root.to_path_buf()],
        &Guard::new(&Env::default()),
        &AtomicBool::new(false),
        Limits::DEFAULT,
        |_, _| {},
    );
    assert_eq!(
        admitted(&found),
        ["crash.dmp", "kernel.dmp", "run.log", "setup.exe.crdownload", "setup.log"]
    );
    let downloads = found.groups.iter().find(|group| group.kind == Kind::Downloads).unwrap();
    assert_eq!((downloads.folder.as_path(), downloads.count), (root.join("downloads").as_path(), 1));
    assert!(
        found.groups.iter().all(|group| !group.folder.ends_with("leveldb") && !group.folder.ends_with("search")),
        "a database's folder is not listed for its journals"
    );

    // Unfinished downloads follow the choice of temporary files.
    let no_temporary = DriveScanPrefs { temporary: false, ..DriveScanPrefs::default() };
    let found = scan_filtered(
        &[root.to_path_buf()],
        &Guard::new(&Env::default()),
        &AtomicBool::new(false),
        Limits::DEFAULT,
        no_temporary,
        &CoveredPaths::default(),
        |_, _| {},
    );
    assert_eq!(admitted(&found), ["crash.dmp", "kernel.dmp", "run.log", "setup.log"]);
}

#[test]
fn with_an_index_only_the_folders_that_lead_somewhere_are_opened() {
    use xiox_disktree::Node;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_tree(
        root,
        &[
            ("keep/app/one.log", b"log"),
            ("home/GPUCache/blob", b"cache"),
            ("home/GPUCache/sub/blob2", b"cache"),
            ("skip/deep/two.log", b"written after the table was read"),
        ],
    );
    let dir = |parent: u32, name: &str| Node {
        parent,
        is_dir: true,
        reparse: false,
        name: Some(name.into()),
        size: 0,
        alloc: 0,
    };
    // What the drive's table said: 0 the root, 1 keep, 2 app (it holds a log), 3 home, 4 GPUCache, 5 sub, 6 skip,
    // 7 deep. It knows no wanted file under `skip`.
    let nodes = [
        dir(0, ""),
        dir(0, "keep"),
        dir(1, "app"),
        dir(0, "home"),
        dir(3, "GPUCache"),
        dir(4, "sub"),
        dir(0, "skip"),
        dir(6, "deep"),
    ];
    let guard = Guard::new(&Env::default());
    let cancel = AtomicBool::new(false);
    let covered = CoveredPaths::default();
    let hints = Hints::of_nodes(root, &nodes, &[2], DriveScanPrefs::all());
    let search = Search {
        guard: &guard,
        cancel: &cancel,
        limits: Limits::DEFAULT,
        prefs: DriveScanPrefs::all(),
        covered: &covered,
        hints: &hints,
    };
    let shares = std::cell::RefCell::new(Vec::new());
    let found = search.run(&[root.to_path_buf()], |share, _| shares.borrow_mut().push(share));
    assert_eq!(admitted(&found), ["blob", "blob2", "one.log"]);
    let effort = found.effort;
    assert_eq!(
        (effort.opened, effort.folders, effort.indexed, effort.roots, effort.checked),
        (6, 7, 1, 1, 3),
        "the root, keep, app, home, GPUCache and sub: never skip"
    );
    assert!(shares.borrow().iter().all(|share| (0.0..=1.0).contains(share)));

    // With no index every folder is opened, and the file the table did not know is found.
    let whole = scan(&[root.to_path_buf()], &guard, &cancel, Limits::DEFAULT, |_, _| {});
    assert_eq!(admitted(&whole), ["blob", "blob2", "one.log", "two.log"]);
    assert_eq!((whole.effort.opened, whole.effort.indexed, whole.effort.roots), (8, 0, 1));
}

#[test]
fn a_long_analysis_says_where_its_time_went() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("old.log"), "log").unwrap();
    let mut state = state_for(temp.path().to_path_buf());
    state.analyze(Arc::new(NoNotifier)).unwrap();
    wait_idle(&mut state);
    let told = |state: &CleanupState| {
        state
            .view(false)
            .notices
            .iter()
            .any(|notice| notice.tone == Tone::Info && notice.text.starts_with("The analysis took"))
    };
    // The figures are set by hand: how long a runner takes is not this test's matter.
    let long = Timing { elapsed: Duration::from_secs(61), catalog: Duration::from_secs(61), drives: None };
    state.analysis_timing = Some(Timing { elapsed: Duration::from_secs(1), catalog: Duration::from_secs(1), drives: None });
    assert!(!told(&state), "a short analysis says nothing");
    state.analysis_timing = Some(long);
    assert!(told(&state));
    // The next analysis starts with no figure of the last one.
    state.analyze(Arc::new(NoNotifier)).unwrap();
    wait_idle(&mut state);
    assert_ne!(state.analysis_timing.map(|timing| timing.total()), Some(long.total()));
}

#[test]
fn enabled_types_reach_files_inside_other_scopes_and_keep_unknown_files_out_of_totals() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_tree(
        root,
        &[
            ("app/Temp/rotate.log.2.gz", b"xx"),
            ("app/Cache/config.json", b"personal data"),
            ("app/Cache/old.log-20260322", b"abc"),
            ("app/Cache/history/events.log.1", b"history"),
            ("app/Temp/GPUCache/index", b"cache"),
            ("repo/.mypy_cache/3.12/one.data.json", b"data"),
            ("repo/.ruff_cache/0.8.5/9876543210", b"cache"),
            ("repo/.ruff_cache/0.8.5/readme", b"readme"),
            ("db/data.ldb", b"db"),
            ("db/data.log.2.gz", b"journal"),
        ],
    );
    let scan = |logs, caches| {
        scan_filtered(
            &[root.to_path_buf()],
            &Guard::new(&Env::default()),
            &AtomicBool::new(false),
            Limits::DEFAULT,
            DriveScanPrefs { temporary: false, logs, caches, ..DriveScanPrefs::default() },
            &CoveredPaths::default(),
            |_, _| {},
        )
    };
    let only_logs = scan(true, false);
    assert_eq!(admitted(&only_logs), ["old.log-20260322", "rotate.log.2.gz"]);
    let only_cache = scan(false, true);
    assert_eq!(admitted(&only_cache), ["9876543210", "index", "one.data.json"]);
    let all = scan(true, true);
    assert_eq!(all.groups.iter().map(|g| g.count).sum::<u64>(), 5);
    assert_eq!(all.groups.iter().map(|g| g.bytes).sum::<u64>(), 19);
}

#[test]
fn drive_bytecode_needs_source_during_both_scan_and_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let root = xiox_model::normalize_path(&dir.path().canonicalize().unwrap());
    write_tree(
        &root,
        &[
            ("pkg/one.py", b"source"),
            ("pkg/two.py", b"source"),
            ("pkg/__pycache__/one.cpython-312.pyc", b"one"),
            ("pkg/__pycache__/two.cpython-312.opt-1.pyc", b"two"),
            ("pkg/__pycache__/only.cpython-312.pyc", b"no source"),
            ("pkg/__pycache__/notes.txt", b"not bytecode"),
        ],
    );
    let found = scan_filtered(
        std::slice::from_ref(&root),
        &Guard::new(&Env::default()),
        &AtomicBool::new(false),
        Limits::DEFAULT,
        DriveScanPrefs::default(),
        &CoveredPaths::default(),
        |_, _| {},
    );
    assert_eq!(admitted(&found), ["one.cpython-312.pyc", "two.cpython-312.opt-1.pyc"]);
    fs::remove_file(root.join("pkg/two.py")).unwrap();
    let groups = found
        .groups
        .into_iter()
        .map(|g| super::CleanGroup { folder: g.folder, kind_label: g.kind.label(), files: g.files })
        .collect::<Vec<_>>();
    let result = clean_selected(&groups, &AtomicBool::new(false), |_, _| {});
    assert_eq!((result.removed, result.freed, result.failed.len()), (1, 3, 1));
    let cache = root.join("pkg/__pycache__");
    assert!(!cache.join("one.cpython-312.pyc").exists());
    for name in ["two.cpython-312.opt-1.pyc", "only.cpython-312.pyc", "notes.txt"] {
        assert!(cache.join(name).exists(), "{name}");
    }
}

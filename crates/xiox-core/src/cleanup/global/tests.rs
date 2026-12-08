use super::scan::{scan, scan_filtered, CoveredPaths, DriveScanPrefs, Kind, Limits};
use super::{clean_selected, guard, DriveJob};
use crate::cleanup::{CleanJob, CleanMsg, CleanupState, CleanupWorkers, DRIVE_SCAN_GROUP};
use crate::confirmations::Confirmations;
use crate::notify::{NoNotifier, Outbox};
use crate::view::{Check, DriveScanKind, OptionView};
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

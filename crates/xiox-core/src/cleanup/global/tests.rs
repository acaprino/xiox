use super::scan::{scan, Kind, Limits};
use super::Global;
use crate::notify::NoNotifier;
use crate::view::DriveSearchIntent;
use std::fs;
use std::sync::{atomic::AtomicBool, Arc};
use xiox_rules::{Env, Guard};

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
fn global_cleanup_requires_current_selection_and_explicit_confirmation() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("old.log");
    fs::write(&path, "log").unwrap();
    let scan = scan(
        &[temp.path().to_path_buf()],
        &Guard::new(&Env::default()),
        &AtomicBool::new(false),
        Limits::DEFAULT,
        |_, _| {},
    );
    let mut state = Global {
        scan_id: 3,
        scan: Arc::new(scan),
        visible: 10,
        ..Global::default()
    };
    let notifier = Arc::new(NoNotifier);
    let send = |state: &mut Global, intent| state.handle(intent, notifier.clone());
    assert!(send(
        &mut state,
        DriveSearchIntent::Toggle {
            row: "global:2:0".into()
        }
    )
    .is_err());
    assert!(send(&mut state, DriveSearchIntent::Review).is_err());
    let id = state.view().rows[0].id.clone();
    send(&mut state, DriveSearchIntent::Toggle { row: id }).unwrap();
    send(&mut state, DriveSearchIntent::Review).unwrap();
    let dialog = state.view().dialog.unwrap();
    assert!(dialog.permanent && dialog.remember.is_none());
    assert!(send(&mut state, DriveSearchIntent::Confirm).is_err());
    assert!(send(
        &mut state,
        DriveSearchIntent::Search {
            text: "different".into()
        }
    )
    .is_err());
    send(&mut state, DriveSearchIntent::Dismiss).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "log");
}

#[test]
fn confirmed_cleanup_preserves_new_changed_busy_and_unselected_files() {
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

    let preview = scan(
        &[temp.path().to_path_buf()],
        &Guard::new(&Env::default()),
        &AtomicBool::new(false),
        Limits::DEFAULT,
        |_, _| {},
    );
    let mut state = Global {
        scan_id: 1,
        scan: Arc::new(preview),
        visible: 10,
        ..Global::default()
    };
    let notifier = Arc::new(NoNotifier);
    let send = |state: &mut Global, intent| state.handle(intent, notifier.clone());
    let row = state
        .view()
        .rows
        .into_iter()
        .find(|r| r.name.ends_with("chosen"))
        .unwrap()
        .id;
    send(&mut state, DriveSearchIntent::Toggle { row }).unwrap();
    send(&mut state, DriveSearchIntent::Review).unwrap();
    fs::write(&changed, "updated after the scan").unwrap();
    fs::write(&added, "new after the scan").unwrap();
    let writing = fs::OpenOptions::new().write(true).open(&busy).unwrap();
    send(&mut state, DriveSearchIntent::SetAck { on: true }).unwrap();
    send(&mut state, DriveSearchIntent::Confirm).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while state.busy() && std::time::Instant::now() < deadline {
        state.poll();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let report = state.view().report.unwrap();
    assert_eq!(report.files, 1, "{:?}", report.failed);
    assert!(!removed.exists());
    for path in [&changed, &busy, &added, &untouched] {
        assert!(path.is_file(), "{path:?}");
    }
    drop(writing);
}

#[test]
fn all_files_in_a_large_selection_can_be_reviewed() {
    let temp = tempfile::tempdir().unwrap();
    for i in 0..51 {
        fs::write(temp.path().join(format!("{i:02}.log")), "log").unwrap();
    }
    let preview = scan(
        &[temp.path().to_path_buf()],
        &Guard::new(&Env::default()),
        &AtomicBool::new(false),
        Limits::DEFAULT,
        |_, _| {},
    );
    let mut state = Global {
        scan_id: 1,
        scan: Arc::new(preview),
        visible: 10,
        ..Global::default()
    };
    let notifier = Arc::new(NoNotifier);
    let send = |state: &mut Global, intent| state.handle(intent, notifier.clone());
    let row = state.view().rows[0].id.clone();
    send(&mut state, DriveSearchIntent::Toggle { row }).unwrap();
    send(&mut state, DriveSearchIntent::Review).unwrap();
    let first = state.view().dialog.unwrap().rows;
    assert_eq!(first.len(), 50);
    send(&mut state, DriveSearchIntent::ReviewPage { next: true }).unwrap();
    let last = state.view().dialog.unwrap().rows;
    assert_eq!(last.len(), 1);
    assert!(!first.contains(&last[0]));
}

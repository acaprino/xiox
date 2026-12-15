use super::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};
use xiox_model::normalize_path;
use xiox_rules::{Env, Guard};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    env: Env,
    guard: Guard,
    cancel: AtomicBool,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = normalize_path(&temp.path().canonicalize().unwrap());
        let root = home.join(r".claude\plugins");
        let env = Env(std::collections::HashMap::from([(
            "userprofile".to_owned(),
            home.display().to_string(),
        )]));
        let guard = Guard::new(&env);
        let fixture = Self {
            _temp: temp,
            root,
            env,
            guard,
            cancel: AtomicBool::new(false),
        };
        fixture.installed(&[]);
        fixture
    }

    fn ctx(&self) -> NativeCtx<'_> {
        NativeCtx {
            projects: None,
            env: &self.env,
            guard: &self.guard,
            cancel: &self.cancel,
        }
    }

    fn installed(&self, paths: &[PathBuf]) {
        let installs: Vec<_> = paths
            .iter()
            .map(|path| json!({"installPath": path}))
            .collect();
        write(
            &self.root.join("installed_plugins.json"),
            json!({"version": 2, "plugins": {"test@catalog": installs}}).to_string(),
        );
    }

    fn version(&self, name: &str, marker: &str) -> PathBuf {
        let path = self.root.join(r"cache\catalog\test").join(name);
        write(&path.join(".orphaned_at"), marker);
        write(&path.join("plugin.json"), "{}");
        path
    }

    fn marketplace(&self, name: &str) -> PathBuf {
        let path = self.root.join("marketplaces").join(name);
        write(&path.join(r".claude-plugin\marketplace.json"), "{}");
        write(&path.join(r".git\HEAD"), "ref: refs/heads/main");
        path
    }
}

fn write(path: &Path, contents: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

struct TestBin(PathBuf);

fn junction(link: &Path, target: &Path) {
    let status = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(normalize_path(link))
        .arg(normalize_path(target))
        .status()
        .unwrap();
    assert!(status.success());
}

fn release(package: &Path, version: &str) -> PathBuf {
    let target = "x86_64-pc-windows-msvc";
    let dir = package.join("releases").join(format!("{version}-{target}"));
    write(&dir.join("bin/codex.exe"), "exe");
    write(
        &dir.join("codex-package.json"),
        json!({
            "layoutVersion": 1, "version": version, "target": target,
            "variant": "codex", "entrypoint": "bin/codex.exe"
        })
        .to_string(),
    );
    dir
}

/// The daemon runs from the current release: its name must not hold the older ones.
#[test]
fn codex_release_is_in_use_only_by_a_process_running_from_it() {
    let old = Path::new(r"C:\Users\u\.codex\packages\standalone\releases\0.9.9-x86_64-pc-windows-msvc");
    let image = |path: &str| -> crate::rules::ProcessImage {
        let path = PathBuf::from(path);
        (path.file_name().unwrap().to_string_lossy().into_owned(), Some(path))
    };
    let current = image(r"C:\Users\u\.codex\packages\standalone\releases\0.10.0-x86_64-pc-windows-msvc\bin\codex.exe");
    let sibling = image(r"C:\Users\u\.codex\packages\standalone\releases\0.9.9-x86_64-pc-windows-msvc-old\bin\codex.exe");
    let inside = image(r"\\?\c:\users\U\.codex\packages\standalone\releases\0.9.9-x86_64-pc-windows-msvc\bin\helper.exe");
    let explorer = image(r"C:\Windows\explorer.exe");
    let unnamed = |name: &str| -> crate::rules::ProcessImage { (name.into(), None) };

    assert!(!codex::in_use(old, &[explorer.clone(), current.clone(), sibling], CODEX));
    assert!(codex::in_use(old, &[explorer.clone(), inside], CODEX));
    // Windows hides the image: a Codex name holds every release, another program none.
    assert!(codex::in_use(old, &[explorer.clone(), unnamed("Codex.EXE")], CODEX));
    assert!(!codex::in_use(old, &[explorer, current, unnamed("System")], CODEX));
    // A failed snapshot proves nothing.
    assert!(codex::in_use(old, &[], CODEX));
}

#[test]
fn codex_item_is_not_blocked_by_a_process_name() {
    let item = items().into_iter().find(|item| item.id == CODEX_ID).unwrap();
    assert!(item.running.is_empty());
}

#[test]
fn codex_respects_each_current_link_and_rechecks_it_before_recycling() {
    let f = Fixture::new();
    let root = Path::new(f.env.get("userprofile").unwrap()).join(r".codex\packages");
    let standalone = root.join("standalone");
    let daemon = root.join("app-server-daemon");
    let old = release(&standalone, "0.9.9");
    let current = release(&standalone, "0.10.0");
    let next = release(&standalone, "0.11.0");
    let invalid = release(&standalone, "0.8.0");
    write(&invalid.join("codex-package.json"), "{}");
    let active = release(&daemon, "0.9.9");
    release(&daemon, "0.10.0");
    for (package, selected) in [(&standalone, &current), (&daemon, &active)] {
        write(
            &package.join("auto-update-version"),
            selected.file_name().unwrap().to_str().unwrap(),
        );
        junction(&package.join("current"), selected);
    }
    let ctx = f.ctx();
    let found = analyze(&ctx, Kind::Codex);
    assert_eq!(found.count, 1, "{found:?}");
    assert_eq!(found.candidates[0].path, old);
    let bin = TestBin(f.root.join("fake-bin"));
    let busy = clean(&ctx, Kind::Codex, &found, &bin, &|_| true);
    assert_eq!(busy.removed, 0);
    assert!(busy.notes.iter().any(|n| n.contains("Codex is running from it")), "{:?}", busy.notes);
    fs::remove_dir(standalone.join("current")).unwrap();
    let unverified = analyze(&ctx, Kind::Codex);
    assert_eq!(unverified.count, 0);
    assert!(unverified.skipped > 0 && unverified.detail.iter().any(|d| d.contains("standalone")));
    junction(&standalone.join("current"), &old);
    assert_eq!(clean(&ctx, Kind::Codex, &found, &bin, &|_| false).removed, 0);
    assert!(old.exists() && next.exists() && active.exists() && invalid.exists());
}

#[test]
fn pnpm_store_warns_how_to_download_packages_again() {
    let store = items().into_iter().find(|item| item.id == PNPM_ID).unwrap();
    assert!(store.warning.unwrap().contains("pnpm install"));
}

#[test]
fn pnpm_in_local_app_data_requires_both_parts_and_rolls_back_on_cancellation() {
    let mut f = Fixture::new();
    let local = f.root.join("Local");
    f.env.0.insert("localappdata".into(), local.display().to_string());
    let ctx = f.ctx();
    let root = local.join(r"pnpm\store\v10");
    write(&root.join("files/ab").join("c".repeat(126)), "pkg");
    let paths = pnpm::stores(ctx.env, vec![]);
    assert_eq!(paths, [root.clone()]);
    assert_eq!(measure(&ctx, Kind::Pnpm, paths.clone()).count, 0);
    write(&root.join("index/ab").join(format!("{}-pkg@1.json", "d".repeat(62))), "{}");
    let found = measure(&ctx, Kind::Pnpm, paths);
    assert_eq!(found.count, 1);
    let bin = TestBin(f.root.join("bin"));
    let result = pnpm::recycle_pair(&root, &found.items[0], &ctx, &bin, &|| !root.join("files").exists());
    assert!(result.is_err());
    assert!(root.join("files").exists() && root.join("index").exists());
    assert!(!bin.0.exists());
    fs::create_dir(root.join("xiox-pnpm-123")).unwrap();
    let interrupted = measure(&ctx, Kind::Pnpm, vec![root]);
    assert_eq!(interrupted.count, 0);
    assert!(interrupted.detail[0].contains("xiox-pnpm-123"));
}

#[test]
fn pnpm_finds_home_and_drive_stores_without_touching_projects_or_unrelated_files() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let home = PathBuf::from(f.env.get("userprofile").unwrap());
    let drive = home.join("drive");
    for root in [&home, &drive] {
        let store = root.join(r".pnpm-store\v10");
        write(&store.join("files/ab").join("c".repeat(126)), "pkg");
        write(
            &store
                .join("index/ab")
                .join(format!("{}-pkg@1.json", "d".repeat(62))),
            "{}",
        );
        write(&store.join("projects/keep"), "project");
        write(&store.join("keep.txt"), "keep");
    }
    let store = home.join(r".pnpm-store\v10");
    let paths = pnpm::stores(ctx.env, vec![drive.clone(), home.clone()]);
    assert_eq!(paths, [store.clone(), drive.join(r".pnpm-store\v10")]);
    let scan = || measure(&ctx, Kind::Pnpm, paths.clone());
    let preview = scan();
    assert_eq!((preview.count, preview.bytes), (2, 10));
    struct Fails;
    impl Trash for Fails {
        fn to_bin(&self, _: &Path) -> Result<(), String> { Err("bin unavailable".into()) }
    }
    let fresh = measure(&ctx, Kind::Pnpm, pnpm::stores(ctx.env, vec![]));
    assert_eq!(fresh.items, preview.items[..1], "{preview:?} changed to {fresh:?}");
    let failed = clean(&ctx, Kind::Pnpm, &preview, &Fails, &|_| false);
    assert_eq!(failed.failed, 1, "{failed:?}");
    assert!(failed.notes.iter().any(|note| note.contains("bin unavailable")), "{failed:?}");
    assert!(store.join("files").is_dir() && store.join("index").is_dir());
    let bin = TestBin(f.root.join("fake-bin"));
    write(&store.join("files/ab").join("c".repeat(126)), "changed package");
    assert_eq!(clean(&ctx, Kind::Pnpm, &preview, &bin, &|_| false).removed, 0);
    assert!(!bin.0.exists());
    write(&home.join(".pnpm-store/v10/files/notes.txt"), "keep");
    junction(&drive.join(".pnpm-store/v10/index/ff"), &f.root);
    assert_eq!(scan().count, 0);
    assert_eq!(clean(&ctx, Kind::Pnpm, &preview, &bin, &|_| false).removed, 0);
    assert!(store.join("index").is_dir());
    fs::remove_file(store.join("files/notes.txt")).unwrap();
    let done = clean(&ctx, Kind::Pnpm, &scan(), &bin, &|_| false);
    assert_eq!(done.removed, 1, "{done:?}");
    assert!(store.join("projects/keep").exists() && store.join("keep.txt").exists());
    assert!(!store.join("files").exists() && !store.join("index").exists());
}

impl Trash for TestBin {
    fn to_bin(&self, path: &Path) -> Result<(), String> {
        fs::create_dir_all(&self.0)
            .and_then(|_| fs::rename(path, self.0.join(path.file_name().unwrap())))
            .map_err(|error| error.to_string())
    }
}

#[test]
fn keeps_recent_installed_and_protected_versions() {
    let fixture = Fixture::new();
    let selected = fixture.version("v1", "1000");
    let active = fixture.version("v2", "1000");
    let active_alias = active.parent().unwrap().join(r".\v2");
    fixture.installed(&[active_alias]);
    let recent = fixture.version(
        "v3",
        &SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis()
            .to_string(),
    );
    let protected = fixture.version("v4", "1000");
    write(&protected.join(r"private\.ssh\config"), "protected");
    let fresh = analyze(&fixture.ctx(), Kind::Version);
    assert_eq!(fresh.count, 1, "{fresh:?}");
    let bin = TestBin(fixture.root.join("test-bin"));
    let result = clean(&fixture.ctx(), Kind::Version, &fresh, &bin, &|_| false);
    assert_eq!(
        (result.removed, result.freed, result.recycled),
        (1, 0, 6),
        "{result:?}"
    );
    assert!(!selected.exists() && active.exists() && recent.exists() && protected.exists());
}

#[test]
fn matches_remote_catalogs_and_their_staging_clones() {
    let fixture = Fixture::new();
    let remote = fixture.marketplace("catalog");
    let local = fixture.marketplace("local");
    let stage = fixture.marketplace("owner-catalog..~zkcwjq");
    let unknown = fixture.marketplace("owner-catalog..~aaaaaa");
    let reused = fixture.marketplace("owner-catalog..~bbbbbb");
    write(
        &stage.join(r".git\config"),
        "[remote \"origin\"]\n  url = https://github.com/owner/catalog.git\n",
    );
    write(
        &remote.join(r".git\config"),
        "[remote \"origin\"]\n  url = https://github.com/owner/catalog.git\n",
    );
    write(
        &reused.join(r".git\config"),
        "[remote \"origin\"]\n  url = https://github.com/owner/catalog.git\n",
    );
    write(
        &unknown.join(r".git\config"),
        "[remote \"origin\"]\n  url = https://github.com/elsewhere/catalog.git\n",
    );
    write(
        &fixture.root.join("known_marketplaces.json"),
        json!({
            "catalog": {"source": {"source": "github", "repo": "owner/catalog"}, "installLocation": remote},
            "local": {"source": {"source": "directory", "path": local}, "installLocation": local},
            "reused": {"source": {"source": "directory", "path": reused}, "installLocation": reused}
        })
        .to_string(),
    );
    let ctx = fixture.ctx();
    let found = analyze(&ctx, Kind::Marketplace);
    assert_eq!(found.count, 2, "{found:?}");
    fixture.installed(&[remote.join("plugins").join("loaded-in-place")]);
    let bin = TestBin(fixture.root.join("test-bin"));
    let result = clean(&ctx, Kind::Marketplace, &found, &bin, &|_| false);
    assert_eq!(result.removed, 1, "{result:?}");
    assert!(
        !stage.exists() && remote.exists() && local.exists() && unknown.exists() && reused.exists()
    );
    assert!(bin.0.join(r"owner-catalog..~zkcwjq\.git\HEAD").is_file());
}

#[test]
fn refuses_a_replaced_or_running_candidate() {
    let fixture = Fixture::new();
    let version = fixture.version("v1", "1000");
    let ctx = fixture.ctx();
    let found = analyze(&ctx, Kind::Version);
    assert_eq!(found.count, 1);
    let bin = TestBin(fixture.root.join("test-bin"));
    assert_eq!(
        clean(&ctx, Kind::Version, &found, &bin, &|_| true).removed,
        0
    );
    fs::rename(&version, fixture.root.join("original")).unwrap();
    assert_eq!(fixture.version("v1", "1000"), version);
    assert_eq!(
        clean(&ctx, Kind::Version, &found, &bin, &|_| false).removed,
        0
    );
    assert!(version.is_dir());
}

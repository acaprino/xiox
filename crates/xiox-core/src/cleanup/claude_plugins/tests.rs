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
            env: &self.env,
            guard: &self.guard,
            cancel: &self.cancel,
        }
    }

    fn installed(&self, paths: &[PathBuf]) {
        let installs: Vec<_> = paths.iter().map(|path| json!({"installPath": path})).collect();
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
    let result = clean(&fixture.ctx(), Kind::Version, &fresh, &bin, &|| false);
    assert_eq!((result.removed, result.freed, result.recycled), (1, 0, 6), "{result:?}");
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
    let result = clean(&ctx, Kind::Marketplace, &found, &bin, &|| false);
    assert_eq!(result.removed, 1, "{result:?}");
    assert!(!stage.exists() && remote.exists() && local.exists() && unknown.exists() && reused.exists());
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
    assert_eq!(clean(&ctx, Kind::Version, &found, &bin, &|| true).removed, 0);
    fs::rename(&version, fixture.root.join("original")).unwrap();
    assert_eq!(fixture.version("v1", "1000"), version);
    assert_eq!(clean(&ctx, Kind::Version, &found, &bin, &|| false).removed, 0);
    assert!(version.is_dir());
}

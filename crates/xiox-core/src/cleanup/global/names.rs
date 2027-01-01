//! What a name says about a file or a folder met on a drive: the kind of leftover it is, the folders that are
//! searched whole, the folders never entered, and the files that only look like leftovers (a database's journal is
//! named `.log`). Nothing here touches the disk: the walker ([`super::scan`]) and the MFT pass ([`super::hints`])
//! both read these tables, so that they agree on what is looked for.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Kind {
    Temporary,
    Logs,
    Cache,
    Downloads,
    AppData,
    History,
    WebData,
    Backup,
    Updater,
    Potential,
}

pub(crate) const KIND_ORDER: &[Kind] = &[
    Kind::Potential,
    Kind::Temporary,
    Kind::Logs,
    Kind::Cache,
    Kind::Downloads,
    Kind::AppData,
    Kind::History,
    Kind::WebData,
    Kind::Backup,
    Kind::Updater,
];

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Potential => "Potential junk · DiskSage",
            Self::Logs => "Logs and diagnostics",
            Self::Temporary => "Temporary files",
            Self::Cache => "Cache files",
            Self::Downloads => "Unfinished downloads",
            Self::AppData => "Antigravity session data",
            Self::History => "Session history",
            Self::WebData => "Web app offline data",
            Self::Backup => "Backups",
            Self::Updater => "Update downloads",
        }
    }

    pub(crate) fn matches(self, query: &str) -> bool {
        let extensions = match self {
            Self::Potential => "potential junk disksage review",
            Self::Logs => ".log .dmp .mdmp .hdmp .etl .stackdump .hprof",
            Self::Temporary => ".tmp .temp",
            Self::Cache => ".cache .pyc",
            Self::Downloads => ".crdownload .part .partial .opdownload",
            Self::AppData => "conversations brain",
            Self::History => "sessions conversations history",
            Self::WebData => "cachestorage service worker",
            Self::Backup => "backup .bak .old",
            Self::Updater => "installer updater",
        };
        self.label().to_lowercase().contains(query) || extensions.contains(query)
    }

    pub(crate) fn review_only(self) -> Option<&'static str> {
        match self {
            Self::Potential => Some("DiskSage suggestion. Inspect the matching files before deciding what to keep."),
            Self::AppData => Some("Open Antigravity to manage these conversations or artifacts."),
            Self::History => Some("Manage the session history in the owning app."),
            Self::WebData => {
                Some("This storage may contain data for offline use. Manage it in the owning app.")
            }
            Self::Backup => Some("Inspect the backup before removing it."),
            Self::Updater => Some("Use the owning app to manage its updates."),
            Self::Logs | Self::Temporary | Self::Cache | Self::Downloads => None,
        }
    }
}

/// A folder searched whole: every file below it belongs to `kind`, under `folder`.
#[derive(Clone)]
pub(crate) struct Scope {
    pub folder: PathBuf,
    pub kind: Kind,
    pub split_children: bool,
    pub generated_cache: bool,
}

pub(crate) fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn antigravity_leaf(leaf: &str) -> bool {
    matches!(leaf, "conversations" | "conversations_precompact" | "brain")
}

fn antigravity_data(path: &Path, leaf: &str) -> bool {
    antigravity_leaf(leaf)
        && path.parent().is_some_and(|parent| {
            matches!(
                name(parent).as_str(),
                "antigravity" | "antigravity-cli" | "antigravity-ide"
            ) && parent.parent().is_some_and(|home| name(home) == ".gemini")
        })
}

// Plain labels like "Cache" and "tmp" are discovery hints, not proof about their contents.
fn teams_web_cache(path: &Path) -> bool {
    let tail: Vec<_> = path.ancestors().skip(1).take(7).map(name).collect();
    matches!(
        tail.iter().map(String::as_str).collect::<Vec<_>>().as_slice(),
        ["service worker", profile, "ebwebview", "msteams", "microsoft", "localcache", "msteams_8wekyb3d8bbwe"]
            if profile.starts_with("wv2profile_") || *profile == "default"
    )
}

fn generated_leaf(leaf: &str) -> bool {
    matches!(
        leaf,
        "code cache"
            | "gpucache"
            | "shadercache"
            | "dawnwebgpucache"
            | "dawngraphitecache"
            | "grshadercache"
            | "d3dscache"
            | "dxcache"
            | "glcache"
            | "cacheddata"
            | "graphitedawncache"
            | "dawncache"
            | "dawnshadercache"
            | ".pytest_cache"
    )
}

fn generated_cache(path: &Path, leaf: &str) -> bool {
    generated_leaf(leaf) || (leaf == "cachestorage" && teams_web_cache(path))
        || path.parent().is_some_and(|p| {
            matches!(
                (name(p).as_str(), leaf),
                ("cache", "cache_data") | ("cache2", "entries")
            )
        })
}

/// The review-only kind a folder's name stands for wherever it is, apart from `CacheStorage`, whose place decides.
fn review_leaf(leaf: &str) -> Option<Kind> {
    if matches!(
        leaf,
        "sessions" | "archived_sessions" | "conversations" | "history"
    ) {
        Some(Kind::History)
    } else if matches!(leaf, "backup" | "backups")
        || ["-backup", "_backup", ".backup"]
            .iter()
            .any(|&suffix| leaf.ends_with(suffix))
    {
        Some(Kind::Backup)
    } else if leaf.ends_with("-updater") || leaf == "crx_cache" {
        Some(Kind::Updater)
    } else {
        None
    }
}

/// Temporary files or a cache, by the folder's name alone.
fn plain_leaf(leaf: &str) -> Option<Kind> {
    if matches!(
        leaf,
        "tmp" | ".tmp" | "temp" | "temporary" | "temporary files"
    ) || leaf.ends_with("-tmp")
        || leaf.starts_with("pytest-of-")
    {
        Some(Kind::Temporary)
    } else if matches!(
        leaf,
        "cache"
            | ".cache"
            | "caches"
            | "cache2"
            | "cachestorage"
            | "__pycache__"
            | "_cacache"
    ) || generated_leaf(leaf)
        || leaf.ends_with("-cache")
        || leaf.ends_with("_cache")
    {
        Some(Kind::Cache)
    } else {
        None
    }
}

pub(crate) fn folder_scope(path: &Path, parent: Option<&Scope>) -> Option<Scope> {
    let leaf = name(path);
    let explicit = if antigravity_data(path, &leaf) {
        Some(Kind::AppData)
    } else if matches!(leaf.as_str(), "service worker" | "file system")
        && xiox_rules::browser_offline_data(path)
    {
        Some(Kind::WebData)
    } else if leaf == "cachestorage" {
        (!teams_web_cache(path)).then_some(Kind::WebData)
    } else {
        review_leaf(&leaf)
    };
    // A recognized cache nested under a generic Temp folder still follows the cache preference.
    let nested_cache = parent.is_some_and(|p| p.kind == Kind::Temporary)
        && plain_leaf(&leaf) == Some(Kind::Cache);
    if let Some(parent) =
        parent.filter(|parent| parent.kind.review_only().is_some() || (explicit.is_none() && !nested_cache))
    {
        let trusted = parent.generated_cache
            || (parent.kind.review_only().is_none() && generated_cache(path, &leaf));
        return Some(if parent.split_children {
            Scope {
                folder: path.to_path_buf(),
                kind: parent.kind,
                split_children: false,
                generated_cache: trusted,
            }
        } else {
            Scope {
                generated_cache: trusted,
                ..parent.clone()
            }
        });
    }
    let kind = explicit.or_else(|| plain_leaf(&leaf))?;
    Some(Scope {
        folder: path.to_path_buf(),
        kind,
        split_children: kind == Kind::Temporary || leaf == ".cache",
        generated_cache: kind == Kind::Cache && generated_cache(path, &leaf),
    })
}

/// Whether a folder with this name may open a scope of a kind `includes` accepts, wherever it is. The MFT pass asks
/// it with no path to look at, so it says yes wherever the place would decide: never no for a folder that
/// [`folder_scope`] would search.
pub(crate) fn scope_leaf(leaf: &str, includes: impl Fn(Kind) -> bool) -> bool {
    let review = antigravity_leaf(leaf) || matches!(leaf, "cachestorage" | "service worker" | "file system") || review_leaf(leaf).is_some();
    // Every review-only kind follows the same choice.
    (review && includes(Kind::Backup)) || plain_leaf(leaf).is_some_and(includes)
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// logrotate and TimedRotatingFileHandler keep the original extension, a counter or
/// a date, and sometimes a compression suffix. Do not treat arbitrary archives as logs.
fn rotated_log(file: &str) -> bool {
    let Some((_, suffix)) = file.rsplit_once(".log") else { return false };
    let rotation = [".gz", ".bz2", ".xz", ".zst"]
        .iter().find_map(|ext| suffix.strip_suffix(ext)).unwrap_or(suffix);
    if rotation.is_empty() {
        return true;
    }
    let Some(id) = rotation.strip_prefix(['.', '-']) else { return false };
    if digits(id) {
        return rotation.starts_with('.') || id.len() == 8;
    }
    let mut parts = id.split('-');
    [4, 2, 2].into_iter().all(|len| parts.next().is_some_and(|s| s.len() == len && digits(s)))
        && parts.next().is_none()
}

/// Some tools keep arbitrary files beside the cache. Admit only the tool's own
/// generated file layout, even inside a plain Cache or .cache folder.
pub(crate) fn cache_artifact(path: &Path, leaf: &str) -> bool {
    let hex = |s: &str, len: usize| s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit());
    let Some(dir) = path.parent() else { return false };
    if leaf.ends_with(".data.json") || leaf.ends_with(".meta.json") {
        return dir.ancestors().any(|d| name(d) == ".mypy_cache");
    }
    if digits(leaf) {
        return dir.parent().is_some_and(|root| name(root) == ".ruff_cache")
            && name(dir).split('.').all(digits);
    }
    // npm _cacache/content-v2/sha512/aa/bb/<124 hex> and index-v5/aa/bb/<60 hex>.
    if hex(leaf, 124) || hex(leaf, 60) {
        let mut parts = dir.ancestors().map(name);
        if !(parts.next().is_some_and(|s| hex(&s, 2)) && parts.next().is_some_and(|s| hex(&s, 2))) {
            return false;
        }
        let tree = if leaf.len() == 124 {
            parts.next().as_deref() == Some("sha512") && parts.next().as_deref() == Some("content-v2")
        } else {
            parts.next().as_deref() == Some("index-v5")
        };
        return tree && parts.next().as_deref() == Some("_cacache");
    }
    // pip HTTP cache. The first five hex digits also name the five parent folders.
    let digest = leaf.strip_suffix(".body").unwrap_or(leaf);
    if hex(digest, 56) {
        let mut parts = dir.ancestors().map(name);
        return digest[..5].chars().rev().all(|c| parts.next().is_some_and(|s| s == c.to_string()))
            && matches!(parts.next().as_deref(), Some("http" | "http-v2"))
            && parts.next().as_deref() == Some("cache")
            && parts.next().as_deref() == Some("pip");
    }
    false
}

pub(crate) fn file_kind(file: &str) -> Option<Kind> {
    let ends = |suffixes: &[&str]| suffixes.iter().any(|&suffix| file.ends_with(suffix));
    if ends(&[".bak", ".backup", ".bkp", ".old"]) {
        Some(Kind::Backup)
    } else if ends(&[".dmp", ".mdmp", ".hdmp", ".etl", ".stackdump", ".hprof"]) || rotated_log(file)
    {
        Some(Kind::Logs)
    } else if ends(&[".tmp", ".temp"]) || file.rsplit_once(".tmp.").is_some_and(|(_, n)| digits(n)) {
        Some(Kind::Temporary)
    } else if ends(&[".crdownload", ".part", ".partial", ".opdownload"]) {
        Some(Kind::Downloads)
    } else {
        None
    }
}

/// A Windows crash dump by its extension: only these are checked for the signature of one
/// ([`is_crash_dump`]), because other programs give `.dmp` to exports of their data.
pub(crate) fn dump_name(file: &str) -> bool {
    [".dmp", ".mdmp", ".hdmp"].iter().any(|&suffix| file.ends_with(suffix))
}

/// The first bytes of a minidump (`MDMP`) or of a kernel or complete memory dump (`PAGEDUMP`, `PAGEDU64`).
pub(crate) fn is_crash_dump(head: &[u8]) -> bool {
    head.starts_with(b"MDMP") || head.starts_with(b"PAGEDUMP") || head.starts_with(b"PAGEDU64")
}

/// A file that says its folder is a database's: an ESE store (its checkpoint, reserve logs and files), LevelDB or
/// RocksDB (the manifest, the tables), SQL Server, MySQL or a Kafka partition. Beside one, a `.log` file is the
/// journal of the database, not a log: removing it loses what was written last, or the whole store.
pub(crate) fn database_marker(file: &str) -> bool {
    file == "current"
        || file.starts_with("manifest-")
        || [
            ".edb", ".chk", ".jrs", ".jfm", ".ldb", ".sst", ".mdf", ".ndf", ".ldf", ".ibd", ".timeindex",
        ]
        .iter()
        .any(|&suffix| file.ends_with(suffix))
}

/// A journal file by its name, in a folder a [`database_marker`] was seen in.
pub(crate) fn journal_name(file: &str) -> bool {
    rotated_log(file)
}

pub(crate) fn skip_directory(leaf: &str) -> bool {
    matches!(
        leaf,
        ".git"
            | ".hg"
            | ".svn"
            | ".ssh"
            | ".gnupg"
            | ".aws"
            | ".kube"
            | "$recycle.bin"
            | "system volume information"
            | "dropbox"
            | "google drive"
            | "my drive"
            | "il mio drive"
            | "iclouddrive"
            | "icloud drive"
            | "shared drives"
            | "drive condivisi"
    ) || leaf.starts_with("onedrive")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_gives_its_kind() {
        for (file, kind) in [
            ("setup.log", Some(Kind::Logs)),
            ("events.log.12", Some(Kind::Logs)),
            ("events.log.gz", Some(Kind::Logs)),
            ("events.log.3.gz", Some(Kind::Logs)),
            ("events.log.2026-03-22.bz2", Some(Kind::Logs)),
            ("events.log-20260322.xz", Some(Kind::Logs)),
            ("events.log.latest.zst", None),
            ("events.log.3.json", None),
            ("events.log-archive", None),
            ("events.log.3.bak", Some(Kind::Backup)),
            ("work.tmp.1234", Some(Kind::Temporary)),
            ("work.tmp.txt", None),
            ("crash.dmp", Some(Kind::Logs)),
            ("heap.hdmp", Some(Kind::Logs)),
            ("bash.exe.stackdump", Some(Kind::Logs)),
            ("java_pid4242.hprof", Some(Kind::Logs)),
            ("trace.etl", Some(Kind::Logs)),
            ("~df12.tmp", Some(Kind::Temporary)),
            ("build.temp", Some(Kind::Temporary)),
            ("installer.exe.crdownload", Some(Kind::Downloads)),
            ("video.mkv.part", Some(Kind::Downloads)),
            ("archive.zip.partial", Some(Kind::Downloads)),
            ("setup.msi.opdownload", Some(Kind::Downloads)),
            ("notes.bak", Some(Kind::Backup)),
            ("settings.json.old", Some(Kind::Backup)),
            ("events.log.old", Some(Kind::Backup)),
            ("log.0000000001", None),
            ("events.log.1a", None),
            ("catalog", None),
            ("part", None),
            ("report.txt", None),
        ] {
            assert_eq!(file_kind(file), kind, "{file}");
        }
    }

    #[test]
    fn only_a_recognized_cache_layout_qualifies() {
        let npm = "a".repeat(124);
        let index = "b".repeat(60);
        let pip = "12345".to_string() + &"f".repeat(51);
        for (path, accepted) in [
            (format!("custom/_cacache/content-v2/sha512/ab/cd/{npm}"), true),
            (format!("custom/_cacache/index-v5/ab/cd/{index}"), true),
            (format!("custom/cache/index-v5/ab/cd/{index}"), false),
            (format!("custom/_cacache/content-v2/sha512/ab/cd/{index}"), false),
            (format!("pip/cache/http-v2/1/2/3/4/5/{pip}.body"), true),
            (format!("pip/cache/http/1/2/3/4/5/{pip}"), true),
            (format!("pip/cache/http-v2/1/2/3/4/6/{pip}.body"), false),
            (format!("app/cache/http-v2/1/2/3/4/5/{pip}.body"), false),
            (".mypy_cache/3.12/foo/bar.meta.json".into(), true),
            (".mypy_cache/3.12/foo/bar.data.json".into(), true),
            (".mypy_cache/settings.json".into(), false),
            ("cache/bar.data.json".into(), false),
            (".ruff_cache/0.8.4/12009876".into(), true),
            (".ruff_cache/0.8.4/readme".into(), false),
            ("cache/0.8.4/12009876".into(), false),
            ("game/cache/big.pak".into(), false),
        ] {
            let path = Path::new(&path);
            assert_eq!(cache_artifact(path, &name(path)), accepted, "{path:?}");
        }
    }

    #[test]
    fn a_cache_can_start_inside_temp_but_never_override_a_backup() {
        for (parent, kind) in [("temp", Kind::Cache), ("backup", Kind::Backup)] {
            let folder = Path::new(parent);
            let scope = folder_scope(folder, None).unwrap();
            let child = folder_scope(&folder.join("GPUCache"), Some(&scope)).unwrap();
            assert_eq!(child.kind, kind);
            assert_eq!(child.generated_cache, kind == Kind::Cache);
        }
    }

    #[test]
    fn a_database_folder_is_told_by_its_files_and_its_journals_by_their_name() {
        for marker in [
            "current", "manifest-000004", "000012.ldb", "000007.sst", "windows.edb", "edb.chk", "edbres00001.jrs", "v01.chk",
            "webcachev01.jfm", "shop.mdf", "shop_log.ldf", "orders.ibd", "00000000000000000000.timeindex",
        ] {
            assert!(database_marker(marker), "{marker}");
        }
        for plain in ["current.txt", "manifest.json", "lock", "log", "app.log", "index.db", "checkpoint", "notes.chk.txt"] {
            assert!(!database_marker(plain), "{plain}");
        }
        assert!(journal_name("000003.log") && journal_name("edb00012.log"));
        assert!(!journal_name("log.old") && journal_name("events.log.1"));
    }

    #[test]
    fn a_crash_dump_is_told_by_its_first_bytes() {
        assert!(dump_name("chrome.dmp") && dump_name("wer.mdmp") && dump_name("heap.hdmp"));
        assert!(!dump_name("java.hprof") && !dump_name("dmp"));
        for (head, dump) in [
            (&b"MDMP\x93\xa7\x00\x00"[..], true),
            (b"PAGEDUMP", true),
            (b"PAGEDU64\x0f\x00", true),
            (b"\x03\x01EXPORT:V19", false),
            (b"MDM", false),
            (b"", false),
        ] {
            assert_eq!(is_crash_dump(head), dump, "{head:?}");
        }
    }

    #[test]
    fn the_name_alone_never_refuses_a_folder_the_walker_would_search() {
        // The MFT pass sees the name only: wherever the walker opens a scope, the name must have said yes.
        let all = |_: Kind| true;
        for path in [
            "c/users/me/.gemini/antigravity/brain",
            "c/users/me/.gemini/antigravity-cli/conversations_precompact",
            "c/app/conversations",
            "c/app/sessions",
            "c/app/archived_sessions",
            "c/app/history",
            "c/web/service worker/cachestorage",
            "c/msteams_8wekyb3d8bbwe/localcache/microsoft/msteams/ebwebview/default/service worker/cachestorage",
            "c/data/backup",
            "c/data/db-backup",
            "c/data/site.backup",
            "c/app/squirrel-updater",
            "c/chrome/crx_cache",
            "c/work/tmp",
            "c/work/.tmp",
            "c/work/build-tmp",
            "c/work/pytest-of-me",
            "c/work/temporary files",
            "c/app/cache",
            "c/home/.cache",
            "c/app/code cache",
            "c/app/gpucache",
            "c/py/__pycache__",
            "c/py/.mypy_cache",
            "c/npm/npm-cache",
            "c/app/_cacache",
            "c/chrome/graphitedawncache",
            "c/app/d3dscache",
        ] {
            let path = Path::new(path);
            assert!(folder_scope(path, None).is_some(), "{path:?} opens a scope");
            assert!(scope_leaf(&name(path), all), "{path:?} by its name");
        }
        for path in ["c/users/me/documents", "c/app/brain", "c/app/caching", "c/app/logs"] {
            let path = Path::new(path);
            assert!(folder_scope(path, None).is_none(), "{path:?}");
        }
        assert!(!scope_leaf("documents", all) && !scope_leaf("logs", all));
    }

    #[test]
    fn the_name_follows_the_chosen_kinds() {
        let only = |wanted: Kind| move |kind: Kind| kind == wanted;
        for (leaf, temporary, cache, review) in [
            ("tmp", true, false, false),
            ("gpucache", false, true, false),
            ("backups", false, false, true),
            ("sessions", false, false, true),
            ("brain", false, false, true),
            // Teams' cache or a web app's offline data: the place decides, the name says yes to both.
            ("cachestorage", false, true, true),
        ] {
            assert_eq!(scope_leaf(leaf, only(Kind::Temporary)), temporary, "{leaf} temporary");
            assert_eq!(scope_leaf(leaf, only(Kind::Cache)), cache, "{leaf} cache");
            assert_eq!(scope_leaf(leaf, only(Kind::Backup)), review, "{leaf} review");
        }
    }

    #[test]
    fn folders_of_version_control_keys_and_cloud_drives_are_never_entered() {
        for leaf in [".git", ".ssh", "$recycle.bin", "onedrive - acme", "il mio drive"] {
            assert!(skip_directory(leaf), "{leaf}");
        }
        assert!(!skip_directory("git") && !skip_directory("drive"));
    }
}

//! Removing leftovers: an optional backup first, then services, tasks, values, keys, files and
//! folders in that order (a file in use is deleted at the next restart), and the restore of a
//! backup. Every item is checked again against the never-remove rules right before it goes.

use crate::leftover::{Kind, Leftover};
use crate::names::protected;
use crate::paths::{last_name, text};
use crate::places::Places;
use crate::program::yyyymmdd;
use crate::registry::Hive;
use crate::scan::{SERVICES, task_file};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Bytes and files of a file or a folder tree (links and junctions are not followed).
pub fn tree_size(p: &Path) -> (u64, u64) {
    let mut size = 0u64;
    let mut count = 0u64;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(md) = std::fs::symlink_metadata(&d) else {
            continue;
        };
        if md.is_file() {
            size += md.len();
            count += 1;
        } else if md.is_dir()
            && !is_link(&md)
            && let Ok(rd) = std::fs::read_dir(&d)
        {
            stack.extend(rd.flatten().map(|e| e.path()));
        }
    }
    (size, count)
}

/// A symbolic link, a junction or another reparse point.
pub fn is_link(md: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        md.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        md.file_type().is_symlink()
    }
}

/// `YYYYMMDD-HHMMSS` (UTC), for the names of backups and logs.
pub fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let day = secs % 86_400;
    format!(
        "{}-{:02}{:02}{:02}",
        yyyymmdd(secs / 86_400),
        day / 3600,
        day % 3600 / 60,
        day % 60
    )
}

fn unsafe_path(places: &Places, path: &str) -> bool {
    let p = Path::new(path);
    let own = places.data_dir();
    !p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || crate::paths::is_inside(path, &text(&own))
        || crate::paths::is_inside(&text(&own), path)
        || crate::system::on_removable_drive(path)
        || p.ancestors()
            .any(|dir| std::fs::symlink_metadata(dir).is_ok_and(|m| is_link(&m)))
}

/// Why an item may not be removed, checked again right before it goes: a protected folder, a key
/// at the top of a hive or named like Windows' own, a task or service with no name.
pub fn refusal(places: &Places, l: &Leftover) -> Option<&'static str> {
    match l.kind {
        Kind::File | Kind::Folder if places.is_protected(&l.path) => {
            Some("a folder of Windows or of the profile")
        }
        Kind::File | Kind::Folder if unsafe_path(places, &l.path) => {
            Some("protected, relative or linked path")
        }
        Kind::RegKey if !l.path.contains('\\') || protected(last_name(&l.path)) => {
            Some("a key of Windows")
        }
        Kind::RegValue if l.path.trim().is_empty() => Some("no key"),
        Kind::Task | Kind::Service if l.path.trim().is_empty() || l.path.contains("..") => {
            Some("no name")
        }
        _ => None,
    }
}

/// What a removal came to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cleaned {
    pub removed: Vec<Leftover>,
    /// Files in use: Windows deletes them at the next restart.
    pub at_restart: Vec<Leftover>,
    pub failed: Vec<(Leftover, String)>,
    #[serde(default)]
    pub skipped: Vec<(Leftover, String)>,
}

impl Cleaned {
    /// Logical bytes actually removed from the original location. Reboot work is pending.
    pub fn removed_bytes(&self) -> u64 {
        self.removed
            .iter()
            .filter(|l| matches!(l.kind, Kind::File | Kind::Folder))
            .map(|l| l.size)
            .sum()
    }

    pub fn freed(&self, how: Removal) -> u64 {
        if how == Removal::Permanent {
            self.removed_bytes()
        } else {
            0
        }
    }
}

/// How a removal goes about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    /// Files and folders to the Recycle Bin.
    RecycleBin,
    Permanent,
}

/// Removes the items, in [`Kind::removal_order`]. `step` hears each item and the fraction done.
pub fn clean(
    places: &Places,
    items: &[Leftover],
    how: Removal,
    step: &mut dyn FnMut(&str, f32),
) -> Cleaned {
    let mut r = Cleaned::default();
    let mut ordered: Vec<&Leftover> = items.iter().collect();
    ordered.sort_by_key(|l| l.kind.removal_order());
    let total = ordered.len().max(1) as f32;
    for (i, item) in ordered.into_iter().enumerate() {
        let mut it = item.clone();
        step(&format!("Removing {}", it.display()), i as f32 / total);
        match remove(places, &mut it, how) {
            Ok(Outcome::Removed) => r.removed.push(it),
            Ok(Outcome::Scheduled) => r.at_restart.push(it),
            Ok(Outcome::Missing) => r.skipped.push((it, "Already absent before cleanup".into())),
            Err(e) => r.failed.push((it, e)),
        }
    }
    r
}

enum Outcome {
    Removed,
    Scheduled,
    Missing,
}

fn remove(places: &Places, it: &mut Leftover, how: Removal) -> Result<Outcome, String> {
    if let Some(why) = refusal(places, it) {
        return Err(format!("never removed: {why}"));
    }
    match it.kind {
        Kind::File | Kind::Folder => {
            let p = Path::new(&it.path);
            let md = match std::fs::symlink_metadata(p) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Outcome::Missing),
                result => result.map_err(|e| e.to_string())?,
            };
            if is_link(&md) || md.is_dir() != (it.kind == Kind::Folder) {
                return Err("The file type changed or the path is a link. Scan again.".into());
            }
            it.size = if md.is_dir() {
                tree_size(p).0
            } else {
                md.len()
            };
            let res = match how {
                Removal::RecycleBin => trash::delete(p).map_err(|e| e.to_string()),
                Removal::Permanent => {
                    let result = if md.is_dir() {
                        std::fs::remove_dir_all(p)
                    } else {
                        std::fs::remove_file(p)
                    };
                    match result {
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            return Ok(Outcome::Missing);
                        }
                        // A permanent restart operation is never a fallback for recycling.
                        Err(e)
                            if matches!(e.raw_os_error(), Some(32 | 33))
                                && crate::system::delete_at_restart(p) =>
                        {
                            return Ok(Outcome::Scheduled);
                        }
                        other => other.map_err(|e| e.to_string()),
                    }
                }
            };
            res?;
            match std::fs::symlink_metadata(p) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Outcome::Removed),
                Err(e) => Err(format!("Cannot verify removal: {e}")),
                Ok(_) => Err("Still present after removal".into()),
            }
        }
        Kind::RegKey | Kind::RegValue => {
            let hive = it.hive.unwrap_or(Hive::Hklm);
            let result = if it.kind == Kind::RegKey {
                reg::delete_key(hive, &it.path)
            } else {
                reg::delete_value(hive, &it.path, &it.value)
            };
            match result {
                Ok(()) => Ok(Outcome::Removed),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Outcome::Missing),
                Err(e) => Err(e.to_string()),
            }
        }
        Kind::Task => {
            let (ok, out) =
                crate::system::run_quiet("schtasks", &["/Delete", "/TN", &it.path, "/F"]);
            if ok {
                Ok(Outcome::Removed)
            } else {
                Err(out.trim().to_string())
            }
        }
        Kind::Service => {
            let _ = crate::system::run_quiet("sc", &["stop", &it.path]);
            let (ok, out) = crate::system::run_quiet("sc", &["delete", &it.path]);
            if ok {
                Ok(Outcome::Removed)
            } else {
                Err(out.trim().to_string())
            }
        }
    }
}

// ---------- backups ----------

/// One saved item and where its copy is, inside the backup's folder (empty: no copy).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub item: Leftover,
    pub stored: String,
    #[serde(default)]
    pub reg_type: u32,
    #[serde(default)]
    pub reg_bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    pub id: String,
    pub program: String,
    pub items: Vec<Saved>,
    #[serde(default)]
    pub restored: bool,
}

impl Backup {
    /// The items that have no copy: with a backup asked for, they are not removed.
    pub fn unsaved(&self) -> Vec<Leftover> {
        self.items
            .iter()
            .filter(|i| i.stored.is_empty())
            .map(|i| i.item.clone())
            .collect()
    }
}

pub fn backups_dir(places: &Places) -> PathBuf {
    places.data_dir().join("backups")
}

fn safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect()
}

/// Copies a file or a folder tree; the first file that cannot be copied fails the whole copy.
pub fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let md = std::fs::symlink_metadata(from)?;
    if is_link(&md) {
        return Err(std::io::Error::other("A link cannot be backed up safely"));
    }
    if md.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from, to).map(|_| ())
    }
}

/// Saves a copy of every item in a new backup folder, before they are removed.
pub fn make_backup(
    places: &Places,
    program: &str,
    items: &[Leftover],
    step: &mut dyn FnMut(&str, f32),
) -> Result<Backup, String> {
    let id = format!("{}_{}", stamp(), safe(program));
    let dir = backups_dir(places).join(&id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let total = items.len().max(1) as f32;
    let mut saved = Vec::with_capacity(items.len());
    for (i, it) in items.iter().enumerate() {
        step(&format!("Backing up {}", it.display()), i as f32 / total);
        let mut b = Saved {
            item: it.clone(),
            stored: String::new(),
            reg_type: 0,
            reg_bytes: Vec::new(),
        };
        if refusal(places, it).is_some() {
            saved.push(b);
            continue;
        }
        let hive = it.hive.unwrap_or(Hive::Hklm);
        match it.kind {
            Kind::RegKey | Kind::Service => {
                let f = format!("reg_{i}.reg");
                let key = if it.kind == Kind::Service {
                    format!(r"HKLM\{SERVICES}\{}", it.path)
                } else {
                    format!(r"{}\{}", hive.name(), it.path)
                };
                let (ok, _) = crate::system::run_quiet(
                    "reg",
                    &["export", &key, &text(&dir.join(&f)), "/y", "/reg:64"],
                );
                if ok {
                    b.stored = f;
                }
            }
            Kind::RegValue => {
                if let Some((t, bytes)) = reg::raw_value(hive, &it.path, &it.value) {
                    b.reg_type = t;
                    b.reg_bytes = bytes;
                    b.stored = "value".into();
                }
            }
            Kind::File | Kind::Folder => {
                let f = format!("files/{i}");
                match copy_tree(Path::new(&it.path), &dir.join(&f)) {
                    Ok(()) => b.stored = f,
                    Err(_) => {
                        let _ = std::fs::remove_dir_all(dir.join(&f));
                        let _ = std::fs::remove_file(dir.join(&f));
                    }
                }
            }
            Kind::Task => {
                let f = format!("task_{i}.xml");
                if std::fs::copy(task_file(places, &it.path), dir.join(&f)).is_ok() {
                    b.stored = f;
                }
            }
        }
        saved.push(b);
    }
    let backup = Backup {
        id,
        program: program.to_string(),
        items: saved,
        restored: false,
    };
    write_json(&dir.join("manifest.json"), &backup)?;
    Ok(backup)
}

fn write_json<T: Serialize>(p: &Path, v: &T) -> Result<(), String> {
    let body = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    std::fs::write(p, body).map_err(|e| format!("cannot write {}: {e}", p.display()))
}

/// The backups, newest first.
pub fn list_backups(places: &Places) -> Vec<Backup> {
    let mut v: Vec<Backup> = std::fs::read_dir(backups_dir(places))
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| std::fs::read_to_string(e.path().join("manifest.json")).ok())
                .filter_map(|s| serde_json::from_str(&s).ok())
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.id.cmp(&a.id));
    v
}

/// Puts every saved item back; how many came back and what did not.
pub fn restore(places: &Places, b: &Backup) -> (usize, Vec<String>) {
    let dir = backups_dir(places).join(&b.id);
    let mut ok = 0;
    let mut errors = Vec::new();
    for s in b.items.iter().filter(|s| !s.stored.is_empty()) {
        let it = &s.item;
        let res: Result<(), String> = match it.kind {
            Kind::RegKey | Kind::Service => {
                let (done, out) = crate::system::run_quiet(
                    "reg",
                    &["import", &text(&dir.join(&s.stored)), "/reg:64"],
                );
                if done { Ok(()) } else { Err(out) }
            }
            Kind::RegValue => reg::set_raw_value(
                it.hive.unwrap_or(Hive::Hklm),
                &it.path,
                &it.value,
                s.reg_type,
                &s.reg_bytes,
            ),
            Kind::File | Kind::Folder => {
                copy_tree(&dir.join(&s.stored), Path::new(&it.path)).map_err(|e| e.to_string())
            }
            Kind::Task => {
                let xml = text(&dir.join(&s.stored));
                let (done, out) = crate::system::run_quiet(
                    "schtasks",
                    &["/Create", "/TN", &it.path, "/XML", &xml, "/F"],
                );
                if done { Ok(()) } else { Err(out) }
            }
        };
        match res {
            Ok(()) => ok += 1,
            Err(e) => errors.push(format!("{}: {}", it.display(), e.trim())),
        }
    }
    let mut done = b.clone();
    done.restored = true;
    if let Err(e) = write_json(&dir.join("manifest.json"), &done) {
        errors.push(e);
    }
    (ok, errors)
}

pub fn delete_backup(places: &Places, b: &Backup) -> std::io::Result<()> {
    std::fs::remove_dir_all(backups_dir(places).join(&b.id))
}

/// Registry writes: on Windows through `winreg` (64-bit view); nowhere else.
mod reg {
    use crate::registry::Hive;

    #[cfg(windows)]
    pub fn delete_key(hive: Hive, path: &str) -> std::io::Result<()> {
        use winreg::enums::*;
        let (parent, child) = path
            .rsplit_once('\\')
            .ok_or(std::io::ErrorKind::InvalidInput)?;
        let access =
            DELETE | KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_WOW64_64KEY;
        let k = crate::registry::win::root(hive).open_subkey_with_flags(parent, access)?;
        k.delete_subkey_all(child)
    }

    #[cfg(windows)]
    pub fn delete_value(hive: Hive, path: &str, name: &str) -> std::io::Result<()> {
        use winreg::enums::*;
        let k = crate::registry::win::root(hive)
            .open_subkey_with_flags(path, KEY_SET_VALUE | KEY_WOW64_64KEY)?;
        k.delete_value(name)
    }

    #[cfg(windows)]
    pub fn raw_value(hive: Hive, path: &str, name: &str) -> Option<(u32, Vec<u8>)> {
        let v = crate::registry::win::open(hive, path)?
            .get_raw_value(name)
            .ok()?;
        Some((v.vtype as u32, v.bytes.to_vec()))
    }

    #[cfg(windows)]
    pub fn set_raw_value(
        hive: Hive,
        path: &str,
        name: &str,
        vtype: u32,
        bytes: &[u8],
    ) -> Result<(), String> {
        use winreg::RegValue;
        use winreg::enums::*;
        let vtype = match vtype {
            1 => REG_SZ,
            2 => REG_EXPAND_SZ,
            3 => REG_BINARY,
            4 => REG_DWORD,
            5 => REG_DWORD_BIG_ENDIAN,
            6 => REG_LINK,
            7 => REG_MULTI_SZ,
            11 => REG_QWORD,
            _ => REG_NONE,
        };
        let (k, _) = crate::registry::win::root(hive)
            .create_subkey_with_flags(path, KEY_SET_VALUE | KEY_WOW64_64KEY)
            .map_err(|e| e.to_string())?;
        k.set_raw_value(
            name,
            &RegValue {
                bytes: bytes.to_vec().into(),
                vtype,
            },
        )
        .map_err(|e| e.to_string())
    }

    #[cfg(not(windows))]
    const NO: &str = "the registry is on Windows only";

    #[cfg(not(windows))]
    pub fn delete_key(_: Hive, _: &str) -> std::io::Result<()> {
        Err(std::io::Error::other(NO))
    }

    #[cfg(not(windows))]
    pub fn delete_value(_: Hive, _: &str, _: &str) -> std::io::Result<()> {
        Err(std::io::Error::other(NO))
    }

    #[cfg(not(windows))]
    pub fn raw_value(_: Hive, _: &str, _: &str) -> Option<(u32, Vec<u8>)> {
        None
    }

    #[cfg(not(windows))]
    pub fn set_raw_value(_: Hive, _: &str, _: &str, _: u32, _: &[u8]) -> Result<(), String> {
        Err(NO.into())
    }
}

// ---------- history ----------

/// One removal, as the history keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub date: String,
    pub program: String,
    pub version: String,
    pub publisher: String,
    pub store: bool,
    pub removed: usize,
    pub at_restart: usize,
    pub failed: usize,
    pub freed: u64,
    pub backup: Option<String>,
}

fn history_file(places: &Places) -> PathBuf {
    places.data_dir().join("history.json")
}

pub fn load_history(places: &Places) -> Vec<HistoryEntry> {
    std::fs::read_to_string(history_file(places))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Adds an entry at the top; the history keeps the last 200.
pub fn add_history(places: &Places, e: HistoryEntry) -> Result<(), String> {
    let mut h = load_history(places);
    h.insert(0, e);
    h.truncate(200);
    std::fs::create_dir_all(places.data_dir()).map_err(|e| e.to_string())?;
    write_json(&history_file(places), &h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::testing::under;

    #[test]
    fn the_never_remove_rules_hold_at_removal_too() {
        let root = crate::places::testing::root();
        let places = under(root.path());
        for (l, refused) in [
            (
                Leftover::file(Kind::Folder, &text(&places.app_data), "x"),
                true,
            ),
            (
                Leftover::file(
                    Kind::Folder,
                    &text(&places.system_root.join("System32")),
                    "x",
                ),
                true,
            ),
            (
                Leftover::file(Kind::Folder, &text(&places.app_data.join("Foo")), "x"),
                false,
            ),
            (Leftover::key(Hive::Hkcu, "Software", "x"), true),
            (Leftover::key(Hive::Hkcu, r"Software\Microsoft", "x"), true),
            (Leftover::key(Hive::Hkcu, r"Software\Foo", "x"), false),
            (Leftover::file(Kind::Task, r"\..\x", "x"), true),
        ] {
            assert_eq!(refusal(&places, &l).is_some(), refused, "{}", l.display());
        }
    }

    #[test]
    fn files_are_backed_up_removed_and_restored() {
        let root = crate::places::testing::root();
        let places = under(root.path());
        let data = places.app_data.join("Foo");
        std::fs::create_dir_all(data.join("sub")).unwrap();
        std::fs::write(data.join("sub").join("a.txt"), "hello").unwrap();
        let shortcut = places.desktop.join("Foo.lnk");
        std::fs::create_dir_all(&places.desktop).unwrap();
        std::fs::write(&shortcut, "lnk").unwrap();
        let mut folder = Leftover::file(Kind::Folder, &text(&data), "x");
        folder.size = tree_size(&data).0;
        let items = vec![
            folder,
            Leftover::file(Kind::File, &text(&shortcut), "x"),
            Leftover::file(Kind::Folder, &text(&places.app_data), "x"),
        ];
        let backup = make_backup(&places, "Foo", &items[..2], &mut |_, _| {}).unwrap();
        assert!(backup.unsaved().is_empty());
        let done = clean(&places, &items, Removal::Permanent, &mut |_, _| {});
        assert_eq!(done.removed.len(), 2);
        assert_eq!(done.failed.len(), 1, "the profile's AppData stays");
        assert_eq!(done.freed(Removal::Permanent), 8);
        assert_eq!(done.freed(Removal::RecycleBin), 0);
        assert!(!data.exists() && !shortcut.exists() && places.app_data.exists());
        assert_eq!(list_backups(&places), std::slice::from_ref(&backup));
        let (ok, errors) = restore(&places, &backup);
        assert_eq!((ok, errors), (2, vec![]));
        assert_eq!(
            std::fs::read_to_string(data.join("sub").join("a.txt")).unwrap(),
            "hello"
        );
        assert!(list_backups(&places)[0].restored);
        delete_backup(&places, &backup).unwrap();
        assert!(list_backups(&places).is_empty());
    }

    #[test]
    fn missing_and_replaced_files_do_not_count_as_success() {
        let root = crate::places::testing::root();
        let places = under(root.path());
        let target = places.app_data.join("Reader");
        std::fs::create_dir_all(&target).unwrap();
        let mut gone = Leftover::file(Kind::File, &text(&target.join("gone")), "test");
        gone.size = 999;
        let wrong_type = Leftover::file(Kind::File, &text(&target), "test");
        let done = clean(
            &places,
            &[gone, wrong_type],
            Removal::Permanent,
            &mut |_, _| {},
        );
        assert_eq!(done.skipped.len(), 1);
        assert_eq!(done.failed.len(), 1);
        assert!(done.removed.is_empty() && done.at_restart.is_empty());
        assert_eq!(done.freed(Removal::Permanent), 0);
        assert!(target.is_dir());
    }

    #[test]
    fn the_history_keeps_the_newest_first() {
        let root = crate::places::testing::root();
        let places = under(root.path());
        let entry = |n: &str| HistoryEntry {
            date: "2026-12-10".into(),
            program: n.into(),
            version: String::new(),
            publisher: String::new(),
            store: false,
            removed: 1,
            at_restart: 0,
            failed: 0,
            freed: 10,
            backup: None,
        };
        add_history(&places, entry("A")).unwrap();
        add_history(&places, entry("B")).unwrap();
        assert_eq!(
            load_history(&places)
                .iter()
                .map(|e| e.program.as_str())
                .collect::<Vec<_>>(),
            ["B", "A"]
        );
    }

    #[test]
    fn stamps_sort_by_time() {
        let s = stamp();
        assert_eq!(s.len(), 15);
        assert_eq!(&s[8..9], "-");
    }
}

//! Optional backup, removal and restore of leftovers; uninstall history.

use crate::scan::{Kind, Leftover, hkey, task_file};
use crate::util::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use winreg::RegValue;
use winreg::enums::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupItem {
    pub item: Leftover,
    pub stored: String,
    #[serde(default)]
    pub reg_type: u32,
    #[serde(default)]
    pub reg_bytes: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Backup {
    pub id: String,
    pub program: String,
    pub date: String,
    pub items: Vec<BackupItem>,
    #[serde(default)]
    pub restored: bool,
}

pub fn backups_dir() -> PathBuf {
    data_dir().join("backups")
}

fn safe(s: &str) -> String {
    s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).take(40).collect()
}

/// Like `copy_tree` but stops at the first file that cannot be copied (used for backups).
pub fn copy_tree_strict(from: &Path, to: &Path) -> std::io::Result<()> {
    let md = std::fs::symlink_metadata(from)?;
    if md.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            let p = e.path();
            if is_reparse(&std::fs::symlink_metadata(&p)?) {
                continue;
            }
            copy_tree_strict(&p, &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from, to).map(|_| ())
    }
}

pub fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let md = std::fs::symlink_metadata(from)?;
    if md.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)?.flatten() {
            let p = e.path();
            if let Ok(m) = std::fs::symlink_metadata(&p) {
                if is_reparse(&m) {
                    continue;
                }
            }
            let _ = copy_tree(&p, &to.join(e.file_name()));
        }
        Ok(())
    } else {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from, to).map(|_| ())
    }
}

/// Copy every item into a new backup folder before it is removed.
pub fn make_backup(program: &str, items: &[Leftover], mut progress: impl FnMut(&str)) -> Backup {
    let id = format!("{}_{}", file_stamp(), safe(program));
    let dir = backups_dir().join(&id);
    ensure_dir(&dir);
    let mut out = vec![];
    for (i, it) in items.iter().enumerate() {
        progress(&format!("Backup {}/{}: {}", i + 1, items.len(), it.display()));
        let mut b = BackupItem { item: it.clone(), stored: String::new(), reg_type: 0, reg_bytes: vec![] };
        match it.kind {
            Kind::RegKey => {
                let f = format!("reg_{i}.reg");
                let (ok, _) = run_quiet("reg", &["export", &format!("{}\\{}", it.hive, it.path), &dir.join(&f).to_string_lossy(), "/y", "/reg:64"]);
                if ok {
                    b.stored = f;
                }
            }
            Kind::Service => {
                let f = format!("svc_{i}.reg");
                let (ok, _) = run_quiet("reg", &["export", &format!("HKLM\\SYSTEM\\CurrentControlSet\\Services\\{}", it.path), &dir.join(&f).to_string_lossy(), "/y", "/reg:64"]);
                if ok {
                    b.stored = f;
                }
            }
            Kind::RegValue => {
                if let Ok(k) = hkey(&it.hive).open_subkey_with_flags(&it.path, KEY_READ | KEY_WOW64_64KEY) {
                    if let Ok(v) = k.get_raw_value(&it.value) {
                        b.reg_type = v.vtype as u32;
                        b.reg_bytes = v.bytes.to_vec();
                        b.stored = "valore".into();
                    }
                }
            }
            Kind::File | Kind::Folder => {
                let f = format!("files/{i}");
                match copy_tree_strict(Path::new(&it.path), &dir.join(&f)) {
                    Ok(()) => b.stored = f,
                    Err(_) => {
                        let _ = std::fs::remove_dir_all(dir.join(&f));
                        let _ = std::fs::remove_file(dir.join(&f));
                    }
                }
            }
            Kind::Task => {
                let f = format!("task_{i}.xml");
                if std::fs::copy(task_file(&it.path), dir.join(&f)).is_ok() {
                    b.stored = f;
                }
            }
        }
        out.push(b);
    }
    let backup = Backup { id, program: program.to_string(), date: now_stamp(), items: out, restored: false };
    let _ = std::fs::write(dir.join("manifest.json"), serde_json::to_string_pretty(&backup).unwrap_or_default());
    backup
}

/// Items whose copy could not be saved: with backup on, they must not be deleted.
pub fn not_backed_up(b: &Backup) -> Vec<Leftover> {
    b.items.iter().filter(|i| i.stored.is_empty()).map(|i| i.item.clone()).collect()
}

pub fn list_backups() -> Vec<Backup> {
    let mut v: Vec<Backup> = std::fs::read_dir(backups_dir())
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| std::fs::read_to_string(e.path().join("manifest.json")).ok())
                .filter_map(|s| serde_json::from_str(&s).ok())
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.date.cmp(&a.date));
    v
}

pub fn backup_size(b: &Backup) -> u64 {
    tree_size(&backups_dir().join(&b.id)).0
}

fn schedule_delete_on_reboot(p: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
    let mut ok = true;
    if p.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                ok &= schedule_delete_on_reboot(&e.path());
            }
        }
    }
    let w = wide(&p.to_string_lossy());
    ok & (unsafe { MoveFileExW(w.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) } != 0)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CleanResult {
    pub removed: Vec<Leftover>,
    pub on_reboot: Vec<Leftover>,
    pub failed: Vec<(Leftover, String)>,
}

/// Remove one leftover. Ok(true) = gone now, Ok(false) = scheduled for next restart.
pub fn remove(it: &Leftover, to_recycle_bin: bool) -> Result<bool, String> {
    match it.kind {
        Kind::RegKey => {
            let (parent, child) = it.path.rsplit_once('\\').ok_or("percorso non valido")?;
            let k = hkey(&it.hive)
                .open_subkey_with_flags(parent, KEY_ALL_ACCESS | KEY_WOW64_64KEY)
                .map_err(|e| e.to_string())?;
            k.delete_subkey_all(child).map_err(|e| e.to_string())?;
            Ok(true)
        }
        Kind::RegValue => {
            let k = hkey(&it.hive)
                .open_subkey_with_flags(&it.path, KEY_SET_VALUE | KEY_WOW64_64KEY)
                .map_err(|e| e.to_string())?;
            k.delete_value(&it.value).map_err(|e| e.to_string())?;
            Ok(true)
        }
        Kind::File | Kind::Folder => {
            let p = Path::new(&it.path);
            if !p.exists() {
                return Ok(true);
            }
            if is_protected_dir(&it.path) {
                return Err("cartella di sistema protetta".into());
            }
            let res = if to_recycle_bin {
                trash::delete(p).map_err(|e| e.to_string())
            } else if p.is_dir() {
                std::fs::remove_dir_all(p).map_err(|e| e.to_string())
            } else {
                std::fs::remove_file(p).map_err(|e| e.to_string())
            };
            match res {
                Ok(()) if !p.exists() => Ok(true),
                other => {
                    if schedule_delete_on_reboot(p) {
                        Ok(false)
                    } else {
                        Err(other.err().unwrap_or_else(|| "file in uso".into()))
                    }
                }
            }
        }
        Kind::Task => {
            let (ok, out) = run_quiet("schtasks", &["/Delete", "/TN", &it.path, "/F"]);
            if ok { Ok(true) } else { Err(out.trim().to_string()) }
        }
        Kind::Service => {
            let _ = run_quiet("sc", &["stop", &it.path]);
            let (ok, out) = run_quiet("sc", &["delete", &it.path]);
            if ok { Ok(true) } else { Err(out.trim().to_string()) }
        }
    }
}

pub fn clean(items: &[Leftover], to_recycle_bin: bool, mut progress: impl FnMut(&str)) -> CleanResult {
    let mut r = CleanResult::default();
    // services and tasks first, then values, keys, files
    let mut ordered: Vec<&Leftover> = items.iter().collect();
    ordered.sort_by_key(|l| match l.kind {
        Kind::Service => 0,
        Kind::Task => 1,
        Kind::RegValue => 2,
        Kind::RegKey => 3,
        Kind::File => 4,
        Kind::Folder => 5,
    });
    for (i, it) in ordered.iter().enumerate() {
        progress(&format!("Eliminazione {}/{}: {}", i + 1, items.len(), it.display()));
        match remove(it, to_recycle_bin) {
            Ok(true) => r.removed.push((*it).clone()),
            Ok(false) => r.on_reboot.push((*it).clone()),
            Err(e) => r.failed.push(((*it).clone(), e)),
        }
    }
    r
}

/// Put everything in a backup back where it was.
pub fn restore(b: &Backup) -> (usize, Vec<String>) {
    let dir = backups_dir().join(&b.id);
    let mut ok = 0;
    let mut errors = vec![];
    for bi in &b.items {
        if bi.stored.is_empty() {
            continue;
        }
        let it = &bi.item;
        let res: Result<(), String> = match it.kind {
            Kind::RegKey | Kind::Service => {
                let (s, out) = run_quiet("reg", &["import", &dir.join(&bi.stored).to_string_lossy(), "/reg:64"]);
                if s { Ok(()) } else { Err(out) }
            }
            Kind::RegValue => hkey(&it.hive)
                .create_subkey_with_flags(&it.path, KEY_SET_VALUE | KEY_WOW64_64KEY)
                .and_then(|(k, _)| {
                    let v = RegValue { bytes: bi.reg_bytes.clone().into(), vtype: reg_type(bi.reg_type) };
                    k.set_raw_value(&it.value, &v)
                })
                .map_err(|e| e.to_string()),
            Kind::File | Kind::Folder => copy_tree(&dir.join(&bi.stored), Path::new(&it.path)).map_err(|e| e.to_string()),
            Kind::Task => {
                let (s, out) = run_quiet("schtasks", &["/Create", "/TN", &it.path, "/XML", &dir.join(&bi.stored).to_string_lossy(), "/F"]);
                if s { Ok(()) } else { Err(out) }
            }
        };
        match res {
            Ok(()) => ok += 1,
            Err(e) => errors.push(format!("{}: {}", it.display(), e.trim())),
        }
    }
    let mut nb = b.clone();
    nb.restored = true;
    let _ = std::fs::write(dir.join("manifest.json"), serde_json::to_string_pretty(&nb).unwrap_or_default());
    (ok, errors)
}

fn reg_type(t: u32) -> RegType {
    match t {
        1 => REG_SZ,
        2 => REG_EXPAND_SZ,
        3 => REG_BINARY,
        4 => REG_DWORD,
        5 => REG_DWORD_BIG_ENDIAN,
        6 => REG_LINK,
        7 => REG_MULTI_SZ,
        11 => REG_QWORD,
        _ => REG_NONE,
    }
}

pub fn delete_backup(b: &Backup) {
    let _ = std::fs::remove_dir_all(backups_dir().join(&b.id));
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub date: String,
    pub program: String,
    pub version: String,
    pub publisher: String,
    pub files: usize,
    pub registry: usize,
    pub tasks: usize,
    pub services: usize,
    pub on_reboot: usize,
    pub failed: usize,
    pub freed: u64,
    pub backup: Option<String>,
    pub status: String,
}

fn history_file() -> PathBuf {
    data_dir().join("history.json")
}

pub fn load_history() -> Vec<HistoryEntry> {
    std::fs::read_to_string(history_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn add_history(e: HistoryEntry) {
    let mut h = load_history();
    h.insert(0, e);
    ensure_dir(&data_dir());
    let _ = std::fs::write(history_file(), serde_json::to_string_pretty(&h).unwrap_or_default());
}

pub fn save_history(h: &[HistoryEntry]) {
    ensure_dir(&data_dir());
    let _ = std::fs::write(history_file(), serde_json::to_string_pretty(h).unwrap_or_default());
}

pub fn summarize(r: &CleanResult) -> (usize, usize, usize, usize, u64) {
    let mut f = 0;
    let mut g = 0;
    let mut t = 0;
    let mut s = 0;
    let mut size = 0;
    for l in r.removed.iter().chain(r.on_reboot.iter()) {
        match l.kind {
            Kind::File | Kind::Folder => {
                f += 1;
                size += l.size;
            }
            Kind::RegKey | Kind::RegValue => g += 1,
            Kind::Task => t += 1,
            Kind::Service => s += 1,
        }
    }
    (f, g, t, s, size)
}

/// Create a Windows restore point (needs administrator rights and System Restore on).
pub fn create_restore_point(desc: &str) -> (bool, String) {
    let cmd = format!(
        "Checkpoint-Computer -Description '{}' -RestorePointType APPLICATION_UNINSTALL -ErrorAction Stop",
        desc.replace('\'', "")
    );
    run_quiet("powershell", &["-NoProfile", "-NonInteractive", "-Command", &cmd])
}

#[cfg(test)]
mod tests {
    use super::*;
    // Round trip on a throwaway HKCU key and a temp folder: backup -> remove -> restore.
    #[test]
    fn backup_remove_restore_round_trip() {
        let key = "Software\\SgombroSelfTest";
        let (k, _) = hkey("HKCU").create_subkey(key).unwrap();
        k.set_value("Prova", &"valore").unwrap();
        let tmp = std::env::temp_dir().join("sgombro_selftest");
        std::fs::create_dir_all(tmp.join("sub")).unwrap();
        std::fs::write(tmp.join("sub").join("a.txt"), "ciao").unwrap();
        let items = vec![
            Leftover { kind: Kind::RegValue, hive: "HKCU".into(), path: key.into(), value: "Prova".into(), note: String::new(), size: 0, checked: true, logged: false },
            Leftover { kind: Kind::Folder, hive: String::new(), path: tmp.to_string_lossy().into(), value: String::new(), note: String::new(), size: 4, checked: true, logged: false },
        ];
        let b = make_backup("selftest", &items, |_| {});
        let r = clean(&items, false, |_| {});
        assert_eq!(r.removed.len(), 2, "{:?}", r.failed);
        assert!(!tmp.exists());
        let (ok, errs) = restore(&b);
        assert_eq!(ok, 2, "{errs:?}");
        assert_eq!(std::fs::read_to_string(tmp.join("sub").join("a.txt")).unwrap(), "ciao");
        let v: String = hkey("HKCU").open_subkey(key).unwrap().get_value("Prova").unwrap();
        assert_eq!(v, "valore");
        // tidy up
        hkey("HKCU").delete_subkey_all(key).unwrap();
        std::fs::remove_dir_all(&tmp).unwrap();
        delete_backup(&b);
    }
}

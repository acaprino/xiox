//! Registry scanner: lists broken or leftover registry entries by category, backs up the keys and repairs them.
//!
//! A repair deletes the entry, so an entry is listed only when the file it names is certainly gone
//! ([`target`]): every way to read the value, on a fixed disk, with nothing left where a 32-bit
//! program would look, outside Windows' own folder and the packaged apps. A COM class or a type
//! library is listed only when none of its files is left.

mod entry;
mod target;
#[cfg(test)]
mod tests;

use entry::Evidence;

use crate::{regbackup, sys, sysclean};
use std::path::{Path, PathBuf};
use target::{Disk, Judge, Seen, Verdict};
use winreg::enums::*;
use winreg::RegKey;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Root {
    Hkcu,
    Hklm,
}

impl Root {
    pub fn short(self) -> &'static str {
        match self {
            Root::Hkcu => "HKCU",
            Root::Hklm => "HKLM",
        }
    }
    fn rule_root(self) -> xiox_rules::RegRoot {
        match self {
            Root::Hkcu => xiox_rules::RegRoot::Hkcu,
            Root::Hklm => xiox_rules::RegRoot::Hklm,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Fix {
    DeleteValue { root: Root, path: String, value: String },
    DeleteKey { root: Root, path: String },
}

impl Fix {
    pub fn key_text(&self) -> String {
        match self {
            Fix::DeleteValue { root, path, .. } | Fix::DeleteKey { root, path } => {
                format!("{}\\{}", root.short(), path)
            }
        }
    }
    pub(crate) fn target_text(&self) -> String {
        match self {
            Fix::DeleteValue { value, .. } => {
                format!("{} · {}", self.key_text(), if value.is_empty() { "(Default)" } else { value })
            }
            Fix::DeleteKey { .. } => self.key_text(),
        }
    }

    fn export_key(&self) -> (Root, String) {
        match self {
            Fix::DeleteValue { root, path, .. } | Fix::DeleteKey { root, path } => (*root, path.clone()),
        }
    }
}

#[derive(Clone)]
#[allow(dead_code)]
pub struct Issue {
    pub category: usize,
    pub problem: String,
    pub data: String,
    pub fix: Fix,
    pub selected: bool,
    pub(crate) evidence: Option<Evidence>,
}

pub struct Category {
    pub name: &'static str,
    pub default_on: bool,
}

pub const CATEGORIES: &[Category] = &[
    Category { name: "Missing shared DLLs", default_on: true },
    Category { name: "Unused file extensions", default_on: true },
    Category { name: "ActiveX and class problems", default_on: true },
    Category { name: "Type libraries", default_on: true },
    Category { name: "Fonts", default_on: true },
    Category { name: "Application paths", default_on: true },
    Category { name: "Help files", default_on: true },
    Category { name: "Installer folders", default_on: true },
    Category { name: "Obsolete software", default_on: true },
    Category { name: "Run at startup", default_on: true },
    Category { name: "MUI cache", default_on: true },
];

/// The keys of a COM class that name the file that serves it.
const SERVERS: &[&str] = &["InprocServer32", "LocalServer32"];

/// What follows the program's path in the name of a MUI cache value.
const MUI_TAGS: &[&str] = &["FriendlyAppName", "ApplicationCompany"];

/// The real disk. Only a fixed disk that is there is judged, and a path is gone only when it is
/// truly missing (`sysclean::truly_missing`: errors 2 and 3, no link on the way).
struct RealDisk {
    env: xiox_rules::Env,
}

impl Disk for RealDisk {
    fn look(&self, path: &str) -> Seen {
        let p = Path::new(path);
        if !sysclean::on_fixed_volume(p) {
            return Seen::Unknown;
        }
        match std::fs::metadata(p) {
            Ok(md) if md.is_dir() => Seen::Folder,
            Ok(_) => Seen::File,
            Err(_) if sysclean::truly_missing(p) => Seen::Gone,
            Err(_) => Seen::Unknown,
        }
    }

    fn twins(&self, path: &str) -> Vec<String> {
        sysclean::wow64_twins(Path::new(path), &self.env)
            .iter()
            .filter_map(|p| p.to_str().map(str::to_string))
            .collect()
    }
}

/// A lookup error (including access denied) never proves that an association is broken.
fn progid_missing(progid: &str) -> bool {
    if progid.is_empty() || progid != progid.trim() || progid.contains(['\\', '/', '%']) {
        return false;
    }
    let classes = RegKey::predef(HKEY_CLASSES_ROOT);
    [KEY_WOW64_64KEY, KEY_WOW64_32KEY].into_iter().all(|view| {
        classes.open_subkey_with_flags(progid, KEY_READ | view).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    })
}

/// The same decision runs during the scan and on the transaction's fresh data.
fn diagnose(
    category: usize,
    fix: &Fix,
    evidence: &Evidence,
    judge: &Judge<'_>,
    missing: &dyn Fn(&str) -> bool,
) -> Option<(&'static str, String)> {
    let file = |raw: &str| judge.file(&sys::expand_env(raw));
    match (fix, evidence) {
        (Fix::DeleteValue { root, path, value: name }, Evidence::Value(raw)) => {
            if name.is_empty() && category != 1 {
                return None;
            }
            match category {
                0 => Some(("Missing shared DLL", file(name).gone()?)),
                1 => {
                    let ext = path.rsplit('\\').next()?;
                    let progid = raw.text()?;
                    if !ext.starts_with('.')
                        || ext.len() < 2
                        || *root != Root::Hkcu
                        || !name.is_empty()
                        || xiox_rules::reg_allowed(root.rule_root(), path, None).is_err()
                        || !missing(&progid)
                    {
                        return None;
                    }
                    Some(("Unused file extension", format!("{ext} → {progid}")))
                }
                4 => {
                    let data = raw.text()?;
                    file(&data).gone()?;
                    Some(("Missing font", format!("{name}: {data}")))
                }
                6 => {
                    let folder = raw.text()?;
                    if folder.is_empty() || name.contains(['\\', '/', ':']) {
                        return None;
                    }
                    let full = format!("{}\\{name}", sys::expand_env(&folder).trim_end_matches('\\'));
                    Some(("Missing help file", judge.file(&full).gone()?))
                }
                7 => Some(("Missing installer folder", judge.folder(name).gone()?)),
                9 => {
                    let p = file(&raw.text()?).gone()?;
                    Some(("Missing startup program", format!("{name}: {p}")))
                }
                10 => {
                    let (program, _) = name.rsplit_once('.').filter(|(_, tag)| MUI_TAGS.contains(tag))?;
                    Some(("Invalid MUI entry", file(program).gone()?))
                }
                _ => None,
            }
        }
        (Fix::DeleteKey { path, .. }, Evidence::Key(key)) => match category {
            2 => {
                // AppID can redirect activation to a service or surrogate. Saved classes with
                // another activation mechanism cannot be diagnosed from a missing DLL alone.
                if key.value("AppID").is_some()
                    || ["TreatAs", "AutoTreatAs", "InprocServer", "LocalServer", "InprocHandler", "InprocHandler32"]
                        .iter()
                        .any(|name| key.child(name).is_some())
                {
                    return None;
                }
                let servers = SERVERS.iter().filter_map(|s| key.child(s));
                let mut files = Vec::new();
                for server in servers {
                    if !server.children.is_empty() || server.value("ServerExecutable").is_some() {
                        return None;
                    }
                    files.push(file(&server.text("")?));
                }
                Some(("ActiveX/COM class with a missing file", Verdict::all_gone(files)?))
            }
            3 => {
                let mut files = Vec::new();
                for language in key.children.values() {
                    for (platform, registration) in &language.children {
                        if !["win32", "win64"].iter().any(|p| platform.eq_ignore_ascii_case(p)) {
                            return None;
                        }
                        files.push(file(&registration.text("")?));
                    }
                }
                Some(("Missing type library", Verdict::all_gone(files)?))
            }
            5 => {
                if !key.children.is_empty() || key.value("DropTarget").is_some() {
                    return None;
                }
                Some(("Invalid application path", file(&key.text("")?).gone()?))
            }
            8 => {
                if !key.children.is_empty()
                    || ["WindowsInstaller", "SystemComponent", "NoRemove"]
                        .iter()
                        .any(|name| key.value(name).is_some_and(|v| !v.zero_dword()))
                {
                    return None;
                }
                // A lost uninstaller alone is not evidence that the program is gone.
                for field in ["InstallLocation", "QuietUninstallString", "DisplayIcon", "ModifyPath"] {
                    if let Some(value) = key.value(field) {
                        let text = value.text()?;
                        if !text.trim().is_empty() {
                            file(&text).gone()?;
                        }
                    }
                }
                let cmd = key.text("UninstallString")?;
                if cmd.to_lowercase().contains("msiexec") {
                    return None;
                }
                let p = file(&cmd).gone()?;
                let name = key.text("DisplayName").unwrap_or_else(|| path.rsplit('\\').next().unwrap_or(path).into());
                Some(("Obsolete software", format!("{name} ({p})")))
            }
            _ => None,
        },
        _ => None,
    }
}

fn candidates(category: usize, progress: &dyn Fn(&str), mut visit: impl FnMut(Fix, Evidence)) {
    use Root::{Hkcu, Hklm};
    let paths: &[(Root, &str)] = match category {
        0 => &[
            (Hklm, r"SOFTWARE\Microsoft\Windows\CurrentVersion\SharedDlls"),
            (Hklm, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\SharedDlls"),
        ],
        1 => &[(Hkcu, r"Software\Classes")],
        2 => &[(Hkcu, r"Software\Classes\CLSID"), (Hklm, r"SOFTWARE\Classes\CLSID")],
        3 => &[(Hklm, r"SOFTWARE\Classes\TypeLib")],
        4 => &[
            (Hklm, r"Software\Microsoft\Windows NT\CurrentVersion\Fonts"),
            (Hkcu, r"Software\Microsoft\Windows NT\CurrentVersion\Fonts"),
        ],
        5 => &[
            (Hklm, r"Software\Microsoft\Windows\CurrentVersion\App Paths"),
            (Hkcu, r"Software\Microsoft\Windows\CurrentVersion\App Paths"),
        ],
        6 => &[
            (Hklm, r"Software\Microsoft\Windows\Help"),
            (Hklm, r"Software\Microsoft\Windows\HTML Help"),
            (Hkcu, r"Software\Microsoft\Windows\Help"),
            (Hkcu, r"Software\Microsoft\Windows\HTML Help"),
        ],
        7 => &[(Hklm, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\Folders")],
        8 => &[
            (Hklm, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"),
            (Hklm, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"),
            (Hkcu, r"Software\Microsoft\Windows\CurrentVersion\Uninstall"),
        ],
        9 => &[
            (Hkcu, r"Software\Microsoft\Windows\CurrentVersion\Run"),
            (Hklm, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run"),
            (Hklm, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run"),
        ],
        10 => &[(Hkcu, r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache")],
        _ => &[],
    };
    for &(root, base) in paths {
        progress(base);
        let Ok(Some(key)) = entry::open(root, base) else { continue };
        let Ok(info) = key.query_info() else { continue };
        if !matches!(category, 1 | 2 | 3 | 5 | 8) {
            if info.max_value_name_len >= 2048 {
                continue;
            }
            for (value, raw) in key.enum_values().take(info.values as usize).flatten() {
                visit(Fix::DeleteValue { root, path: base.into(), value }, Evidence::Value(raw.into()));
            }
            continue;
        }
        // A key can disappear during the scan. Bound enumeration even on persistent errors.
        for name in key.enum_keys().take(info.sub_keys as usize).flatten() {
            let path = format!("{base}\\{name}");
            match category {
                1 => {
                    if !name.starts_with('.') {
                        continue;
                    }
                    if let Some(raw) = entry::association(&key, &name) {
                        // Only the association itself. Keep Content Type and every other named value.
                        visit(Fix::DeleteValue { root, path, value: String::new() }, Evidence::Value(raw));
                    }
                }
                3 => {
                    let Ok(Some(guid)) = entry::open(root, &path) else { continue };
                    let Ok(info) = guid.query_info() else { continue };
                    for version in guid.enum_keys().take(info.sub_keys as usize).flatten() {
                        if let Some(branch) = entry::scan_key(&guid, &version) {
                            visit(Fix::DeleteKey { root, path: format!("{path}\\{version}") }, Evidence::Key(branch));
                        }
                    }
                }
                _ => {
                    if let Some(branch) = entry::scan_key(&key, &name) {
                        visit(Fix::DeleteKey { root, path }, Evidence::Key(branch));
                    }
                }
            }
        }
    }
}

pub fn scan(category: usize, progress: &dyn Fn(&str)) -> Vec<Issue> {
    let disk = RealDisk { env: xiox_rules::Env::for_rules() };
    let Some(windir) = disk.env.get("windir") else { return Vec::new() };
    let judge = Judge { disk: &disk, windir };
    let mut out = Vec::new();
    candidates(category, progress, |fix, evidence| {
        if let Some((problem, data)) = diagnose(category, &fix, &evidence, &judge, &progid_missing) {
            out.push(Issue {
                category,
                problem: problem.into(),
                data,
                fix,
                evidence: Some(evidence),
                // Whole registrations, startup, fonts, installer data and file associations need review.
                selected: matches!(category, 0 | 6 | 10),
            });
        }
    });
    out
}

fn still_broken(issue: &Issue, current: &Evidence, judge: &Judge<'_>, missing: &dyn Fn(&str) -> bool) -> bool {
    issue.evidence.as_ref() == Some(current)
        && diagnose(issue.category, &issue.fix, current, judge, missing).is_some_and(|(_, data)| data == issue.data)
}

fn apply_checked(disk: &RealDisk, issue: &Issue) -> Result<(), String> {
    let windir = disk.env.get("windir").ok_or("Windows folder unavailable")?;
    let judge = Judge { disk, windir };
    entry::repair(&issue.fix, |current| still_broken(issue, current, &judge, &progid_missing))
}

/// `.reg` backup of the keys the repairs touch, in `Documents\Xiox\registry-backup-<stamp>.reg`
/// (`_2`, `_3`… if the name is taken), with the safe export of [`regbackup`]. The app never reads
/// it back: the user double-clicks it. `Ok(None)` if no key was requested. `Err` if even one
/// requested key cannot be saved: then nothing is repaired (see [`fix_all`]).
pub fn backup(issues: &[&Issue]) -> Result<Option<PathBuf>, String> {
    let stem = format!("registry-backup-{}", sys::stamp());
    backup_to(&sys::data_dir(), &stem, &regbackup::work_dir, &key_exists, &regbackup::reg_exe_export, issues)
}

/// Come [`backup`], con cartelle, esistenza delle chiavi ed esportazione
/// iniettate. Una chiave che non si sa se esista fa fallire tutto; una che non
/// c'è si salta.
pub fn backup_to(
    dest: &Path,
    stem: &str,
    work: &regbackup::WorkDir,
    exists: &dyn Fn(Root, &str) -> Result<bool, String>,
    export: &regbackup::Export,
    issues: &[&Issue],
) -> Result<Option<PathBuf>, String> {
    let mut keys = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for issue in issues {
        let (root, path) = issue.fix.export_key();
        if !seen.insert((root, path.clone())) {
            continue;
        }
        let full = format!("{}\\{path}", root.short());
        if exists(root, &path).map_err(|e| format!("{full}: {e}"))? {
            keys.push((root.rule_root(), path));
        }
    }
    regbackup::write_backup(dest, stem, work, export, &keys)
}

/// A required backup key in the 64-bit view. `Err` if absent or unreadable.
fn key_exists(root: Root, path: &str) -> Result<bool, String> {
    // A vanished key must not reappear after export and be repaired without a backup.
    match entry::open(root, path)? {
        Some(_) => Ok(true),
        None => Err("Key no longer exists. Scan again.".into()),
    }
}

pub(crate) fn repair(chosen: &[Issue], with_backup: bool, progress: &mut dyn FnMut(usize)) -> FixOutcome {
    let disk = RealDisk { env: xiox_rules::Env::for_rules() };
    fix_all(chosen, with_backup, &backup, &mut |issue| apply_checked(&disk, issue), progress)
}

/// Backup delle chiavi di una riparazione (in produzione [`backup`]).
pub type BackupFn<'a> = dyn Fn(&[&Issue]) -> Result<Option<PathBuf>, String> + 'a;

/// Esito di una riparazione.
#[derive(Debug, Default)]
pub struct FixOutcome {
    pub ok: usize,
    pub failed: Vec<(usize, String)>,
    pub backup: Option<PathBuf>,
    /// Backup chiesto e non riuscito: il motivo. Allora non si è riparato nulla.
    pub refused: Option<String>,
}

/// Ripara `chosen`. Con `with_backup` prima chiama `backup`: se fallisce non si
/// ripara nulla e `refused` dice perché. `progress(k)` prima della voce `k`.
pub fn fix_all(
    chosen: &[Issue],
    with_backup: bool,
    backup: &BackupFn,
    apply: &mut dyn FnMut(&Issue) -> Result<(), String>,
    progress: &mut dyn FnMut(usize),
) -> FixOutcome {
    let mut out = FixOutcome::default();
    if with_backup {
        let refs: Vec<&Issue> = chosen.iter().collect();
        match backup(&refs) {
            Ok(Some(path)) => out.backup = Some(path),
            Ok(None) => {
                out.refused = Some("No selected key could be backed up. Scan again.".into());
                return out;
            }
            Err(e) => {
                out.refused = Some(e);
                return out;
            }
        }
    }
    for (k, issue) in chosen.iter().enumerate() {
        progress(k);
        match apply(issue) {
            Ok(()) => out.ok += 1,
            Err(reason) => out.failed.push((k, format!("{} · {reason}", issue.fix.target_text()))),
        }
    }
    out
}

/// Backup e riparazione con registro, esportazione e cartelle finti: nessun
/// test tocca il registro vero o `%ProgramData%`.
#[cfg(test)]
mod backup_tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::fs;
    use std::path::PathBuf;

    fn issue(root: Root, path: &str, value: Option<&str>) -> Issue {
        let fix = match value {
            Some(v) => Fix::DeleteValue { root, path: path.into(), value: v.into() },
            None => Fix::DeleteKey { root, path: path.into() },
        };
        Issue { category: 0, problem: "p".into(), data: "d".into(), fix, selected: true, evidence: None }
    }

    /// Esportazione finta: scrive un `.reg` UTF-16 come `reg.exe`.
    fn fake_export(root: xiox_rules::RegRoot, path: &str, out: &Path) -> Result<(), String> {
        let text = format!(
            "Windows Registry Editor Version 5.00\r\n\r\n[{}\\{path}]\r\n\"x\"=\"1\"\r\n",
            crate::regbackup::root_name(root)
        );
        let mut data = vec![0xFF, 0xFE];
        for w in text.encode_utf16() {
            data.extend_from_slice(&w.to_le_bytes());
        }
        fs::write(out, data).map_err(|e| e.to_string())
    }

    fn all_exist(_: Root, _: &str) -> Result<bool, String> {
        Ok(true)
    }

    /// Cartella di lavoro finta (in produzione: solo amministratori, nome casuale).
    fn work_in(root: &Path) -> impl Fn() -> Result<PathBuf, String> + '_ {
        move || {
            for n in 0.. {
                let d = root.join(format!("work{n}"));
                if fs::create_dir(&d).is_ok() {
                    return Ok(d);
                }
            }
            unreachable!()
        }
    }

    fn reg_text(p: &Path) -> String {
        let b = fs::read(p).unwrap();
        let w: Vec<u16> = b[2..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        String::from_utf16(&w).unwrap()
    }

    fn dirs(t: &Path) -> (PathBuf, PathBuf) {
        let dest = t.join("Documenti");
        let work = t.join("admin");
        fs::create_dir_all(&dest).unwrap();
        fs::create_dir_all(&work).unwrap();
        (dest, work)
    }

    #[test]
    fn two_registry_backups_in_the_same_second_get_two_files() {
        let t = tempfile::tempdir().unwrap();
        let (dest, work_root) = dirs(t.path());
        let work = work_in(&work_root);
        let a = issue(Root::Hkcu, r"Software\FakeApp\A", None);
        let b = issue(Root::Hklm, r"SOFTWARE\FakeApp", Some("Mru"));
        let stem = "registry-backup-20261111_120000";
        let p1 = backup_to(&dest, stem, &work, &all_exist, &fake_export, &[&a]).unwrap().unwrap();
        let p2 = backup_to(&dest, stem, &work, &all_exist, &fake_export, &[&b]).unwrap().unwrap();
        assert_ne!(p1, p2);
        assert_eq!(p1.file_name().unwrap(), "registry-backup-20261111_120000.reg");
        assert_eq!(p2.file_name().unwrap(), "registry-backup-20261111_120000_2.reg");
        assert!(reg_text(&p1).contains(r"[HKCU\Software\FakeApp\A]"));
        assert!(reg_text(&p2).contains(r"[HKLM\SOFTWARE\FakeApp]"));
        // Né cartelle di lavoro né temporanei restano.
        assert_eq!(fs::read_dir(&work_root).unwrap().count(), 0);
    }

    #[test]
    fn registry_backup_fails_closed_when_a_key_does_not_export() {
        let t = tempfile::tempdir().unwrap();
        let (dest, work_root) = dirs(t.path());
        let work = work_in(&work_root);
        let a = issue(Root::Hkcu, r"Software\FakeApp\A", None);
        let b = issue(Root::Hkcu, r"Software\FakeApp\B", None);
        let export = |root: xiox_rules::RegRoot, path: &str, out: &Path| {
            if path.ends_with('B') { Err("accesso negato".to_string()) } else { fake_export(root, path, out) }
        };
        let r = backup_to(&dest, "b", &work, &all_exist, &export, &[&a, &b]);
        assert!(r.as_ref().is_err_and(|e| e.contains(r"HKCU\Software\FakeApp\B")), "{r:?}");
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&work_root).unwrap().count(), 0);
    }

    #[test]
    fn registry_backup_fails_closed_without_an_admin_work_folder() {
        let t = tempfile::tempdir().unwrap();
        let (dest, _) = dirs(t.path());
        let no_work = || Err::<PathBuf, String>("cartella di lavoro non protetta".into());
        let exported = Cell::new(0);
        let export = |root: xiox_rules::RegRoot, path: &str, out: &Path| {
            exported.set(exported.get() + 1);
            fake_export(root, path, out)
        };
        let a = issue(Root::Hkcu, r"Software\FakeApp\A", None);
        assert!(backup_to(&dest, "b", &no_work, &all_exist, &export, &[&a]).is_err());
        assert_eq!(exported.get(), 0);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    }

    /// Una chiave che non si sa se esista (errore di apertura) fa fallire il
    /// backup; una che non c'è si salta (non c'è niente da riparare).
    #[test]
    fn registry_backup_checks_existence_strictly() {
        let t = tempfile::tempdir().unwrap();
        let (dest, work_root) = dirs(t.path());
        let work = work_in(&work_root);
        let gone = issue(Root::Hkcu, r"Software\FakeApp\Gone", None);
        let broken = issue(Root::Hkcu, r"Software\FakeApp\Broken", None);
        let exists = |_: Root, p: &str| match p {
            r"Software\FakeApp\Gone" => Ok(false),
            r"Software\FakeApp\Broken" => Err("accesso negato".to_string()),
            _ => Ok(true),
        };
        assert_eq!(backup_to(&dest, "b", &work, &exists, &fake_export, &[&gone]), Ok(None));
        assert!(backup_to(&dest, "b", &work, &exists, &fake_export, &[&gone, &broken]).is_err());
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    }

    #[test]
    fn registry_backup_refuses_a_destination_that_is_a_link() {
        let t = tempfile::tempdir().unwrap();
        let target = t.path().join("altrove");
        fs::create_dir_all(&target).unwrap();
        let dest = t.path().join("Documenti");
        let ok = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&dest)
            .arg(&target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("giunzione non creata: test saltato");
            return;
        }
        let work = work_in(t.path());
        let a = issue(Root::Hkcu, r"Software\FakeApp\A", None);
        let r = backup_to(&dest, "b", &work, &all_exist, &fake_export, &[&a]);
        assert!(r.is_err(), "{r:?}");
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    }

    /// Backup chiesto e non riuscito: nessuna riparazione, e il motivo.
    #[test]
    fn failed_backup_stops_the_repair() {
        let chosen = vec![issue(Root::Hkcu, r"Software\FakeApp\A", None)];
        let applied = RefCell::new(Vec::new());
        let out = fix_all(
            &chosen,
            true,
            &|_| Err("reg.exe ended with code 1".to_string()),
            &mut |f| {
                applied.borrow_mut().push(f.fix.key_text());
                Ok(())
            },
            &mut |_| {},
        );
        assert!(applied.borrow().is_empty());
        assert_eq!((out.ok, out.failed.len(), out.backup.clone()), (0, 0, None));
        assert!(out.refused.as_deref().is_some_and(|r| r.contains("reg.exe ended with code 1")), "{:?}", out.refused);
    }

    #[test]
    fn repair_runs_after_a_good_backup_or_without_one() {
        let chosen = vec![
            issue(Root::Hkcu, r"Software\FakeApp\A", None),
            issue(Root::Hkcu, r"Software\FakeApp\B", Some("v")),
        ];
        let backups = Cell::new(0);
        let backup = |_: &[&Issue]| {
            backups.set(backups.get() + 1);
            Ok(Some(PathBuf::from(r"C:\finto\registry-backup-x.reg")))
        };
        let mut n = 0;
        let out = fix_all(
            &chosen,
            true,
            &backup,
            &mut |_| {
                n += 1;
                if n == 1 {
                    Ok(())
                } else {
                    Err("changed".into())
                }
            },
            &mut |_| {},
        );
        assert_eq!((out.ok, out.failed.len(), out.refused.clone()), (1, 1, None));
        assert_eq!(out.backup, Some(PathBuf::from(r"C:\finto\registry-backup-x.reg")));
        assert_eq!(backups.get(), 1);
        // Senza backup chiesto: non si chiama e si ripara come prima.
        let out = fix_all(&chosen, false, &backup, &mut |_| Ok(()), &mut |_| {});
        assert_eq!((out.ok, out.failed.len(), out.backup, out.refused), (2, 0, None, None));
        assert_eq!(backups.get(), 1);
    }
}

#[cfg(test)]
mod live {
    #[test]
    #[ignore]
    fn scan_all() {
        for c in 0..super::CATEGORIES.len() {
            let t = std::time::Instant::now();
            let v = super::scan(c, &|_| {});
            println!("{} -> {} issues in {:?}", super::CATEGORIES[c].name, v.len(), t.elapsed());
            for i in v.iter().take(4) {
                println!("    {} | {} | {}", i.problem, i.data, i.fix.key_text());
            }
        }
    }
}

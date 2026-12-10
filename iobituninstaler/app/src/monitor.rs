//! Install monitor. The original logs changes with kernel filter drivers; this rebuild compares
//! a snapshot taken before the install with one taken after it (no drivers needed).
//! The background "daemon" is this same program started with `--daemon`.

use crate::programs::list_programs;
use crate::scan::{Kind, Leftover};
use crate::util::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use winreg::RegKey;
use winreg::enums::*;

/// The original stops monitoring after one hour ("Install Monitor OverTime 1H").
pub const MONITOR_LIMIT: Duration = Duration::from_secs(60 * 60);
const POLL: Duration = Duration::from_secs(2);
const BASELINE_REFRESH: Duration = Duration::from_secs(30 * 60);
const SETTLE: Duration = Duration::from_secs(15);

/// Processes never treated as installers (UninstallMonitor.exe ignore list + Windows servicing).
const IGNORE_PROCESSES: &[&str] = &[
    "explorer.exe", "iexplore.exe", "opera.exe", "safari.exe", "chrome.exe", "firefox.exe",
    "microsoftedge.exe", "msedge.exe", "svchost.exe", "services.exe", "cmd.exe", "taskeng.exe",
    "consent.exe", "trustedinstaller.exe", "tiworker.exe", "setuphost.exe", "setupplatform.exe",
    "installagent.exe", "sgombro.exe", "microsoftedgeupdate.exe", "onedrivesetup.exe",
];

pub fn is_installer(name: &str) -> bool {
    let n = name.to_lowercase();
    if IGNORE_PROCESSES.contains(&n.as_str()) || n.starts_with("unins") || n.starts_with("au_") {
        return false;
    }
    n.contains("setup") || n.contains("install") || n.contains("instal") || n.ends_with(".tmp") && n.starts_with("is-")
}

#[derive(Default, Clone)]
pub struct Snapshot {
    pub keys: HashSet<String>,
    pub values: HashMap<String, u64>,
    pub files: HashSet<String>,
    pub uninstall: HashMap<String, String>,
}

const REG_ROOTS: &[(&str, &str)] = &[
    ("HKLM", "SOFTWARE"),
    ("HKCU", "Software"),
    ("HKLM", "SYSTEM\\CurrentControlSet\\Services"),
];

const REG_NOISE: &[&str] = &[
    "\\microsoft\\windows\\currentversion\\explorer",
    "\\classes\\local settings",
    "\\microsoft\\windows defender",
    "\\microsoft\\windows search",
    "\\microsoft\\windows\\currentversion\\installer\\userdata\\s-1-5-18\\components",
    "\\classes\\installer\\components",
    "\\microsoft\\windows nt\\currentversion\\appcompatflags",
    "\\microsoft\\windows\\currentversion\\cloudstore",
    "\\microsoft\\windows\\currentversion\\applistbackup",
    "\\microsoft\\windows\\currentversion\\diagnostics",
    "\\microsoft\\windows\\windowsupdate",
    "\\microsoft\\cryptography",
    "\\microsoft\\sqmclient",
    "\\microsoft\\windows nt\\currentversion\\notifications",
    "\\microsoft\\windows\\currentversion\\notifications",
    "\\microsoft\\windows\\shell\\bags",
    "\\microsoft\\windows\\currentversion\\capabilityaccessmanager",
    "\\microsoft\\office\\",
    "\\microsoft\\edge",
    "\\google\\chrome",
    "\\mozilla",
];

/// Keys whose values are watched one by one (startup items, shared DLLs, firewall).
fn watched_value_keys() -> Vec<(&'static str, String)> {
    let mut v = vec![];
    for (h, root) in [("HKCU", "Software"), ("HKLM", "SOFTWARE"), ("HKLM", "SOFTWARE\\WOW6432Node")] {
        v.push((h, format!("{root}\\Microsoft\\Windows\\CurrentVersion\\Run")));
        v.push((h, format!("{root}\\Microsoft\\Windows\\CurrentVersion\\RunOnce")));
    }
    v.push(("HKLM", "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\SharedDLLs".into()));
    v.push(("HKLM", "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\SharedDLLs".into()));
    v.push(("HKLM", "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Installer\\Folders".into()));
    v.push(("HKLM", "SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy\\FirewallRules".into()));
    v
}

fn file_roots() -> Vec<String> {
    let mut v: Vec<String> = ["ProgramFiles", "ProgramFiles(x86)", "ProgramData", "APPDATA", "LOCALAPPDATA"]
        .iter()
        .map(|k| env(k))
        .collect();
    let up = env("USERPROFILE");
    v.push(format!("{up}\\AppData\\LocalLow"));
    v.push(format!("{up}\\Desktop"));
    v.push(format!("{}\\Desktop", env("PUBLIC")));
    v.push(format!("{}\\System32\\Tasks", env("SystemRoot")));
    v.push(format!("{}\\System32\\drivers", env("SystemRoot")));
    v.retain(|s| !s.trim().is_empty() && Path::new(s).exists());
    v.sort();
    v.dedup();
    v
}

const FILE_NOISE: &[&str] = &[
    "\\temp\\", "\\tmp\\", "\\inetcache\\", "\\cache\\", "\\caches\\", "\\crashdumps\\",
    "\\code cache\\", "\\gpucache\\", "\\d3dscache\\", "\\packages\\", "\\microsoft\\windows\\",
    "\\microsoft\\edge\\", "\\google\\chrome\\", "\\mozilla\\firefox\\profiles\\", "\\nvidia",
    "\\windows defender\\", "\\microsoft\\onedrive\\", "\\wer\\", "\\diagnosis\\", "\\sgombro\\",
    "\\microsoft\\teams\\", "\\connecteddevicesplatform\\", "\\microsoft\\windows defender",
    "\\node_modules\\", "\\.git\\", "\\site-packages\\", "\\__pycache__\\", "\\.cache\\",
];

fn noisy_file(p: &str) -> bool {
    let l = format!("{}\\", p.to_lowercase());
    if l.contains("\\start menu\\") || l.ends_with("\\microsoft\\windows\\") {
        return false; // shortcuts matter even though they live under Microsoft\Windows
    }
    FILE_NOISE.iter().any(|n| l.contains(n))
}

fn noisy_key(p: &str) -> bool {
    let l = p.to_lowercase();
    REG_NOISE.iter().any(|n| l.contains(n))
}

fn hash_bytes(b: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

pub fn take_snapshot(stop: &dyn Fn() -> bool) -> Snapshot {
    let mut s = Snapshot::default();
    for (hive, root) in REG_ROOTS {
        let hk = RegKey::predef(if *hive == "HKCU" { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE });
        let mut stack: Vec<(String, usize)> = vec![(root.to_string(), 0)];
        while let Some((path, depth)) = stack.pop() {
            if stop() {
                return s;
            }
            let Ok(k) = hk.open_subkey_with_flags(&path, KEY_READ | KEY_WOW64_64KEY) else { continue };
            let lower = path.to_lowercase();
            // Classes is huge: three levels below it are enough to see new registrations
            let max = if let Some(i) = lower.find("\\classes") { lower[..i].matches('\\').count() + 4 } else { 9 };
            for sub in k.enum_keys().flatten() {
                let p = format!("{path}\\{sub}");
                if noisy_key(&p) {
                    continue;
                }
                s.keys.insert(format!("{hive}\\{p}"));
                if depth + 1 < max {
                    stack.push((p, depth + 1));
                }
            }
        }
    }
    for (hive, path) in watched_value_keys() {
        let hk = RegKey::predef(if hive == "HKCU" { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE });
        if let Ok(k) = hk.open_subkey_with_flags(&path, KEY_READ | KEY_WOW64_64KEY) {
            for (name, v) in k.enum_values().flatten() {
                s.values.insert(format!("{hive}\\{path}\u{1}{name}"), hash_bytes(&v.bytes));
            }
        }
    }
    for p in list_programs(true) {
        s.uninstall.insert(p.id(), p.name.clone());
    }
    for root in file_roots() {
        let mut stack = vec![PathBuf::from(root)];
        while let Some(d) = stack.pop() {
            if stop() {
                return s;
            }
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                let ps = p.to_string_lossy().to_string();
                if noisy_file(&ps) {
                    continue;
                }
                let Ok(ft) = e.file_type() else { continue };
                s.files.insert(ps);
                if ft.is_dir() && !ft.is_symlink() {
                    if let Ok(md) = e.metadata() {
                        if is_reparse(&md) {
                            continue;
                        }
                    }
                    stack.push(p);
                }
            }
        }
    }
    s
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct InstallLog {
    pub id: String,
    pub date: String,
    pub mode: String,
    pub duration_s: u64,
    pub package: String,
    pub programs: Vec<(String, String)>, // (name, uninstall id)
    pub publisher: String,
    pub version: String,
    pub location: String,
    pub items: Vec<Leftover>,
    #[serde(default)]
    pub seen: bool,
}

impl InstallLog {
    pub fn title(&self) -> String {
        if let Some((n, _)) = self.programs.first() {
            if self.programs.len() > 1 {
                return format!("{n} (+{} altri)", self.programs.len() - 1);
            }
            return n.clone();
        }
        if self.package.is_empty() { "Installazione sconosciuta".into() } else { self.package.clone() }
    }
    pub fn count(&self, k: &[Kind]) -> usize {
        self.items.iter().filter(|i| k.contains(&i.kind)).count()
    }
    pub fn startup_count(&self) -> usize {
        self.items.iter().filter(|i| i.kind == Kind::RegValue && i.path.to_lowercase().ends_with("\\run")).count()
    }
    pub fn dll_count(&self) -> usize {
        self.items.iter().filter(|i| i.kind == Kind::RegKey && i.path.to_lowercase().contains("\\classes\\clsid\\")).count()
    }
}

/// Created things only (modified/deleted items are too noisy without the original's drivers).
pub fn diff(before: &Snapshot, after: &Snapshot) -> Vec<Leftover> {
    let mut items = vec![];
    // registry keys: keep only the top-most created key of each new branch
    let new_keys: HashSet<&String> = after.keys.iter().filter(|k| !before.keys.contains(*k)).collect();
    let mut sorted: Vec<&&String> = new_keys.iter().collect();
    sorted.sort();
    for k in sorted {
        let k: &String = k;
        // parent also new: already covered by the top-most new key
        if k.rsplit_once('\\').map(|(p, _)| new_keys.contains(&p.to_string())).unwrap_or(false) {
            continue;
        }
        let (hive, path) = k.split_once('\\').unwrap_or(("HKLM", k));
        let lower = path.to_lowercase();
        if let Some(svc) = lower.strip_prefix("system\\currentcontrolset\\services\\") {
            if !svc.contains('\\') {
                items.push(lo(Kind::Service, "HKLM", &path[path.len() - svc.len()..], "", "Servizio creato"));
                continue;
            }
        }
        items.push(lo(Kind::RegKey, hive, path, "", "Chiave creata"));
    }
    for (k, h) in &after.values {
        if before.values.get(k) != Some(h) && !before.values.contains_key(k) {
            let (full, name) = k.split_once('\u{1}').unwrap_or((k, ""));
            let (hive, path) = full.split_once('\\').unwrap_or(("HKLM", full));
            let note = if path.to_lowercase().contains("\\run") { "Avvio automatico creato" } else { "Valore creato" };
            items.push(lo(Kind::RegValue, hive, path, name, note));
        }
    }
    let tasks_root = format!("{}\\System32\\Tasks", env("SystemRoot")).to_lowercase();
    let new_files: HashSet<&String> = after.files.iter().filter(|f| !before.files.contains(*f)).collect();
    let mut sorted: Vec<&&String> = new_files.iter().collect();
    sorted.sort();
    for f in sorted {
        let f: &String = f;
        if f.rsplit_once('\\').map(|(p, _)| new_files.contains(&p.to_string())).unwrap_or(false) {
            continue;
        }
        let low = f.to_lowercase();
        if let Some(rest) = low.strip_prefix(&tasks_root) {
            if Path::new(f).is_file() {
                items.push(lo(Kind::Task, "", &f[f.len() - rest.len()..], "", "Attività pianificata creata"));
                continue;
            }
        }
        let p = Path::new(f);
        let kind = if p.is_dir() { Kind::Folder } else { Kind::File };
        let mut l = lo(kind, "", f, "", if kind == Kind::Folder { "Cartella creata" } else { "File creato" });
        l.size = tree_size(p).0;
        items.push(l);
    }
    items
}

fn lo(kind: Kind, hive: &str, path: &str, value: &str, note: &str) -> Leftover {
    Leftover { kind, hive: hive.into(), path: path.into(), value: value.into(), note: note.into(), size: 0, checked: true, logged: true }
}

pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}

pub fn build_log(before: &Snapshot, after: &Snapshot, mode: &str, package: &str, started: Instant) -> InstallLog {
    let items = diff(before, after);
    let programs: Vec<(String, String)> = after
        .uninstall
        .iter()
        .filter(|(k, _)| !before.uninstall.contains_key(*k))
        .map(|(k, n)| (n.clone(), k.clone()))
        .collect();
    let all = list_programs(true);
    let main = programs.first().and_then(|(_, id)| all.iter().find(|p| p.id() == *id));
    InstallLog {
        id: file_stamp(),
        date: now_stamp(),
        mode: mode.into(),
        duration_s: started.elapsed().as_secs(),
        package: package.into(),
        publisher: main.map(|p| p.publisher.clone()).unwrap_or_default(),
        version: main.map(|p| p.version.clone()).unwrap_or_default(),
        location: main.and_then(|p| p.folder()).unwrap_or_default(),
        programs,
        items,
        seen: false,
    }
}

pub fn save_log(l: &InstallLog) {
    ensure_dir(&logs_dir());
    let _ = std::fs::write(logs_dir().join(format!("{}.json", l.id)), serde_json::to_string_pretty(l).unwrap_or_default());
}

pub fn load_logs() -> Vec<InstallLog> {
    let mut v: Vec<InstallLog> = std::fs::read_dir(logs_dir())
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .filter_map(|s| serde_json::from_str(&s).ok())
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.date.cmp(&a.date));
    v
}

pub fn delete_log(l: &InstallLog) {
    let _ = std::fs::remove_file(logs_dir().join(format!("{}.json", l.id)));
}

/// Logs that recorded the install of this program.
pub fn logs_for(name: &str, id: &str) -> Vec<InstallLog> {
    load_logs()
        .into_iter()
        .filter(|l| l.programs.iter().any(|(n, i)| i == id || n.eq_ignore_ascii_case(name)))
        .collect()
}

// ---------------------------------------------------------------- daemon

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "SgombroMonitor";

pub fn autostart_enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
        .is_ok()
}

pub fn set_autostart(on: bool) -> std::io::Result<()> {
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY)?;
    if on {
        let exe = std::env::current_exe()?;
        // conhost --headless: the console tool starts at login without opening a window
        k.set_value(RUN_VALUE, &format!("conhost.exe --headless \"{}\" --daemon", exe.display()))
    } else {
        k.delete_value(RUN_VALUE).or(Ok(()))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub pid: u32,
    pub state: String,
    pub updated: String,
    pub watching: String,
}

fn status_file() -> PathBuf {
    data_dir().join("daemon.json")
}
fn stop_file() -> PathBuf {
    data_dir().join("daemon.stop")
}

pub fn daemon_status() -> Option<DaemonStatus> {
    let s: DaemonStatus = serde_json::from_str(&std::fs::read_to_string(status_file()).ok()?).ok()?;
    let alive = processes().iter().any(|(pid, _, n)| *pid == s.pid && n.to_lowercase().starts_with("sgombro"));
    alive.then_some(s)
}

pub fn start_daemon() -> bool {
    let _ = std::fs::remove_file(stop_file());
    let exe = std::env::current_exe().unwrap_or_default();
    std::process::Command::new(exe)
        .arg("--daemon")
        .creation_flags_quiet()
        .spawn()
        .is_ok()
}

pub fn stop_daemon() {
    ensure_dir(&data_dir());
    let _ = std::fs::write(stop_file(), "stop");
}

trait Quiet {
    fn creation_flags_quiet(&mut self) -> &mut Self;
}
impl Quiet for std::process::Command {
    fn creation_flags_quiet(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        self.creation_flags(CREATE_NO_WINDOW | 0x0000_0008) // DETACHED_PROCESS
    }
}

fn write_status(state: &str, watching: &str) {
    let s = DaemonStatus { pid: std::process::id(), state: state.into(), updated: now_stamp(), watching: watching.into() };
    let _ = std::fs::write(status_file(), serde_json::to_string(&s).unwrap_or_default());
}

/// Background monitor loop. Single instance; stops when the stop file appears.
pub fn run_daemon() {
    // started with --daemon: never keep a console window around
    unsafe {
        windows_sys::Win32::System::Console::FreeConsole();
    }
    run_daemon_here();
}

/// Same loop, keeping the console (for `monitor esegui`).
pub fn run_daemon_here() {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = wide("Local\\SgombroMonitorDaemon");
    let _mutex = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }
    ensure_dir(&data_dir());
    let _ = std::fs::remove_file(stop_file());
    let stop = || stop_file().exists();
    write_status("Preparo l'istantanea iniziale del sistema", "");
    let mut baseline = take_snapshot(&stop);
    let mut baseline_at = Instant::now();
    let mut known_pids: HashSet<u32> = processes().iter().map(|p| p.0).collect();
    let mut last_uninstall_check = Instant::now();
    loop {
        if stop() {
            let _ = std::fs::remove_file(stop_file());
            let _ = std::fs::remove_file(status_file());
            return;
        }
        write_status("In ascolto delle installazioni", "");
        std::thread::sleep(POLL);
        let procs = processes();
        let new_installers: Vec<(u32, String)> = procs
            .iter()
            .filter(|(pid, ppid, n)| {
                !known_pids.contains(pid) && (is_installer(n) || (n.eq_ignore_ascii_case("msiexec.exe") && !procs.iter().any(|(p, _, pn)| p == ppid && pn.eq_ignore_ascii_case("services.exe"))))
            })
            .map(|(pid, _, n)| (*pid, n.clone()))
            .collect();
        known_pids = procs.iter().map(|p| p.0).collect();

        let mut finished: Option<(String, Instant)> = None;
        if !new_installers.is_empty() {
            let started = Instant::now();
            let names: Vec<String> = new_installers.iter().map(|x| x.1.clone()).collect();
            let label = names.join(", ");
            let mut tree: HashSet<u32> = new_installers.iter().map(|x| x.0).collect();
            let mut quiet_since: Option<Instant> = None;
            loop {
                if stop() || started.elapsed() > MONITOR_LIMIT {
                    break;
                }
                write_status("Installazione in corso: registro le modifiche", &label);
                std::thread::sleep(POLL);
                let ps = processes();
                // follow children of the installer, plus any new installer process
                for (pid, ppid, n) in &ps {
                    if tree.contains(ppid) || (is_installer(n) && !known_pids.contains(pid)) {
                        tree.insert(*pid);
                    }
                }
                let alive = ps.iter().any(|(pid, _, n)| tree.contains(pid) && !n.eq_ignore_ascii_case("msiexec.exe"));
                known_pids = ps.iter().map(|p| p.0).collect();
                if alive {
                    quiet_since = None;
                } else if quiet_since.map(|q| q.elapsed() > SETTLE).unwrap_or(false) {
                    break;
                } else if quiet_since.is_none() {
                    quiet_since = Some(Instant::now());
                }
            }
            finished = Some((label, started));
        } else if last_uninstall_check.elapsed() > Duration::from_secs(60) {
            last_uninstall_check = Instant::now();
            let now: HashSet<String> = list_programs(true).iter().map(|p| p.id()).collect();
            if now.iter().any(|id| !baseline.uninstall.contains_key(id)) {
                finished = Some((String::new(), Instant::now()));
            }
        }
        if let Some((label, started)) = finished {
            write_status("Confronto il sistema prima e dopo", &label);
            let after = take_snapshot(&stop);
            let log = build_log(&baseline, &after, "Automatico", &label, started);
            if !log.items.is_empty() && (!log.programs.is_empty() || log.items.len() >= 3) {
                save_log(&log);
            }
            baseline = after;
            baseline_at = Instant::now();
        } else if baseline_at.elapsed() > BASELINE_REFRESH {
            write_status("Aggiorno l'istantanea del sistema", "");
            baseline = take_snapshot(&stop);
            baseline_at = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installer_names() {
        assert!(is_installer("vlc-3.0-win64-setup.exe"));
        assert!(is_installer("Install_Foo.exe"));
        assert!(!is_installer("unins000.exe"));
        assert!(!is_installer("TrustedInstaller.exe"));
        assert!(!is_installer("chrome.exe"));
    }
    #[test]
    fn diff_keeps_top_created_items() {
        let mut a = Snapshot::default();
        a.keys.insert("HKCU\\Software\\Old".into());
        let mut b = a.clone();
        b.keys.insert("HKCU\\Software\\New".into());
        b.keys.insert("HKCU\\Software\\New\\Sub".into());
        b.keys.insert("HKLM\\SYSTEM\\CurrentControlSet\\Services\\FooSvc".into());
        b.values.insert("HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\u{1}Foo".into(), 1);
        let d = diff(&a, &b);
        assert_eq!(d.iter().filter(|l| l.kind == Kind::RegKey).count(), 1);
        assert_eq!(d.iter().filter(|l| l.kind == Kind::Service).count(), 1);
        assert_eq!(d.iter().filter(|l| l.kind == Kind::RegValue).count(), 1);
    }
}

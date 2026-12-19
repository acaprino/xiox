//! Temporary-file cleaner: Windows temp folders, Prefetch, memory dumps, logs, thumbnail cache.

use crate::sys;
use crate::cleanup::verified::Verified;
use std::sync::atomic::{AtomicBool, Ordering};
use xiox_rules::{Env, Guard};
use xiox_cleaner::{remove_files_with, worker_count, Cancel, Tick};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Option "only delete files in Windows Temp folders older than 24 hours".
pub const TEMP_MIN_AGE_HOURS: u64 = 24;
/// Age for "old" Prefetch data: estimated, not found in the code.
pub const PREFETCH_MIN_AGE_DAYS: u64 = 14;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

#[derive(Clone)]
pub struct Target {
    pub dir: PathBuf,
    pub patterns: Vec<&'static str>,
    pub recursive: bool,
    /// Files newer than this are kept (seconds). `temp_age` = follows the 24-hour option.
    pub min_age_secs: u64,
    pub temp_age: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Folders,
    RecycleBin,
}

pub struct Category {
    pub name: &'static str,
    pub group: &'static str,
    pub help: &'static str,
    pub default_on: bool,
    pub needs_admin: bool,
    pub kind: Kind,
}

pub const CATEGORIES: &[Category] = &[
    Category { name: "Recycle Bin", group: "Windows", help: "All files in the Recycle Bin", default_on: true, needs_admin: false, kind: Kind::RecycleBin },
    Category { name: "User temporary files", group: "Windows", help: "The Temp folder of your account", default_on: true, needs_admin: false, kind: Kind::Folders },
    Category { name: "Windows temporary files", group: "Windows", help: "The Windows Temp folder", default_on: true, needs_admin: true, kind: Kind::Folders },
    Category { name: "Memory dumps", group: "Windows", help: "Files created when a program or Windows crashes", default_on: true, needs_admin: false, kind: Kind::Folders },
    Category { name: "Windows log files", group: "Windows", help: "Installation and maintenance logs", default_on: true, needs_admin: true, kind: Kind::Folders },
    Category { name: "Windows Error Reporting", group: "Windows", help: "Error reports already sent or queued", default_on: true, needs_admin: false, kind: Kind::Folders },
    Category { name: "Thumbnail cache", group: "Windows", help: "Image previews: Windows recreates them", default_on: false, needs_admin: false, kind: Kind::Folders },
    Category { name: "Old Prefetch data", group: "Windows", help: "Startup data of programs older than 14 days", default_on: false, needs_admin: true, kind: Kind::Folders },
    Category { name: "Delivery Optimization files", group: "Windows", help: "Copies of updates already installed", default_on: false, needs_admin: true, kind: Kind::Folders },
];

fn t(dir: PathBuf, patterns: &[&'static str], recursive: bool) -> Target {
    Target { dir, patterns: patterns.to_vec(), recursive, min_age_secs: 0, temp_age: false }
}

pub fn targets(index: usize) -> Vec<Target> {
    targets_for(index, &Env::for_rules())
}

pub(crate) fn targets_for(index: usize, env: &Env) -> Vec<Target> {
    // A missing root excludes only its own targets. Never pass a relative path to the walk.
    let win = Path::new(env.get("windir").unwrap_or_default());
    let local = Path::new(env.get("localappdata").unwrap_or_default());
    let data = Path::new(env.get("programdata").unwrap_or_default());
    let temp = crate::autoclean::trusted_temp(env).unwrap_or_default();
    targets_in(index, win, local, data, &temp)
        .into_iter()
        .filter(|target| target.dir.is_absolute())
        .collect()
}

pub(crate) fn targets_in(index: usize, win: &Path, local: &Path, progdata: &Path, temp: &Path) -> Vec<Target> {
    match index {
        1 => {
            let mut x = t(temp.to_path_buf(), &["*"], true);
            x.temp_age = true;
            vec![x]
        }
        2 => {
            let mut x = t(win.join("Temp"), &["*"], true);
            x.temp_age = true;
            vec![x]
        }
        3 => vec![
            t(win.to_path_buf(), &["MEMORY.DMP"], false),
            t(win.join("Minidump"), &["*.dmp"], false),
            t(win.join("LiveKernelReports"), &["*.dmp"], true),
            t(local.join("CrashDumps"), &["*.dmp"], false),
        ],
        4 => vec![
            t(win.join("Logs").join("CBS"), &["*.log", "*.cab"], false),
            t(win.join("Logs").join("DISM"), &["*.log"], false),
            t(win.join("Logs").join("MoSetup"), &["*.log"], false),
            t(win.join("Panther"), &["*.log"], false),
            t(win.to_path_buf(), &["*.log", "*.bak", "*log.txt"], false),
        ],
        5 => vec![
            t(progdata.join("Microsoft\\Windows\\WER\\ReportArchive"), &["*"], true),
            t(progdata.join("Microsoft\\Windows\\WER\\ReportQueue"), &["*"], true),
            t(progdata.join("Microsoft\\Windows\\WER\\Temp"), &["*"], true),
            t(local.join("Microsoft\\Windows\\WER\\ReportArchive"), &["*"], true),
            t(local.join("Microsoft\\Windows\\WER\\ReportQueue"), &["*"], true),
            t(local.join("ElevatedDiagnostics"), &["*"], true),
        ],
        6 => vec![
            t(local.join("Microsoft\\Windows\\Explorer"), &["thumbcache_*.db"], false),
            t(local.join("Microsoft\\Windows\\Explorer\\ThumbCacheToDelete"), &["thm*.tmp"], false),
        ],
        7 => {
            let mut x = t(win.join("Prefetch"), &["*.pf"], false);
            x.min_age_secs = PREFETCH_MIN_AGE_DAYS * 86400;
            vec![x]
        }
        8 => vec![t(
            win.join("ServiceProfiles\\NetworkService\\AppData\\Local\\Microsoft\\Windows\\DeliveryOptimization\\Cache"),
            &["*"],
            true,
        )],
        _ => vec![],
    }
}

#[derive(Default, Clone)]
pub struct Found {
    pub files: Vec<(PathBuf, u64)>,
    pub(crate) directories: Vec<PathBuf>,
    pub(crate) verified: Verified,
    pub unverified: u64,
    pub bytes: u64,
    pub count: u64,
    pub skipped_dirs: u64,
    /// Temp files kept by the age filter. Never included in the removal list.
    pub recent_bytes: u64,
}

#[derive(Default, Clone)]
pub struct Cleaned {
    pub freed: u64,
    pub removed: u64,
    pub failed: u64,
    /// Emptied folders removed after the files.
    pub dirs: u64,
    /// The files that stayed, with the reason (in use, access denied…).
    pub failures: Vec<(PathBuf, String)>,
    /// «Annulla» stopped this category (or it never started).
    pub cancelled: bool,
}

pub use xiox_rules::wildcard_match as wildcard;

fn walk(dir: &Path, target: &Target, min_age: u64, now: SystemTime, out: &mut Found, cancel: &AtomicBool) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            out.skipped_dirs += 1;
            out.verified.refused(dir, e);
            return;
        }
    };
    for e in entries {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let (e, md) = match e.and_then(|e| e.metadata().map(|md| (e, md))) {
            Ok(entry) => entry,
            Err(error) => {
                out.unverified += 1;
                out.verified.refused(dir, error);
                continue;
            }
        };
        let path = e.path();
        if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || md.file_type().is_symlink() {
            if md.is_dir() {
                out.skipped_dirs += 1;
            } else {
                out.unverified += 1;
            }
            out.verified.refused(&path, "links and reparse points are excluded");
            continue;
        }
        if md.is_dir() {
            if target.recursive {
                walk(&path, target, min_age, now, out, cancel);
                out.directories.push(path);
            }
            continue;
        }
        let name = e.file_name();
        let name = name.to_string_lossy();
        if !target.patterns.iter().any(|p| *p == "*" || wildcard(p, &name)) {
            continue;
        }
        if min_age > 0 {
            let newest = md.modified().ok().into_iter().chain(md.created().ok()).max();
            let Some(m) = newest else { out.unverified += 1; continue };
            if now.duration_since(m).unwrap_or(Duration::ZERO).as_secs() < min_age {
                if target.temp_age {
                    out.recent_bytes = out.recent_bytes.saturating_add(md.len());
                }
                continue;
            }
        }
        out.bytes += md.len();
        out.count += 1;
        out.files.push((path, md.len()));
    }
}

pub fn analyze(index: usize, only_old_temp: bool) -> Found {
    let env = Env::for_rules();
    analyze_cancellable(index, only_old_temp, &AtomicBool::new(false), &env, &Guard::new(&env))
}

pub(crate) fn analyze_cancellable(index: usize, only_old_temp: bool, cancel: &AtomicBool, env: &Env, guard: &Guard) -> Found {
    let cat = &CATEGORIES[index];
    if cat.kind == Kind::RecycleBin {
        let (bytes, count) = sys::recycle_bin_info();
        return Found { bytes, count, ..Default::default() };
    }
    let targets = targets_for(index, env);
    if targets.is_empty() {
        let mut found = Found { skipped_dirs: 1, ..Default::default() };
        found.verified.reasons.push(format!("{}: no trusted folder available", cat.name));
        return found;
    }
    let mut found = scan_targets(targets, only_old_temp, cancel);
    found.verify(guard, cancel);
    found
}

pub(crate) fn analyze_targets(targets: impl IntoIterator<Item = Target>, only_old_temp: bool) -> Found {
    scan_targets(targets, only_old_temp, &AtomicBool::new(false))
}

fn scan_targets(targets: impl IntoIterator<Item = Target>, only_old_temp: bool, cancel: &AtomicBool) -> Found {
    let now = SystemTime::now();
    let mut found = Found::default();
    for target in targets {
        if cancel.load(Ordering::Relaxed) { break; }
        match crate::cleanup::cache_files::checked_metadata(&xiox_model::normalize_path(&target.dir)) {
            Ok(md) if md.is_dir() => {}
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                found.skipped_dirs += 1;
                if e.kind() == std::io::ErrorKind::InvalidInput {
                    found.verified.refused(&target.dir, "not an ordinary folder on a fixed local drive");
                } else {
                    found.verified.refused(&target.dir, e);
                }
                continue;
            }
        }
        let age = if target.temp_age && only_old_temp { TEMP_MIN_AGE_HOURS * 3600 } else { target.min_age_secs };
        walk(&target.dir, &target, age, now, &mut found, cancel);
    }
    found
}

impl Found {
    fn verify(&mut self, guard: &Guard, cancel: &AtomicBool) {
        let before = self.files.len();
        let directories = self.directories.len();
        let mut verified = Verified::capture(&mut self.files, &mut self.directories, guard, cancel);
        self.skipped_dirs += (directories - self.directories.len()) as u64;
        self.verified.reasons.append(&mut verified.reasons);
        self.verified.reasons.truncate(3);
        verified.reasons = std::mem::take(&mut self.verified.reasons);
        self.verified = verified;
        self.unverified += (before - self.files.len()) as u64;
        self.count = self.files.len() as u64;
        self.bytes = self.files.iter().map(|(_, size)| size).sum();
    }
}

/// Cleans what `analyze(index, …)` found: the files with the worker pool
/// (`xiox_cleaner::remove_files_with`, read-only files included), then the
/// emptied folders of the recursive targets. The Recycle Bin is emptied with
/// `sys::empty_recycle_bin`. «Annulla» stops before the next file.
pub fn clean(index: usize, found: &Found, guard: &Guard, tick: &(dyn Fn(Tick) + Sync), cancel: &Cancel) -> Cleaned {
    if CATEGORIES[index].kind == Kind::RecycleBin {
        let mut r = Cleaned::default();
        if found.count == 0 {
            return r;
        }
        if cancel.is_cancelled() {
            r.cancelled = true;
        } else if sys::recycle_bin_info() != (found.bytes, found.count) {
            r.failed = found.count;
            r.failures.push((PathBuf::from(CATEGORIES[index].name), "Recycle Bin changed. Analyze again.".into()));
        } else if sys::empty_recycle_bin() {
            r.freed = found.bytes;
            r.removed = found.count;
        } else {
            r.failed = found.count;
            r.failures.push((PathBuf::from(CATEGORIES[index].name), "Emptying the Recycle Bin failed".into()));
        }
        return r;
    }
    clean_files(found, guard, tick, cancel)
}

fn clean_files(found: &Found, guard: &Guard, tick: &(dyn Fn(Tick) + Sync), cancel: &Cancel) -> Cleaned {
    let files = remove_files_with(
        &found.files, worker_count(), Some(tick), cancel.flag(), usize::MAX,
        &|i, path, patient| found.verified.delete_file(i, path, guard, patient).map(|()| true),
    );
    let mut r = Cleaned {
        freed: files.bytes, removed: files.removed, failed: files.failed, failures: files.failures,
        cancelled: files.untried > 0, ..Default::default()
    };
    if r.cancelled {
        return r;
    }
    for (i, dir) in found.directories.iter().enumerate() {
        if cancel.is_cancelled() { break; }
        if found.verified.delete_directory(i, dir, guard) {
            r.dirs += 1;
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::wildcard;
    #[test]
    fn recent_temp_files_are_counted_but_kept_out_of_the_removal_list() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        std::fs::write(path.join("recent.tmp"), b"fresh").unwrap();
        let scan = |only_old| super::analyze_targets(
            super::targets_in(1, path, path, path, path), only_old,
        );
        let filtered = scan(true);
        assert_eq!((filtered.recent_bytes, filtered.bytes), (5, 0));
        assert!(filtered.files.is_empty());
        let all = scan(false);
        assert_eq!((all.recent_bytes, all.bytes), (0, 5));
    }

    #[test]
    fn manual_temp_uses_only_a_trusted_profile_and_is_independent_of_system_roots() {
        let mut env = xiox_rules::Env::default();
        env.0.insert("temp".into(), r"D:\work".into());
        assert!(super::targets_for(1, &env).is_empty());
        let missing = super::analyze_cancellable(1, true, &std::sync::atomic::AtomicBool::new(false), &env, &xiox_rules::Guard::new(&env));
        assert_eq!(missing.skipped_dirs, 1);
        assert!(missing.verified.reasons[0].contains("no trusted folder"));
        env.0.insert("userprofile".into(), r"C:\Users\user".into());
        env.0.insert("localappdata".into(), r"C:\Users\user\AppData\Local".into());
        assert_eq!(super::targets_for(1, &env)[0].dir, std::path::Path::new(r"C:\Users\user\AppData\Local\Temp"));
        assert!(super::targets_for(2, &env).is_empty());
    }

    #[test]
    fn manual_temp_respects_cancel_and_rejects_replaced_files() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path();
        let p = dir.join("user.tmp");
        std::fs::write(&p, "old").unwrap();
        let targets = || super::targets_in(1, dir, dir, dir, dir);
        let cancelled = std::sync::atomic::AtomicBool::new(true);
        assert!(super::scan_targets(targets(), false, &cancelled).files.is_empty());
        let guard = xiox_rules::Guard::new(&xiox_rules::Env::default());
        let mut found = super::analyze_targets(targets(), false);
        found.verify(&guard, &std::sync::atomic::AtomicBool::new(false));
        assert_eq!(found.files.len(), 1);
        std::fs::write(&p, "different").unwrap();
        std::fs::write(dir.join("new.tmp"), "new").unwrap();
        let result = super::clean_files(&found, &guard, &|_| {}, &xiox_cleaner::Cancel::default());
        assert_eq!(result.removed, 0);
        assert!(p.exists() && dir.join("new.tmp").exists());
    }

    #[test]
    fn wild() {
        assert!(wildcard("*.log", "CBS.LOG"));
        assert!(wildcard("thumbcache_*.db", "thumbcache_256.db"));
        assert!(!wildcard("*.dmp", "a.dmp.txt"));
        assert!(wildcard("*", "x"));
        assert!(wildcard("setupapi*.log", "setupapi.dev.log"));
    }

    /// Ritocchi della Fase 3 (tabella di copertura, §4.1): si aggiungono solo
    /// i percorsi che la guardia delle regole esterne accetterebbe; il resto
    /// (`System32\wbem\Logs`, il valore di registro di WER) resta fuori.
    #[test]
    fn phase3_additions_pass_the_rules_guard() {
        use xiox_rules::{Env, Guard};
        use std::collections::HashMap;
        use std::path::Path;
        let env = Env(HashMap::from([
            ("windir".to_string(), r"C:\Windows".to_string()),
            ("systemroot".to_string(), r"C:\Windows".to_string()),
            ("systemdrive".to_string(), "C:".to_string()),
            ("userprofile".to_string(), r"C:\Users\t".to_string()),
            ("localappdata".to_string(), r"C:\Users\t\AppData\Local".to_string()),
            ("appdata".to_string(), r"C:\Users\t\AppData\Roaming".to_string()),
            ("programdata".to_string(), r"C:\ProgramData".to_string()),
        ]));
        let g = Guard::new(&env);
        assert!(g.protected(Path::new(r"C:\Windows\inf\setupapi.dev.log")).is_some());
        assert!(!super::targets_for(4, &env).iter().any(|t| t.dir.ends_with("inf")));
        for p in [
            r"C:\Users\t\AppData\Local\Microsoft\Windows\Explorer\ThumbCacheToDelete\thm*.tmp",
            r"C:\Users\t\AppData\Local\Microsoft\Windows\Explorer\ThumbCacheToDelete\thm1A2B.tmp",
            r"C:\Windows\*.bak",
            r"C:\Windows\win.ini.bak",
            r"C:\Windows\*log.txt",
            r"C:\Windows\setuplog.txt",
            r"C:\Users\t\AppData\Local\ElevatedDiagnostics",
            r"C:\Users\t\AppData\Local\ElevatedDiagnostics\123\report.cab",
        ] {
            assert_eq!(g.protected(Path::new(p)), None, "{p}");
        }
        assert!(g.protected(Path::new(r"C:\Windows\System32\wbem\Logs\*.log")).is_some());
    }

    /// 500 file in una cartella finta, uno tenuto aperto senza condivisione:
    /// 499 rimossi, uno fallito; le sottocartelle svuotate se ne vanno, la radice resta.
    #[test]
    fn clean_removes_all_but_the_locked_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let t = tempfile::tempdir().unwrap();
        let mut found = super::Found::default();
        for i in 0..500 {
            let dir = t.path().join(format!("d{}", i % 10));
            std::fs::create_dir_all(&dir).unwrap();
            let p = dir.join(format!("f{i}.tmp"));
            std::fs::write(&p, b"0123456789").unwrap();
            found.files.push((p, 10));
        }
        // Uno in sola lettura: si toglie lo stesso.
        let ro = &found.files[7].0;
        let mut perm = std::fs::metadata(ro).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(ro, perm).unwrap();
        found.count = 500;
        found.bytes = 5000;
        let guard = xiox_rules::Guard::new(&xiox_rules::Env::default());
        found.directories = (0..10).map(|i| t.path().join(format!("d{i}"))).collect();
        found.verify(&guard, &std::sync::atomic::AtomicBool::new(false));
        let locked_path = found.files[42].0.clone();
        let locked = std::fs::OpenOptions::new().read(true).share_mode(0).open(&locked_path).unwrap();
        let ticks = std::sync::atomic::AtomicUsize::new(0);
        let tick = |_: xiox_cleaner::Tick| {
            ticks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        };
        let c = super::clean_files(&found, &guard, &tick, &xiox_cleaner::Cancel::default());
        drop(locked);
        assert_eq!(c.removed, 499);
        assert_eq!(c.failed, 1);
        assert_eq!(c.freed, 4990);
        assert_eq!(c.failures.len(), 1);
        assert_eq!(c.failures[0].0, locked_path);
        assert!(!c.cancelled);
        assert!(ticks.load(std::sync::atomic::Ordering::SeqCst) >= 1);
        // 9 cartelle vuote tolte, quella con il file bloccato resta, la radice resta.
        assert_eq!(c.dirs, 9);
        assert!(locked_path.exists());
        assert!(t.path().is_dir());
    }

    /// «Annulla» prima di iniziare: nessun file tolto.
    #[test]
    fn clean_cancelled_before_start_removes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("a.tmp");
        std::fs::write(&p, b"x").unwrap();
        let found = super::Found { files: vec![(p.clone(), 1)], bytes: 1, count: 1, ..Default::default() };
        let cancel = xiox_cleaner::Cancel::default();
        cancel.cancel();
        let empty = t.path().join("vuota");
        std::fs::create_dir(&empty).unwrap();
        let c = super::clean_files(&found, &xiox_rules::Guard::new(&xiox_rules::Env::default()), &|_| {}, &cancel);
        assert_eq!((c.removed, c.failed, c.freed, c.dirs), (0, 0, 0, 0));
        assert!(c.cancelled);
        assert!(p.exists());
        assert!(empty.is_dir(), "annullata: le cartelle vuote non si toccano");
    }

    /// «Annulla» arrivato quando non restava nessun file da provare: la categoria non è
    /// annullata. Le cartelle assenti dall’anteprima restano.
    #[test]
    fn cancel_with_nothing_left_is_not_a_cancelled_category() {
        let t = tempfile::tempdir().unwrap();
        let empty = t.path().join("vuota");
        std::fs::create_dir(&empty).unwrap();
        let cancel = xiox_cleaner::Cancel::default();
        cancel.cancel();
        let c = super::clean_files(&super::Found::default(), &xiox_rules::Guard::new(&xiox_rules::Env::default()), &|_| {}, &cancel);
        assert!(!c.cancelled);
        assert_eq!(c.dirs, 0);
        assert!(empty.exists());
    }

    #[test]
    fn phase3_additions_are_in_the_targets() {
        let has = |index: usize, dir_end: &str, pattern: &str| {
            super::targets(index)
                .iter()
                .any(|t| t.dir.ends_with(dir_end) && t.patterns.contains(&pattern))
        };
        assert!(has(6, r"Microsoft\Windows\Explorer\ThumbCacheToDelete", "thm*.tmp"));
        let win = std::path::PathBuf::from(crate::sys::windir());
        let root = super::targets(4).into_iter().find(|t| t.dir == win).expect("cartella di Windows");
        assert_eq!(root.patterns, vec!["*.log", "*.bak", "*log.txt"]);
        assert!(!root.recursive);
        assert!(has(5, "ElevatedDiagnostics", "*"));
        // `System32\wbem\Logs` no: la guardia delle regole esterne lo rifiuta.
        assert!(!super::targets(4).iter().any(|t| t.dir.ends_with(r"wbem\Logs")));
    }
}

#[cfg(test)]
mod live {
    #[test]
    #[ignore]
    fn analyze_all() {
        for i in 0..super::CATEGORIES.len() {
            let t = std::time::Instant::now();
            let f = super::analyze(i, true);
            println!("{} -> {} files, {} in {:?}", super::CATEGORIES[i].name, f.count, crate::sys::fmt_size(f.bytes), t.elapsed());
        }
    }
}

//! WSL2 virtual disk compaction (`ext4.vhdx`).
//!
//! WSL2 distributions grow their `ext4.vhdx` files dynamically and rarely shrink
//! them back on their own. Deleting a `.vhdx` would destroy the Linux filesystem,
//! so this native item shuts down WSL (`wsl.exe --shutdown`) and compacts each
//! registered distribution's `ext4.vhdx` via `diskpart.exe` to reclaim unused
//! blocks safely without touching any Linux files.
//!
//! System access goes through [`Lxss`], [`Files`] and [`WslTools`] so unit tests
//! exercise every branch with fakes; [`items`] wires the real Win32 implementations.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::native::{NativeCleaned, NativeCtx, NativeFound, NativeItem};

/// Selection key: `native:wsl_vhdx_compact`.
pub const ID: &str = "wsl_vhdx_compact";
pub const LABEL: &str = "Compact WSL virtual disks";
pub const DESCRIPTION: &str =
    "Shuts down WSL and compacts registered ext4.vhdx virtual disks to reclaim unused space. Does not delete distributions or Linux files.";
pub const WARNING: &str = "Shuts down all running WSL distributions before compacting their ext4.vhdx virtual disks. Save open work inside WSL first.";
pub const LXSS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
pub const VHDX_NAME: &str = "ext4.vhdx";

/// What exists at a `.vhdx` path, without following links.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Missing,
    File(u64),
    Reparse,
    Dir,
    Unreadable,
}

/// Registered WSL distributions from the Lxss registry key.
pub trait Lxss {
    /// Pairs of `(distribution_name, ext4.vhdx path)`.
    fn distros(&self) -> Vec<(String, PathBuf)>;
}

/// Read-only filesystem view for `.vhdx` inspection.
pub trait Files {
    fn stat(&self, p: &Path) -> FileState;
}

/// `wsl.exe` and `diskpart.exe` in System32.
pub trait WslTools {
    fn shutdown(&self) -> Result<(), String>;
    fn compact(&self, vhdx: &Path) -> Result<(), String>;
}

/// Strips Windows `\\?\` verbatim prefix that WSL often writes into `BasePath`.
pub fn strip_verbatim_prefix(s: &str) -> &str {
    s.strip_prefix(r"\\?\").unwrap_or(s)
}

/// Rejects non-`.vhdx` paths, non-local paths, and characters that could inject
/// extra commands into a `diskpart` script (`"`, newlines, NUL).
pub fn is_safe_vhdx_path(p: &Path) -> bool {
    let Some(s) = p.to_str() else {
        return false;
    };
    if s.contains(['"', '\r', '\n', '\0']) {
        return false;
    }
    let has_vhdx_ext = p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("vhdx"));
    if !has_vhdx_ext {
        return false;
    }
    let mut comps = p.components();
    matches!(comps.next(), Some(Component::Prefix(pre)) if matches!(pre.kind(), Prefix::Disk(_)))
        && matches!(comps.next(), Some(Component::RootDir))
}

pub fn analyze(lxss: &dyn Lxss, fs: &dyn Files) -> NativeFound {
    let mut out = NativeFound::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut total_disk_bytes = 0u64;
    for (name, vhdx) in lxss.distros() {
        if !is_safe_vhdx_path(&vhdx) {
            out.skipped += 1;
            continue;
        }
        let key = vhdx.to_string_lossy().to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        match fs.stat(&vhdx) {
            FileState::File(bytes) => {
                out.detail.push(format!(
                    "{name} — {} (current disk: {}; compaction reclaims unused blocks only)",
                    vhdx.display(),
                    crate::sys::fmt_size(bytes)
                ));
                out.count += 1;
                out.files += 1;
                total_disk_bytes = total_disk_bytes.saturating_add(bytes);
                out.items.push(vhdx.to_string_lossy().into_owned());
            }
            FileState::Missing => {}
            FileState::Reparse | FileState::Dir | FileState::Unreadable => {
                out.skipped += 1;
            }
        }
    }
    if total_disk_bytes > 0 {
        out.size_text = Some(format!("{} disk", crate::sys::fmt_size(total_disk_bytes)));
    }
    out
}

pub fn clean(
    fs: &dyn Files,
    tools: &dyn WslTools,
    found: &NativeFound,
    cancel: &AtomicBool,
) -> NativeCleaned {
    let mut out = NativeCleaned::default();
    if found.items.is_empty() || cancel.load(Ordering::SeqCst) {
        return out;
    }
    let mut targets: Vec<(PathBuf, u64)> = Vec::new();
    for item in &found.items {
        let p = PathBuf::from(item);
        if !is_safe_vhdx_path(&p) {
            out.failed += 1;
            out.note(format!("Skipped unsafe virtual disk path: {item}"));
            continue;
        }
        match fs.stat(&p) {
            FileState::File(bytes) => targets.push((p, bytes)),
            FileState::Missing => {}
            FileState::Reparse => {
                out.failed += 1;
                out.note(format!("{}: link or reparse point, left alone.", p.display()));
            }
            FileState::Dir | FileState::Unreadable => {
                out.failed += 1;
                out.note(format!("{}: could not inspect virtual disk.", p.display()));
            }
        }
    }
    if targets.is_empty() || cancel.load(Ordering::SeqCst) {
        return out;
    }
    if let Err(e) = tools.shutdown() {
        out.failed += targets.len() as u64;
        out.note(format!("wsl --shutdown failed: {e}"));
        return out;
    }
    for (p, before) in targets {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if let Err(e) = tools.compact(&p) {
            out.failed += 1;
            out.note(format!("{}: compact failed ({e})", p.display()));
            continue;
        }
        match fs.stat(&p) {
            FileState::File(after) if after < before => {
                let delta = before - after;
                out.freed = out.freed.saturating_add(delta);
                out.removed += 1;
                out.done.push(format!(
                    "{} (freed {})",
                    p.display(),
                    crate::sys::fmt_size(delta)
                ));
            }
            FileState::File(_) => {
                out.note(format!("{}: already compact.", p.display()));
            }
            FileState::Missing | FileState::Reparse | FileState::Dir | FileState::Unreadable => {
                out.failed += 1;
                out.note(format!("{}: could not verify size after compaction.", p.display()));
            }
        }
    }
    out
}

fn run_analyze(ctx: &NativeCtx) -> NativeFound {
    let lxss = win::RealLxss {
        local_app_data: ctx.env.get("localappdata").map(PathBuf::from),
    };
    analyze(&lxss, &win::RealFiles)
}

fn run_clean(ctx: &NativeCtx, found: &NativeFound) -> NativeCleaned {
    let tools = win::RealWslTools {
        system32: win::system_dir(),
    };
    clean(&win::RealFiles, &tools, found, ctx.cancel)
}

pub fn items() -> Vec<NativeItem> {
    vec![NativeItem {
        id: ID,
        group: crate::rules::EMBEDDED_GROUP,
        label: LABEL,
        description: DESCRIPTION,
        warning: Some(WARNING),
        warning_extra: None,
        default_on: false,
        needs_admin: true,
        running: &[],
        needs_preview: false,
        analyze: run_analyze,
        clean: run_clean,
    }]
}

/// Lists all discovered WSL / Docker / Kiri `.vhdx` files with their current on-disk size,
/// deduplicated by path (read-only; used by the Storage inspector).
pub(crate) fn inspect_vhdx(local_app_data: Option<PathBuf>) -> Vec<(String, PathBuf, u64)> {
    let lxss = win::RealLxss { local_app_data };
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for (name, vhdx) in lxss.distros() {
        if !is_safe_vhdx_path(&vhdx) {
            continue;
        }
        let key = vhdx.to_string_lossy().to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        if let FileState::File(bytes) = win::RealFiles.stat(&vhdx) {
            out.push((name, vhdx, bytes));
        }
    }
    out
}

/// Discovers well-known WSL virtual disks outside `Lxss` (modern Docker Desktop 4.30+
/// `docker_data.vhdx`, and Kiri `.vhdx` under `%LocalAppData%\Kiri`, depth <= 2, no links).
pub fn discover_local_vhdx(local_app_data: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for (label, rel) in [
        ("Docker Desktop (docker_data)", r"Docker\wsl\disk\docker_data.vhdx"),
        ("Docker Desktop (data)", r"Docker\wsl\data\ext4.vhdx"),
    ] {
        let p = local_app_data.join(rel);
        if p.is_file() {
            out.push((label.to_string(), p));
        }
    }
    let kiri = local_app_data.join("Kiri");
    collect_vhdx_bounded(&kiri, "Kiri", 2, &mut out);
    out
}

fn collect_vhdx_bounded(dir: &Path, label: &str, max_depth: usize, out: &mut Vec<(String, PathBuf)>) {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let is_link = |md: &std::fs::Metadata| {
        md.file_type().is_symlink() || md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    };
    let Ok(md) = std::fs::symlink_metadata(dir) else {
        return;
    };
    if !md.is_dir() || is_link(&md) {
        return;
    }
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    while let Some((cur, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&cur) else {
            continue;
        };
        for e in rd.flatten() {
            let path = e.path();
            let Ok(emd) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if is_link(&emd) {
                continue;
            }
            if emd.is_dir() {
                if depth < max_depth {
                    stack.push((path, depth + 1));
                }
            } else if emd.is_file()
                && path
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| x.eq_ignore_ascii_case("vhdx"))
            {
                out.push((label.to_string(), path));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Real Win32 implementations.

mod win {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    use super::{strip_verbatim_prefix, FileState, Files, Lxss, WslTools, LXSS_KEY, VHDX_NAME};

    static SCRIPT_SEQ: AtomicU64 = AtomicU64::new(0);

    pub fn system_dir() -> Option<PathBuf> {
        let mut buf = [0u16; 520];
        // SAFETY: `buf` has `buf.len()` writable u16 elements and the length passed matches it.
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])))
    }

    pub struct RealLxss {
        pub local_app_data: Option<PathBuf>,
    }

    impl Lxss for RealLxss {
        fn distros(&self) -> Vec<(String, PathBuf)> {
            let mut out = Vec::new();
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            if let Ok(lxss) = hkcu.open_subkey(LXSS_KEY) {
                for sub in lxss.enum_keys().flatten() {
                    let Ok(key) = lxss.open_subkey(&sub) else {
                        continue;
                    };
                    let Ok(base) = key.get_value::<String, _>("BasePath") else {
                        continue;
                    };
                    let trimmed = strip_verbatim_prefix(base.trim());
                    if trimmed.is_empty() {
                        continue;
                    }
                    let name = key
                        .get_value::<String, _>("DistributionName")
                        .unwrap_or(sub);
                    let base_dir = PathBuf::from(trimmed);
                    let direct = base_dir.join(VHDX_NAME);
                    if direct.is_file() {
                        out.push((name, direct));
                    } else {
                        super::collect_vhdx_bounded(&base_dir, &name, 1, &mut out);
                    }
                }
            }
            if let Some(local) = &self.local_app_data {
                out.extend(super::discover_local_vhdx(local));
            }
            out
        }
    }

    pub struct RealFiles;

    impl Files for RealFiles {
        fn stat(&self, p: &Path) -> FileState {
            match std::fs::symlink_metadata(p) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileState::Missing,
                Err(_) => FileState::Unreadable,
                Ok(md)
                    if md.file_type().is_symlink()
                        || md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 =>
                {
                    FileState::Reparse
                }
                Ok(md) if md.is_dir() => FileState::Dir,
                Ok(md) => FileState::File(md.len()),
            }
        }
    }

    struct TempFile(PathBuf);

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    pub struct RealWslTools {
        pub system32: Option<PathBuf>,
    }

    impl RealWslTools {
        fn exe(&self, name: &str) -> Result<(&PathBuf, PathBuf), String> {
            let dir = self
                .system32
                .as_ref()
                .ok_or_else(|| "System32 directory not found".to_string())?;
            let exe = dir.join(name);
            if !exe.is_file() {
                return Err(format!("{name} not found in System32"));
            }
            Ok((dir, exe))
        }
    }

    impl WslTools for RealWslTools {
        fn shutdown(&self) -> Result<(), String> {
            let (dir, exe) = self.exe("wsl.exe")?;
            let out = std::process::Command::new(&exe)
                .arg("--shutdown")
                .current_dir(dir)
                .stdin(std::process::Stdio::null())
                .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                .output()
                .map_err(|e| e.to_string())?;
            if out.status.success() {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout)
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .to_string();
            let msg = if !stderr.is_empty() { stderr } else { stdout };
            Err(if msg.is_empty() {
                format!(
                    "exit code {}",
                    out.status
                        .code()
                        .map_or_else(|| "unknown".into(), |c| c.to_string())
                )
            } else {
                msg
            })
        }

        fn compact(&self, vhdx: &Path) -> Result<(), String> {
            let (dir, exe) = self.exe("diskpart.exe")?;
            let seq = SCRIPT_SEQ.fetch_add(1, Ordering::Relaxed);
            let script_path = std::env::temp_dir().join(format!(
                "xiox-wsl-compact-{}-{seq}.txt",
                std::process::id()
            ));
            let script = format!(
                "select vdisk file=\"{}\"\r\nattach vdisk readonly\r\ncompact vdisk\r\ndetach vdisk\r\n",
                vhdx.display()
            );
            // UTF-16 LE with BOM so diskpart.exe handles non-ASCII Windows usernames reliably.
            let mut bytes = Vec::with_capacity(2 + script.len() * 2);
            bytes.extend_from_slice(&[0xFF, 0xFE]);
            for unit in script.encode_utf16() {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
            std::fs::write(&script_path, bytes).map_err(|e| e.to_string())?;
            let _guard = TempFile(script_path.clone());
            let out = std::process::Command::new(&exe)
                .args(["/s", &script_path.to_string_lossy()])
                .current_dir(dir)
                .stdin(std::process::Stdio::null())
                .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                .output()
                .map_err(|e| e.to_string())?;
            if out.status.success() {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout)
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .to_string();
            let msg = if !stderr.is_empty() { stderr } else { stdout };
            Err(if msg.is_empty() {
                format!(
                    "exit code {}",
                    out.status
                        .code()
                        .map_or_else(|| "unknown".into(), |c| c.to_string())
                )
            } else {
                msg
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    struct FakeLxss(Vec<(String, PathBuf)>);

    impl Lxss for FakeLxss {
        fn distros(&self) -> Vec<(String, PathBuf)> {
            self.0.clone()
        }
    }

    struct FakeFiles {
        states: RefCell<HashMap<String, Vec<FileState>>>,
    }

    impl FakeFiles {
        fn new(entries: Vec<(&str, Vec<FileState>)>) -> Self {
            Self {
                states: RefCell::new(
                    entries
                        .into_iter()
                        .map(|(k, v)| (k.to_lowercase(), v))
                        .collect(),
                ),
            }
        }
    }

    impl Files for FakeFiles {
        fn stat(&self, p: &Path) -> FileState {
            let mut map = self.states.borrow_mut();
            let Some(q) = map.get_mut(&p.to_string_lossy().to_lowercase()) else {
                return FileState::Missing;
            };
            if q.len() > 1 {
                q.remove(0)
            } else {
                q.first().copied().unwrap_or(FileState::Missing)
            }
        }
    }

    struct FakeTools {
        shutdown_res: Result<(), String>,
        compact_err: Option<String>,
        shutdowns: RefCell<u32>,
        compacted: RefCell<Vec<PathBuf>>,
    }

    impl FakeTools {
        fn ok() -> Self {
            Self {
                shutdown_res: Ok(()),
                compact_err: None,
                shutdowns: RefCell::new(0),
                compacted: RefCell::new(Vec::new()),
            }
        }
    }

    impl WslTools for FakeTools {
        fn shutdown(&self) -> Result<(), String> {
            *self.shutdowns.borrow_mut() += 1;
            self.shutdown_res.clone()
        }

        fn compact(&self, vhdx: &Path) -> Result<(), String> {
            self.compacted.borrow_mut().push(vhdx.to_path_buf());
            match &self.compact_err {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
        }
    }

    #[test]
    fn item_metadata_and_registration() {
        let all = crate::native::all();
        let item = all.iter().find(|i| i.id == ID).expect("wsl item registered");
        assert_eq!(item.group, crate::rules::EMBEDDED_GROUP);
        assert!(!item.default_on);
        assert!(item.needs_admin);
        assert!(item.warning.is_some());
    }

    #[test]
    fn path_validation_strips_verbatim_and_rejects_injection() {
        assert_eq!(
            strip_verbatim_prefix(r"\\?\C:\Users\a\ext4.vhdx"),
            r"C:\Users\a\ext4.vhdx"
        );
        assert!(is_safe_vhdx_path(Path::new(r"C:\Users\a\kiri\ext4.vhdx")));
        for bad in [
            r"C:\Users\a\ext4.txt",
            r#"C:\Users\a\bad"quote\ext4.vhdx"#,
            "C:\\Users\\a\\bad\nline\\ext4.vhdx",
            r"\\server\share\ext4.vhdx",
            r"relative\ext4.vhdx",
        ] {
            assert!(!is_safe_vhdx_path(Path::new(bad)), "should reject {bad:?}");
        }
    }

    #[test]
    fn analyze_lists_existing_disks_and_deduplicates() {
        let lxss = FakeLxss(vec![
            ("kiri".into(), PathBuf::from(r"C:\Users\a\kiri\ext4.vhdx")),
            ("kiri_dup".into(), PathBuf::from(r"c:\users\a\kiri\ext4.vhdx")),
            ("ubuntu".into(), PathBuf::from(r"C:\Users\a\ubuntu\ext4.vhdx")),
            ("missing".into(), PathBuf::from(r"C:\Users\a\missing\ext4.vhdx")),
            ("link".into(), PathBuf::from(r"C:\Users\a\link\ext4.vhdx")),
        ]);
        let fs = FakeFiles::new(vec![
            (r"C:\Users\a\kiri\ext4.vhdx", vec![FileState::File(8_000_000_000)]),
            (r"C:\Users\a\ubuntu\ext4.vhdx", vec![FileState::File(2_000_000_000)]),
            (r"C:\Users\a\link\ext4.vhdx", vec![FileState::Reparse]),
        ]);
        let found = analyze(&lxss, &fs);
        assert_eq!(found.files, 2);
        assert_eq!(found.count, 2);
        assert_eq!(found.bytes, 0);
        assert_eq!(found.size_text, Some(format!("{} disk", crate::sys::fmt_size(10_000_000_000))));
        assert_eq!(found.items.len(), 2);
        assert_eq!(found.skipped, 1);
    }

    #[test]
    fn discover_local_vhdx_finds_docker_and_kiri_virtual_disks() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path();
        let docker = local.join("Docker").join("wsl").join("disk").join("docker_data.vhdx");
        let kiri = local.join("Kiri").join("ext4.vhdx");
        let kiri_nested = local.join("Kiri").join("vm").join("disk.vhdx");
        let outside = local.join("CustomApp").join("vm").join("disk.vhdx");
        let ignored = local.join("Other").join("notes.txt");
        for p in [&docker, &kiri, &kiri_nested, &outside, &ignored] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        let found = discover_local_vhdx(local);
        let paths: Vec<PathBuf> = found.iter().map(|(_, p)| p.clone()).collect();
        assert!(paths.contains(&docker), "{paths:?}");
        assert!(paths.contains(&kiri), "{paths:?}");
        assert!(paths.contains(&kiri_nested), "{paths:?}");
        assert!(!paths.contains(&outside), "{paths:?}");
        assert!(!paths.contains(&ignored), "{paths:?}");
    }

    #[test]
    fn clean_compacts_disks_and_reports_reclaimed_bytes() {
        let fs = FakeFiles::new(vec![
            (
                r"C:\Users\a\kiri\ext4.vhdx",
                vec![FileState::File(8_000_000_000), FileState::File(3_000_000_000)],
            ),
            (
                r"C:\Users\a\ubuntu\ext4.vhdx",
                vec![FileState::File(2_000_000_000), FileState::File(2_000_000_000)],
            ),
        ]);
        let tools = FakeTools::ok();
        let found = NativeFound {
            items: vec![
                r"C:\Users\a\kiri\ext4.vhdx".into(),
                r"C:\Users\a\ubuntu\ext4.vhdx".into(),
            ],
            ..Default::default()
        };
        let res = clean(&fs, &tools, &found, &AtomicBool::new(false));
        assert_eq!(*tools.shutdowns.borrow(), 1);
        assert_eq!(tools.compacted.borrow().len(), 2);
        assert_eq!(res.freed, 5_000_000_000);
        assert_eq!(res.removed, 1);
        assert_eq!(res.failed, 0);
        assert_eq!(res.done.len(), 1);
        assert!(res.notes.iter().any(|n| n.contains("already compact")));
    }

    #[test]
    fn clean_stops_when_shutdown_fails_or_cancelled() {
        let fs = FakeFiles::new(vec![(
            r"C:\Users\a\kiri\ext4.vhdx",
            vec![FileState::File(1_000)],
        )]);
        let mut tools = FakeTools::ok();
        tools.shutdown_res = Err("wsl error".into());
        let found = NativeFound {
            items: vec![r"C:\Users\a\kiri\ext4.vhdx".into()],
            ..Default::default()
        };
        let res = clean(&fs, &tools, &found, &AtomicBool::new(false));
        assert_eq!(res.failed, 1);
        assert!(tools.compacted.borrow().is_empty());

        let tools2 = FakeTools::ok();
        let res2 = clean(&fs, &tools2, &found, &AtomicBool::new(true));
        assert_eq!(*tools2.shutdowns.borrow(), 0);
        assert_eq!(res2.failed, 0);
    }
}

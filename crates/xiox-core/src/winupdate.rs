//! Windows Update cleanup: runs Windows Disk Cleanup (`Update Cleanup`, WinSxS)
//! through `cleanmgr.exe /sagerun:98` and clears downloaded update caches in
//! `%WinDir%\SoftwareDistribution\Download`.
//!
//! Uses `StateFlags0098` + companion marker `Xiox_StateFlags0098` (separate from
//! `winold.rs`'s `StateFlags0099`) so it never collides with Previous Installations
//! or user-configured `sageset` profiles.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use xiox_rules::Guard;

use crate::native::{NativeCleaned, NativeCtx, NativeFound, NativeItem};

/// Selection key: `native:windows_update_cleanup`.
pub const ID: &str = "windows_update_cleanup";
pub const LABEL: &str = "Windows Update cleanup";
pub const DESCRIPTION: &str =
    "Runs Windows Disk Cleanup (Update Cleanup) to prune superseded Windows Update components in WinSxS, and clears cached downloads in SoftwareDistribution\\Download.";
pub const WARNING: &str = "Superseded Windows updates are removed and can no longer be uninstalled. May take several minutes.";

pub const VOLUME_CACHES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VolumeCaches";
pub const HANDLER: &str = "Update Cleanup";
pub const FLAG_NAME: &str = "StateFlags0098";
pub const FLAG_VALUE: u32 = 2;
pub const MARKER_NAME: &str = "Xiox_StateFlags0098";
pub const SAGERUN_ARG: &str = "/sagerun:98";
pub const ITEM_CLEANMGR: &str = "cleanmgr:update_cleanup";
pub const ITEM_DOWNLOAD: &str = "software_distribution:download";
pub const MAX_WAIT: Duration = Duration::from_secs(60 * 60);
pub const POLL_STEP: Duration = Duration::from_millis(500);

/// Filesystem view for `%WinDir%\SoftwareDistribution\Download`.
pub trait UpdateFiles {
    fn download_dir(&self) -> Option<PathBuf>;
    fn list_files(&self, dir: &Path, cancel: &AtomicBool) -> Vec<(PathBuf, u64)>;
    fn delete_file(&self, path: &Path, guard: &Guard) -> Result<u64, String>;
}

/// Registry seam for `VolumeCaches\Update Cleanup` flags.
pub trait UpdateVolumeCaches {
    fn handler_exists(&self) -> bool;
    fn flagged(&self) -> Result<Vec<String>, String>;
    fn set_flag(&self) -> Result<(), String>;
    fn remove_flag(&self) -> Result<(), String>;
    fn has_marker(&self) -> Result<bool, String>;
    fn set_marker(&self) -> Result<(), String>;
    fn remove_marker(&self) -> Result<(), String>;
}

/// `cleanmgr.exe /sagerun:98` runner.
pub trait UpdateCleanmgr {
    fn available(&self) -> Result<(), String>;
    fn start(&self) -> Result<Box<dyn UpdateChild>, String>;
}

pub trait UpdateChild {
    fn poll(&mut self) -> Result<Option<i32>, String>;
}

struct FlagGuard<'a> {
    reg: &'a dyn UpdateVolumeCaches,
    armed: bool,
}

impl FlagGuard<'_> {
    fn finish(mut self) -> Result<(), String> {
        self.armed = false;
        remove_flag_and_marker(self.reg)
    }
}

impl Drop for FlagGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = remove_flag_and_marker(self.reg);
        }
    }
}

fn remove_flag_and_marker(reg: &dyn UpdateVolumeCaches) -> Result<(), String> {
    reg.remove_flag()?;
    reg.remove_marker().map_err(|e| format!("{MARKER_NAME}: {e}"))
}

pub fn analyze(fs: &dyn UpdateFiles, reg: &dyn UpdateVolumeCaches, cancel: &AtomicBool) -> NativeFound {
    let mut out = NativeFound::default();
    if let Some(dir) = fs.download_dir() {
        let files = fs.list_files(&dir, cancel);
        if cancel.load(Ordering::Relaxed) {
            return NativeFound::default();
        }
        let bytes: u64 = files.iter().map(|(_, b)| *b).sum();
        if !files.is_empty() {
            out.detail.push(format!(
                "{} ({}, {})",
                dir.display(),
                crate::sys::fmt_size(bytes),
                crate::sys::plural(files.len() as u64, "file", "files")
            ));
            out.files = files.len() as u64;
            out.bytes = bytes;
            out.count += 1;
            out.items.push(ITEM_DOWNLOAD.to_string());
            out.candidates
                .extend(
                    files
                        .into_iter()
                        .map(|(path, bytes)| crate::native::NativeCandidate {
                            path,
                            bytes,
                            files: 1,
                        }),
                );
        }
    }
    if reg.handler_exists() {
        out.detail.push(
            "Windows Update Cleanup (WinSxS): superseded update components cleaned by Windows Disk Cleanup (size calculated during cleanup).".into(),
        );
        out.count += 1;
        out.items.push(ITEM_CLEANMGR.to_string());
        if out.bytes == 0 {
            out.size_text = Some("WinSxS (varies)".to_string());
        }
    }
    out
}

pub struct CleanDeps<'a> {
    pub fs: &'a dyn UpdateFiles,
    pub reg: &'a dyn UpdateVolumeCaches,
    pub cleanmgr: &'a dyn UpdateCleanmgr,
    pub guard: &'a Guard,
    pub sleep: &'a dyn Fn(Duration),
}

pub fn clean(d: &CleanDeps, found: &NativeFound, cancel: &AtomicBool) -> NativeCleaned {
    let mut out = NativeCleaned::default();
    if found.items.is_empty() || cancel.load(Ordering::Relaxed) {
        return out;
    }
    let dl_dir = found.items.iter().any(|i| i == ITEM_DOWNLOAD).then(|| d.fs.download_dir()).flatten();
    if let Some(dir) = dl_dir {
        for (path, _size) in d.fs.list_files(&dir, cancel) {
            if cancel.load(Ordering::Relaxed) {
                out.note("Cleanup interrupted".into());
                return out;
            }
            match d.fs.delete_file(&path, d.guard) {
                Ok(freed) => {
                    out.freed = out.freed.saturating_add(freed);
                    out.removed += 1;
                }
                Err(e) => {
                    out.failed += 1;
                    out.note(format!("{}: {e}", path.display()));
                }
            }
        }
        if out.removed > 0 {
            out.done.push(format!(
                "{} ({})",
                dir.display(),
                crate::sys::fmt_size(out.freed)
            ));
        }
    }
    if !found.items.iter().any(|i| i == ITEM_CLEANMGR) || cancel.load(Ordering::Relaxed) {
        return out;
    }
    clean_handler(d, HANDLER, cancel, out)
}

fn clean_handler(d: &CleanDeps, handler: &str, cancel: &AtomicBool, mut out: NativeCleaned) -> NativeCleaned {
    if !d.reg.handler_exists() {
        out.failed += 1;
        out.note(format!("Disk Cleanup handler unavailable: {handler}"));
        return out;
    }
    if let Err(e) = d.cleanmgr.available() {
        out.failed += 1;
        out.note(format!("Disk Cleanup not available: {e}"));
        return out;
    }
    match d.reg.flagged() {
        Err(e) => {
            out.failed += 1;
            out.note(format!("Disk Cleanup settings not readable ({e}): not proceeding"));
            return out;
        }
        Ok(keys) if keys.len() == 1 && keys[0].eq_ignore_ascii_case(handler) && d.reg.has_marker() == Ok(true) => {
            if let Err(e) = remove_flag_and_marker(d.reg) {
                out.failed += 1;
                out.note(format!("{FLAG_NAME} left over from an interrupted Xiox cleanup could not be removed ({e})."));
                return out;
            }
        }
        Ok(keys) if !keys.is_empty() => {
            out.failed += 1;
            out.note(format!(
                "{FLAG_NAME} is already set by another program in: {}. Not proceeding.",
                keys.join(", ")
            ));
            return out;
        }
        Ok(_) => {}
    }
    let guard = FlagGuard { reg: d.reg, armed: true };
    let mut started = false;
    let ran = d
        .reg
        .set_marker()
        .map_err(|e| format!("{MARKER_NAME} not written: {e}"))
        .and_then(|()| d.reg.set_flag().map_err(|e| format!("{FLAG_NAME} not written: {e}")))
        .and_then(|()| {
            if cancel.load(Ordering::Relaxed) {
                return Ok(WaitEnd::Cancelled);
            }
            let mut child = d.cleanmgr.start().map_err(|e| format!("cleanmgr.exe not started: {e}"))?;
            started = true;
            wait_child(child.as_mut(), cancel, MAX_WAIT, d.sleep)
        });
    let removed = guard.finish();
    match ran {
        Ok(WaitEnd::Exited(0)) => {
            out.removed += 1;
            out.done.push(format!("{handler} finished via Disk Cleanup."));
        }
        Ok(WaitEnd::Exited(code)) => {
            out.failed += 1;
            out.note(format!("{handler} failed with code {code}."));
        }
        Ok(WaitEnd::Cancelled) if !started => out.note("Cancelled before Disk Cleanup started.".into()),
        Ok(WaitEnd::Cancelled) => {
            out.note("Cancelled: stopped waiting for Disk Cleanup (cleanmgr), which may continue on its own.".into());
        }
        Ok(WaitEnd::TimedOut) => {
            out.failed += 1;
            out.note("Disk Cleanup did not finish within 1 hour: stopped waiting (it may continue on its own).".into());
        }
        Err(e) => {
            out.failed += 1;
            out.note(e);
        }
    }
    if let Err(e) = removed {
        out.failed += 1;
        out.note(format!("{FLAG_NAME} not removed from HKLM\\{VOLUME_CACHES}\\{handler}: {e}"));
    }
    out
}

enum WaitEnd {
    Exited(i32),
    Cancelled,
    TimedOut,
}

fn wait_child(
    child: &mut dyn UpdateChild,
    cancel: &AtomicBool,
    max: Duration,
    sleep: &dyn Fn(Duration),
) -> Result<WaitEnd, String> {
    let mut waited = Duration::ZERO;
    loop {
        if let Some(code) = child.poll()? {
            return Ok(WaitEnd::Exited(code));
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(WaitEnd::Cancelled);
        }
        if waited >= max {
            return Ok(WaitEnd::TimedOut);
        }
        sleep(POLL_STEP);
        waited += POLL_STEP;
    }
}

fn run_analyze(ctx: &NativeCtx) -> NativeFound {
    analyze(&win::RealUpdateFiles, &win::RealVolumeCaches(HANDLER), ctx.cancel)
}

fn run_clean(ctx: &NativeCtx, found: &NativeFound) -> NativeCleaned {
    let cleanmgr = win::RealCleanmgr { system32: win::system_dir() };
    let deps = CleanDeps {
        fs: &win::RealUpdateFiles,
        reg: &win::RealVolumeCaches(HANDLER),
        cleanmgr: &cleanmgr,
        guard: ctx.guard,
        sleep: &std::thread::sleep,
    };
    clean(&deps, found, ctx.cancel)
}

pub fn items() -> Vec<NativeItem> {
    let mut items = vec![NativeItem {
        id: ID,
        group: crate::sysclean::GROUP,
        label: LABEL,
        description: DESCRIPTION,
        warning: Some(WARNING),
        warning_extra: None,
        default_on: false,
        needs_admin: true,
        running: &["cleanmgr.exe", "dism.exe", "tiworker.exe"],
        needs_preview: true,
        analyze: run_analyze,
        clean: run_clean,
    }];
    items.extend(maintenance::items());
    items
}

mod maintenance;
pub(crate) use maintenance::always_confirm;

mod win {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD,
        REG_LINK, REG_OPTION_OPEN_LINK, REG_SZ,
    };
    use windows_sys::Win32::System::SystemInformation::{GetSystemDirectoryW, GetSystemWindowsDirectoryW};
    use xiox_rules::Guard;

    use super::{
        UpdateChild, UpdateCleanmgr, UpdateFiles, UpdateVolumeCaches, FLAG_NAME, FLAG_VALUE, MARKER_NAME,
        SAGERUN_ARG, VOLUME_CACHES,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn os_error(code: u32) -> String {
        std::io::Error::from_raw_os_error(code as i32).to_string()
    }

    pub fn system_dir() -> Option<PathBuf> {
        let mut buf = [0u16; 520];
        // SAFETY: `buf` has `buf.len()` writable u16 elements matching the length argument.
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])))
    }

    fn windows_dir() -> Option<PathBuf> {
        let mut buf = [0u16; 520];
        // SAFETY: `buf` has `buf.len()` writable u16 elements matching the length argument.
        let n = unsafe { GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])))
    }

    fn is_reparse(md: &std::fs::Metadata) -> bool {
        md.file_type().is_symlink() || md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    pub struct RealUpdateFiles;

    impl UpdateFiles for RealUpdateFiles {
        fn download_dir(&self) -> Option<PathBuf> {
            let dir = windows_dir()?.join("SoftwareDistribution").join("Download");
            std::fs::symlink_metadata(&dir)
                .ok()
                .filter(|md| md.is_dir() && !is_reparse(md))
                .map(|_| dir)
        }

        fn list_files(&self, dir: &Path, cancel: &AtomicBool) -> Vec<(PathBuf, u64)> {
            let mut out = Vec::new();
            let mut stack = vec![dir.to_path_buf()];
            while let Some(d) = stack.pop() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(rd) = std::fs::read_dir(&d) else {
                    continue;
                };
                for e in rd.flatten() {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(md) = e.metadata() else {
                        continue;
                    };
                    if is_reparse(&md) {
                        continue;
                    }
                    if md.is_dir() {
                        stack.push(e.path());
                    } else if md.is_file() {
                        out.push((e.path(), md.len()));
                    }
                }
            }
            out
        }

        fn delete_file(&self, path: &Path, guard: &Guard) -> Result<u64, String> {
            xiox_rules::delete_checked_with(path, guard)
        }
    }

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: valid HKEY opened via `RegOpenKeyExW`, closed once.
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn open(parent: HKEY, path: &str, options: u32, access: u32) -> Result<Key, u32> {
        let w = wide(path);
        let mut out: HKEY = null_mut();
        // SAFETY: `w` is NUL-terminated UTF-16 and `out` is a valid output handle pointer.
        let rc = unsafe { RegOpenKeyExW(parent, w.as_ptr(), options, access | KEY_WOW64_64KEY, &mut out) };
        if rc == ERROR_SUCCESS { Ok(Key(out)) } else { Err(rc) }
    }

    fn is_reg_link(key: &Key) -> bool {
        let w = wide("SymbolicLinkValue");
        let mut ty = 0u32;
        // SAFETY: valid open key, NUL-terminated value name, output type pointer only.
        let rc = unsafe { RegQueryValueExW(key.0, w.as_ptr(), null(), &mut ty, null_mut(), null_mut()) };
        rc == ERROR_SUCCESS && ty == REG_LINK
    }

    fn open_handler(handler: &str, access: u32) -> Result<Key, String> {
        let path = format!(r"{VOLUME_CACHES}\{handler}");
        let k = open(HKEY_LOCAL_MACHINE, &path, REG_OPTION_OPEN_LINK, access | KEY_QUERY_VALUE)
            .map_err(|rc| format!("HKLM\\{path}: {}", os_error(rc)))?;
        if is_reg_link(&k) {
            return Err(format!("HKLM\\{path} is a registry symbolic link"));
        }
        Ok(k)
    }

    fn has_value(key: &Key, name: &str) -> Result<bool, u32> {
        let w = wide(name);
        // SAFETY: valid open key, NUL-terminated name, querying existence only.
        let rc = unsafe { RegQueryValueExW(key.0, w.as_ptr(), null(), null_mut(), null_mut(), null_mut()) };
        match rc {
            ERROR_SUCCESS => Ok(true),
            ERROR_FILE_NOT_FOUND => Ok(false),
            other => Err(other),
        }
    }

    pub struct RealVolumeCaches(pub &'static str);

    impl UpdateVolumeCaches for RealVolumeCaches {
        fn handler_exists(&self) -> bool {
            open_handler(self.0, KEY_QUERY_VALUE).is_ok()
        }

        fn flagged(&self) -> Result<Vec<String>, String> {
            let root = open(
                HKEY_LOCAL_MACHINE,
                VOLUME_CACHES,
                REG_OPTION_OPEN_LINK,
                KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE,
            )
            .map_err(|rc| format!("HKLM\\{VOLUME_CACHES}: {}", os_error(rc)))?;
            if is_reg_link(&root) {
                return Err(format!("HKLM\\{VOLUME_CACHES} is a registry symbolic link"));
            }
            let mut out = Vec::new();
            let mut idx = 0u32;
            loop {
                let mut buf = [0u16; 260];
                let mut len = buf.len() as u32;
                // SAFETY: `buf` has `len` writable u16 elements; optional pointers are null.
                let rc = unsafe {
                    RegEnumKeyExW(
                        root.0,
                        idx,
                        buf.as_mut_ptr(),
                        &mut len,
                        null(),
                        null_mut(),
                        null_mut(),
                        null_mut(),
                    )
                };
                if rc == ERROR_NO_MORE_ITEMS {
                    break;
                }
                if rc != ERROR_SUCCESS {
                    return Err(os_error(rc));
                }
                let name = String::from_utf16_lossy(&buf[..len as usize]);
                let sub = open(root.0, &name, REG_OPTION_OPEN_LINK, KEY_QUERY_VALUE)
                    .map_err(|e| format!("{name}: {}", os_error(e)))?;
                if !is_reg_link(&sub) && has_value(&sub, FLAG_NAME).map_err(os_error)? {
                    out.push(name);
                }
                idx += 1;
            }
            Ok(out)
        }

        fn set_flag(&self) -> Result<(), String> {
            let k = open_handler(self.0, KEY_SET_VALUE)?;
            let w = wide(FLAG_NAME);
            let bytes = FLAG_VALUE.to_le_bytes();
            // SAFETY: valid key with KEY_SET_VALUE, NUL-terminated name, 4-byte DWORD buffer.
            let rc = unsafe { RegSetValueExW(k.0, w.as_ptr(), 0, REG_DWORD, bytes.as_ptr(), bytes.len() as u32) };
            if rc == ERROR_SUCCESS { Ok(()) } else { Err(os_error(rc)) }
        }

        fn remove_flag(&self) -> Result<(), String> {
            let k = open_handler(self.0, KEY_SET_VALUE)?;
            let w = wide(FLAG_NAME);
            // SAFETY: valid key with KEY_SET_VALUE, NUL-terminated value name.
            let rc = unsafe { RegDeleteValueW(k.0, w.as_ptr()) };
            if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(os_error(rc)) }
        }

        fn has_marker(&self) -> Result<bool, String> {
            let k = open_handler(self.0, KEY_QUERY_VALUE)?;
            has_value(&k, MARKER_NAME).map_err(os_error)
        }

        fn set_marker(&self) -> Result<(), String> {
            let k = open_handler(self.0, KEY_SET_VALUE)?;
            let w = wide(MARKER_NAME);
            let val = wide(&crate::sys::stamp());
            let bytes: Vec<u8> = val.iter().flat_map(|u| u.to_le_bytes()).collect();
            // SAFETY: valid key with KEY_SET_VALUE, NUL-terminated name and REG_SZ payload.
            let rc = unsafe { RegSetValueExW(k.0, w.as_ptr(), 0, REG_SZ, bytes.as_ptr(), bytes.len() as u32) };
            if rc == ERROR_SUCCESS { Ok(()) } else { Err(os_error(rc)) }
        }

        fn remove_marker(&self) -> Result<(), String> {
            let k = open_handler(self.0, KEY_SET_VALUE)?;
            let w = wide(MARKER_NAME);
            // SAFETY: valid key with KEY_SET_VALUE, NUL-terminated value name.
            let rc = unsafe { RegDeleteValueW(k.0, w.as_ptr()) };
            if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(os_error(rc)) }
        }
    }

    pub struct RealCleanmgr {
        pub system32: Option<PathBuf>,
    }

    impl RealCleanmgr {
        fn exe(&self) -> Result<(&PathBuf, PathBuf), String> {
            let dir = self
                .system32
                .as_ref()
                .ok_or_else(|| "System32 directory not found".to_string())?;
            let exe = dir.join("cleanmgr.exe");
            if !exe.is_file() {
                return Err("cleanmgr.exe not found in the system folder".into());
            }
            Ok((dir, exe))
        }
    }

    pub(super) struct RealChild(pub(super) std::process::Child);

    impl UpdateChild for RealChild {
        fn poll(&mut self) -> Result<Option<i32>, String> {
            self.0
                .try_wait()
                .map(|opt| opt.map(|s| s.code().unwrap_or(-1)))
                .map_err(|e| e.to_string())
        }
    }

    impl UpdateCleanmgr for RealCleanmgr {
        fn available(&self) -> Result<(), String> {
            self.exe().map(|_| ())
        }

        fn start(&self) -> Result<Box<dyn UpdateChild>, String> {
            let (dir, exe) = self.exe()?;
            let child = std::process::Command::new(&exe)
                .arg(SAGERUN_ARG)
                .current_dir(dir)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                .spawn()
                .map_err(|e| e.to_string())?;
            Ok(Box::new(RealChild(child)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct FakeUpdateFiles {
        dir: Option<PathBuf>,
        files: Vec<(PathBuf, u64)>,
        deleted: RefCell<Vec<PathBuf>>,
    }

    impl UpdateFiles for FakeUpdateFiles {
        fn download_dir(&self) -> Option<PathBuf> {
            self.dir.clone()
        }
        fn list_files(&self, _dir: &Path, _cancel: &AtomicBool) -> Vec<(PathBuf, u64)> {
            self.files.clone()
        }
        fn delete_file(&self, path: &Path, _guard: &Guard) -> Result<u64, String> {
            self.deleted.borrow_mut().push(path.to_path_buf());
            Ok(self.files.iter().find(|(p, _)| p == path).map_or(0, |(_, b)| *b))
        }
    }

    struct FakeReg {
        exists: bool,
        flagged: RefCell<Vec<String>>,
        marker: Cell<bool>,
        flag_set: Cell<bool>,
        cancel_on_flag: Option<AtomicBool>,
    }

    impl UpdateVolumeCaches for FakeReg {
        fn handler_exists(&self) -> bool {
            self.exists
        }
        fn flagged(&self) -> Result<Vec<String>, String> {
            Ok(self.flagged.borrow().clone())
        }
        fn set_flag(&self) -> Result<(), String> {
            self.flag_set.set(true);
            if let Some(cancel) = &self.cancel_on_flag {
                cancel.store(true, Ordering::Relaxed);
            }
            Ok(())
        }
        fn remove_flag(&self) -> Result<(), String> {
            self.flag_set.set(false);
            self.flagged.borrow_mut().clear();
            Ok(())
        }
        fn has_marker(&self) -> Result<bool, String> {
            Ok(self.marker.get())
        }
        fn set_marker(&self) -> Result<(), String> {
            self.marker.set(true);
            Ok(())
        }
        fn remove_marker(&self) -> Result<(), String> {
            self.marker.set(false);
            Ok(())
        }
    }

    struct DoneChild(Option<i32>);
    impl UpdateChild for DoneChild {
        fn poll(&mut self) -> Result<Option<i32>, String> {
            Ok(self.0.take().or(Some(0)))
        }
    }

    struct FakeCleanmgr {
        started: Cell<usize>,
    }

    impl UpdateCleanmgr for FakeCleanmgr {
        fn available(&self) -> Result<(), String> {
            Ok(())
        }
        fn start(&self) -> Result<Box<dyn UpdateChild>, String> {
            self.started.set(self.started.get() + 1);
            Ok(Box::new(DoneChild(Some(0))))
        }
    }

    #[test]
    fn analyze_reports_winsxs_label_when_no_downloads_and_sums_when_present() {
        let empty_fs = FakeUpdateFiles { dir: None, files: vec![], deleted: RefCell::new(vec![]) };
        let reg = FakeReg {
            exists: true,
            flagged: RefCell::new(vec![]),
            marker: Cell::new(false),
            flag_set: Cell::new(false),
            cancel_on_flag: None,
        };
        let found = analyze(&empty_fs, &reg, &AtomicBool::new(false));
        assert_eq!(found.bytes, 0);
        assert_eq!(found.size_text.as_deref(), Some("WinSxS (varies)"));
        assert_eq!(found.items, vec![ITEM_CLEANMGR]);

        let dl_fs = FakeUpdateFiles {
            dir: Some(PathBuf::from(r"C:\Windows\SoftwareDistribution\Download")),
            files: vec![(PathBuf::from(r"C:\Windows\SoftwareDistribution\Download\a.cab"), 512)],
            deleted: RefCell::new(vec![]),
        };
        let found = analyze(&dl_fs, &reg, &AtomicBool::new(false));
        assert_eq!(found.bytes, 512);
        assert_eq!(found.files, 1);
        assert!(found.size_text.is_none());
        assert_eq!(found.items, vec![ITEM_DOWNLOAD, ITEM_CLEANMGR]);
    }

    #[test]
    fn maintenance_requires_a_matching_preview_and_explicit_choice() {
        let cancel = AtomicBool::new(false);
        let env = xiox_rules::Env::default();
        let guard = Guard::new(&env);
        let ctx = NativeCtx { projects: None, env: &env, guard: &guard, cancel: &cancel };
        let wrong = NativeFound { items: vec![ITEM_DOWNLOAD.into()], ..Default::default() };
        for item in items().into_iter().skip(1) {
            assert!(!item.default_on && item.needs_admin && item.needs_preview && item.warning.is_some());
            assert!(always_confirm(item.id));
            let out = (item.clean)(&ctx, &wrong);
            assert_eq!(out.removed, 0);
            assert!(!out.notes.is_empty());
        }
    }

    #[test]
    fn clean_refuses_foreign_stateflags_and_recovers_xiox_marker() {
        let env = xiox_rules::Env::default();
        let guard = Guard::new(&env);
        let fs = FakeUpdateFiles { dir: None, files: vec![], deleted: RefCell::new(vec![]) };
        let cm = FakeCleanmgr { started: Cell::new(0) };
        let found = NativeFound { items: vec![ITEM_CLEANMGR.into()], ..Default::default() };

        // Foreign StateFlags0098 without Xiox marker: refused, cleanmgr never started.
        let foreign = FakeReg {
            exists: true,
            flagged: RefCell::new(vec!["Temporary Files".into()]),
            marker: Cell::new(false),
            flag_set: Cell::new(true),
            cancel_on_flag: None,
        };
        let deps = CleanDeps { fs: &fs, reg: &foreign, cleanmgr: &cm, guard: &guard, sleep: &|_| {} };
        let res = clean(&deps, &found, &AtomicBool::new(false));
        assert_eq!(res.failed, 1);
        assert_eq!(cm.started.get(), 0);

        // Leftover Xiox flag + marker on Update Cleanup: recovered, cleanmgr runs, flag/marker removed.
        let leftover = FakeReg {
            exists: true,
            flagged: RefCell::new(vec![HANDLER.into()]),
            marker: Cell::new(true),
            flag_set: Cell::new(true),
            cancel_on_flag: None,
        };
        let deps = CleanDeps { fs: &fs, reg: &leftover, cleanmgr: &cm, guard: &guard, sleep: &|_| {} };
        let res = clean(&deps, &found, &AtomicBool::new(false));
        assert_eq!((res.removed, res.failed, cm.started.get()), (1, 0, 1));
        assert!(!leftover.flag_set.get() && !leftover.marker.get());

        let stopped = FakeReg { cancel_on_flag: Some(AtomicBool::new(false)), ..leftover };
        let deps = CleanDeps { fs: &fs, reg: &stopped, cleanmgr: &cm, guard: &guard, sleep: &|_| {} };
        let res = clean(&deps, &found, stopped.cancel_on_flag.as_ref().unwrap());
        assert_eq!((res.removed, cm.started.get()), (0, 1));
        assert!(res.notes.iter().any(|note| note.contains("before Disk Cleanup")));
        assert!(!stopped.flag_set.get() && !stopped.marker.get());
    }
}

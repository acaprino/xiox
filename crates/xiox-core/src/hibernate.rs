//! Windows hibernation file (`%SystemDrive%\hiberfil.sys`).
//!
//! `hiberfil.sys` is held open exclusively by the Windows kernel and must never
//! be deleted as a file: disabling hibernation through `powercfg.exe /h off`
//! lets Windows remove it safely.
//!
//! System access goes through [`Files`] and [`Powercfg`] so unit tests exercise
//! every branch without touching Windows settings; [`items`] wires the real
//! Win32 implementations in `mod win`.

use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::native::{NativeCleaned, NativeCtx, NativeFound, NativeItem};

/// Selection key: `native:hibernation`.
pub const ID: &str = "hibernation";
pub const LABEL: &str = "Windows hibernation file";
pub const DESCRIPTION: &str =
    "Disables Windows hibernation and removes hiberfil.sys from the system drive.";
pub const WARNING: &str = "Disables hibernation and Fast Startup. You can turn it back on later by running `powercfg /h on` as administrator.";
pub const FILE_NAME: &str = "hiberfil.sys";
pub const ITEM_KEY: &str = "hiberfil.sys";

/// What exists at `hiberfil.sys`, without opening the file or following links.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Missing,
    /// Regular file with its size in bytes.
    File(u64),
    /// Symbolic link, junction, or other reparse point.
    Reparse,
    Dir,
    Unreadable,
}

/// Read-only view of the system drive and `hiberfil.sys`.
pub trait Files {
    /// System drive root (`C:\`) from `GetSystemWindowsDirectoryW`, never from env vars.
    fn system_drive(&self) -> Option<PathBuf>;
    fn stat(&self, p: &Path) -> FileState;
}

/// `powercfg.exe` in System32.
pub trait Powercfg {
    /// Runs `powercfg.exe /h off` by absolute path.
    fn disable_hibernation(&self) -> Result<(), String>;
}

/// `true` only for `X:\` (disk letter + root dir, nothing else).
fn is_drive_root(p: &Path) -> bool {
    let mut c = p.components();
    matches!(c.next(), Some(Component::Prefix(pre)) if matches!(pre.kind(), Prefix::Disk(_)))
        && matches!(c.next(), Some(Component::RootDir))
        && c.next().is_none()
}

/// `<SystemDrive>\hiberfil.sys`, or `None` if the system drive is not a plain disk root.
pub fn hiberfil_path(fs: &dyn Files) -> Option<PathBuf> {
    let drive = fs.system_drive()?;
    is_drive_root(&drive).then(|| drive.join(FILE_NAME))
}

pub fn analyze(fs: &dyn Files) -> NativeFound {
    let Some(path) = hiberfil_path(fs) else {
        return NativeFound::default();
    };
    match fs.stat(&path) {
        FileState::File(bytes) => NativeFound {
            detail: vec![format!("{} ({})", path.display(), crate::sys::fmt_size(bytes))],
            count: 1,
            files: 1,
            bytes,
            size_text: None,
            skipped: 0,
            items: vec![ITEM_KEY.to_string()],
            candidates: vec![crate::native::NativeCandidate {
                path,
                bytes,
                files: 1,
            }],
        },
        FileState::Missing => NativeFound::default(),
        FileState::Reparse | FileState::Dir | FileState::Unreadable => NativeFound {
            skipped: 1,
            ..NativeFound::default()
        },
    }
}

pub fn clean(
    fs: &dyn Files,
    powercfg: &dyn Powercfg,
    found: &NativeFound,
    cancel: &AtomicBool,
) -> NativeCleaned {
    let mut out = NativeCleaned::default();
    if !found.items.iter().any(|i| i == ITEM_KEY) || cancel.load(Ordering::SeqCst) {
        return out;
    }
    let Some(path) = hiberfil_path(fs) else {
        out.failed = 1;
        out.note("System drive not found.".into());
        return out;
    };
    let before = match fs.stat(&path) {
        FileState::Missing => return out,
        FileState::File(bytes) => bytes,
        FileState::Reparse => {
            out.failed = 1;
            out.note("hiberfil.sys is a link or reparse point: left alone.".into());
            return out;
        }
        FileState::Dir => {
            out.failed = 1;
            out.note("hiberfil.sys is a directory: left alone.".into());
            return out;
        }
        FileState::Unreadable => {
            out.failed = 1;
            out.note("Could not inspect hiberfil.sys.".into());
            return out;
        }
    };
    if let Err(e) = powercfg.disable_hibernation() {
        out.failed = 1;
        out.note(format!("powercfg /h off failed: {e}"));
        return out;
    }
    match fs.stat(&path) {
        FileState::Missing => {
            out.freed = before;
            out.removed = 1;
            out.done
                .push(format!("{} ({})", path.display(), crate::sys::fmt_size(before)));
        }
        FileState::File(after) if after < before => {
            out.freed = before - after;
            out.removed = 1;
            out.done
                .push(format!("{} ({})", path.display(), crate::sys::fmt_size(before - after)));
            out.note("Hibernation disabled; hiberfil.sys shrank but is still present.".into());
        }
        FileState::File(_) => {
            out.failed = 1;
            out.note(
                "powercfg /h off succeeded, but hiberfil.sys is still present: restart Windows to finish freeing the space."
                    .into(),
            );
        }
        FileState::Reparse | FileState::Dir | FileState::Unreadable => {
            out.failed = 1;
            out.note("powercfg /h off finished, but hiberfil.sys could not be verified.".into());
        }
    }
    out
}

fn run_analyze(_ctx: &NativeCtx) -> NativeFound {
    analyze(&win::RealFiles)
}

fn run_clean(ctx: &NativeCtx, found: &NativeFound) -> NativeCleaned {
    let powercfg = win::RealPowercfg {
        system32: win::system_dir(),
    };
    clean(&win::RealFiles, &powercfg, found, ctx.cancel)
}

pub fn items() -> Vec<NativeItem> {
    vec![NativeItem {
        id: ID,
        group: crate::sysclean::GROUP,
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

// ---------------------------------------------------------------------------
// Real Win32 implementations.

mod win {
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::process::CommandExt;
    use std::path::{Component, Path, PathBuf, Prefix};
    use std::ptr::null;

    use windows_sys::Win32::Foundation::{
        GetLastError, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, WIN32_FIND_DATAW,
    };
    use windows_sys::Win32::System::SystemInformation::{
        GetSystemDirectoryW, GetSystemWindowsDirectoryW,
    };

    use super::{FileState, Files, Powercfg};

    /// `%SystemRoot%\System32` from `GetSystemDirectoryW` (never from `PATH`).
    pub fn system_dir() -> Option<PathBuf> {
        let mut buf = [0u16; 520];
        // SAFETY: `buf` has `buf.len()` writable u16 elements and the length passed matches it.
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])))
    }

    pub struct RealFiles;

    impl Files for RealFiles {
        fn system_drive(&self) -> Option<PathBuf> {
            let mut buf = [0u16; 520];
            // SAFETY: `buf` has `buf.len()` writable u16 elements and the length passed matches it.
            let n = unsafe { GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) }
                as usize;
            if n == 0 || n >= buf.len() {
                return None;
            }
            let windir = PathBuf::from(OsString::from_wide(&buf[..n]));
            match windir.components().next() {
                Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)) => {
                    let mut root = p.as_os_str().to_os_string();
                    root.push("\\");
                    Some(PathBuf::from(root))
                }
                _ => None,
            }
        }

        fn stat(&self, p: &Path) -> FileState {
            // FindFirstFileExW reads the directory entry without opening the file, so it works
            // even when the Windows kernel holds hiberfil.sys open exclusively.
            let mut wide: Vec<u16> = p.as_os_str().encode_wide().collect();
            wide.push(0);
            let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
            // SAFETY: `wide` is NUL-terminated UTF-16 and `data` is a valid output struct.
            let handle = unsafe {
                FindFirstFileExW(
                    wide.as_ptr(),
                    FindExInfoBasic,
                    (&mut data as *mut WIN32_FIND_DATAW).cast::<c_void>(),
                    FindExSearchNameMatch,
                    null(),
                    0,
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                let err = unsafe { GetLastError() };
                return if err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND {
                    FileState::Missing
                } else {
                    FileState::Unreadable
                };
            }
            // SAFETY: `handle` is a valid find handle returned by `FindFirstFileExW`.
            unsafe { FindClose(handle) };
            let attrs = data.dwFileAttributes;
            if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                FileState::Reparse
            } else if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
                FileState::Dir
            } else {
                let size = ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64);
                FileState::File(size)
            }
        }
    }

    pub struct RealPowercfg {
        pub system32: Option<PathBuf>,
    }

    impl Powercfg for RealPowercfg {
        fn disable_hibernation(&self) -> Result<(), String> {
            let dir = self
                .system32
                .as_ref()
                .ok_or_else(|| "System32 directory not found".to_string())?;
            let exe = dir.join("powercfg.exe");
            if !exe.is_file() {
                return Err("powercfg.exe not found in System32".into());
            }
            let out = std::process::Command::new(&exe)
                .args(["/h", "off"])
                .current_dir(dir)
                .stdin(std::process::Stdio::null())
                .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                .output()
                .map_err(|e| e.to_string())?;
            if out.status.success() {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let detail = if !stderr.is_empty() { stderr } else { stdout };
            if !detail.is_empty() {
                Err(detail)
            } else {
                Err(format!(
                    "exit code {}",
                    out.status.code().map_or_else(|| "unknown".into(), |c| c.to_string())
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct FakeFiles {
        drive: Option<PathBuf>,
        states: RefCell<Vec<FileState>>,
    }

    impl FakeFiles {
        fn with(drive: Option<&str>, states: Vec<FileState>) -> Self {
            Self {
                drive: drive.map(PathBuf::from),
                states: RefCell::new(states),
            }
        }
    }

    impl Files for FakeFiles {
        fn system_drive(&self) -> Option<PathBuf> {
            self.drive.clone()
        }

        fn stat(&self, _p: &Path) -> FileState {
            let mut q = self.states.borrow_mut();
            if q.len() > 1 {
                q.remove(0)
            } else {
                q.first().copied().unwrap_or(FileState::Missing)
            }
        }
    }

    struct FakePowercfg {
        result: Result<(), String>,
        calls: RefCell<u32>,
    }

    impl FakePowercfg {
        fn ok() -> Self {
            Self {
                result: Ok(()),
                calls: RefCell::new(0),
            }
        }

        fn err(msg: &str) -> Self {
            Self {
                result: Err(msg.into()),
                calls: RefCell::new(0),
            }
        }
    }

    impl Powercfg for FakePowercfg {
        fn disable_hibernation(&self) -> Result<(), String> {
            *self.calls.borrow_mut() += 1;
            self.result.clone()
        }
    }

    #[test]
    fn item_metadata_and_registration() {
        let all = crate::native::all();
        let item = all.iter().find(|i| i.id == ID).expect("hibernation item registered");
        assert_eq!(item.group, crate::sysclean::GROUP);
        assert!(!item.default_on);
        assert!(item.needs_admin);
        assert!(item.warning.is_some());
    }

    #[test]
    fn hiberfil_path_accepts_plain_drive_root_only() {
        let ok = FakeFiles::with(Some(r"C:\"), vec![]);
        assert_eq!(hiberfil_path(&ok), Some(PathBuf::from(r"C:\hiberfil.sys")));

        for bad in [r"C:\Windows", r"\\server\share", r"C:", ""] {
            let f = FakeFiles::with(Some(bad), vec![]);
            assert_eq!(hiberfil_path(&f), None, "should reject {bad:?}");
        }
    }

    #[test]
    fn analyze_reports_file_size_or_empty_when_missing() {
        let missing = FakeFiles::with(Some(r"C:\"), vec![FileState::Missing]);
        let f = analyze(&missing);
        assert_eq!(f.bytes, 0);
        assert_eq!(f.files, 0);
        assert!(f.items.is_empty());

        let present = FakeFiles::with(Some(r"C:\"), vec![FileState::File(12_580_000_000)]);
        let f = analyze(&present);
        assert_eq!(f.bytes, 12_580_000_000);
        assert_eq!(f.files, 1);
        assert_eq!(f.count, 1);
        assert_eq!(f.items, vec![ITEM_KEY]);
    }

    #[test]
    fn analyze_skips_reparse_point_and_directory() {
        for state in [FileState::Reparse, FileState::Dir, FileState::Unreadable] {
            let f = analyze(&FakeFiles::with(Some(r"C:\"), vec![state]));
            assert_eq!(f.bytes, 0);
            assert!(f.items.is_empty());
            assert_eq!(f.skipped, 1);
        }
    }

    #[test]
    fn clean_disables_hibernation_and_reports_freed_bytes() {
        let fs = FakeFiles::with(
            Some(r"C:\"),
            vec![FileState::File(4_000_000_000), FileState::Missing],
        );
        let pcfg = FakePowercfg::ok();
        let found = NativeFound {
            items: vec![ITEM_KEY.into()],
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let res = clean(&fs, &pcfg, &found, &cancel);
        assert_eq!(*pcfg.calls.borrow(), 1);
        assert_eq!(res.freed, 4_000_000_000);
        assert_eq!(res.removed, 1);
        assert_eq!(res.failed, 0);
        assert_eq!(res.done.len(), 1);
    }

    #[test]
    fn clean_refuses_reparse_point_without_running_powercfg() {
        let fs = FakeFiles::with(Some(r"C:\"), vec![FileState::Reparse]);
        let pcfg = FakePowercfg::ok();
        let found = NativeFound {
            items: vec![ITEM_KEY.into()],
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let res = clean(&fs, &pcfg, &found, &cancel);
        assert_eq!(*pcfg.calls.borrow(), 0);
        assert_eq!(res.failed, 1);
        assert_eq!(res.freed, 0);
    }

    #[test]
    fn clean_reports_failure_when_powercfg_errors() {
        let fs = FakeFiles::with(Some(r"C:\"), vec![FileState::File(1_000)]);
        let pcfg = FakePowercfg::err("access denied");
        let found = NativeFound {
            items: vec![ITEM_KEY.into()],
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let res = clean(&fs, &pcfg, &found, &cancel);
        assert_eq!(res.failed, 1);
        assert_eq!(res.freed, 0);
        assert!(res.notes[0].contains("access denied"));
    }

    #[test]
    fn clean_respects_cancel_and_empty_found() {
        let fs = FakeFiles::with(Some(r"C:\"), vec![FileState::File(1_000)]);
        let pcfg = FakePowercfg::ok();
        let found = NativeFound {
            items: vec![ITEM_KEY.into()],
            ..Default::default()
        };
        let cancel = AtomicBool::new(true);
        let res = clean(&fs, &pcfg, &found, &cancel);
        assert_eq!(*pcfg.calls.borrow(), 0);
        assert_eq!(res.freed, 0);
        assert_eq!(res.failed, 0);

        let res2 = clean(&fs, &pcfg, &NativeFound::default(), &AtomicBool::new(false));
        assert_eq!(*pcfg.calls.borrow(), 0);
        assert_eq!(res2.freed, 0);
    }
}

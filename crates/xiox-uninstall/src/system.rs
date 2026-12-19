//! The few calls into Windows: running a tool without a window, the processes and their parents,
//! starting a program through the shell and waiting for it, the restart queue, the drive type and
//! the resolution of a package's indirect strings. Where there is no Windows each one answers as
//! if nothing were there.

use std::path::Path;
use std::time::Duration;

/// A running process: its id, its parent's id and the name of its executable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub name: String,
}

impl Proc {
    pub fn new(pid: u32, parent: u32, name: &str) -> Proc {
        Proc {
            pid,
            parent,
            name: name.to_string(),
        }
    }
}

#[path = "../../shared/bounded.rs"]
mod bounded;

#[cfg(windows)]
fn system_tool(program: &str) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0; 512];
    // SAFETY: the buffer holds the advertised number of writable UTF-16 units.
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    let dir = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
    Some(dir.join(match program {
        "powershell.exe" => r"WindowsPowerShell\v1.0\powershell.exe",
        "schtasks" => "schtasks.exe",
        "sc" => "sc.exe",
        "reg" => "reg.exe",
        _ => return None,
    }))
}

/// Runs a console tool without a window: whether it succeeded, and its output (stdout then stderr).
pub fn run_quiet(program: &str, args: &[&str]) -> (bool, String) {
    #[cfg(windows)]
    let Some(program) = system_tool(program) else {
        return (false, "Windows system tool unavailable".into());
    };
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.stdin(std::process::Stdio::null());
    match bounded::run_bounded(&mut cmd, bounded::Limits::default()) {
        Ok(o) => {
            let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
            s.push_str(&String::from_utf8_lossy(&o.stderr));
            (o.status.success(), s)
        }
        Err(e) => (false, e.to_string()),
    }
}

/// Runs a PowerShell script (Windows PowerShell, no profile, no prompts).
pub fn powershell(script: &str) -> (bool, String) {
    if !cfg!(windows) {
        return (false, "PowerShell runs on Windows only.".into());
    }
    run_quiet(
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ],
    )
}

/// The processes running now.
pub fn processes() -> Vec<Proc> {
    #[cfg(windows)]
    {
        win::processes()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// The running descendants of `root` in `procs` (children, their children…), `root` excluded.
pub fn descendants(root: u32, procs: &[Proc]) -> Vec<u32> {
    let mut set = vec![root];
    let mut i = 0;
    while i < set.len() {
        let p = set[i];
        for q in procs {
            if q.parent == p && q.pid != 0 && !set.contains(&q.pid) {
                set.push(q.pid);
            }
        }
        i += 1;
    }
    set.remove(0);
    set
}

/// A program started through the shell; its handle is closed when this is dropped.
pub struct Started {
    #[cfg(windows)]
    handle: isize,
    pub pid: u32,
}

impl Started {
    /// Waits for the program itself to end, up to `limit`; true when it ended.
    pub fn wait(&self, limit: Duration) -> bool {
        #[cfg(windows)]
        {
            win::wait(self.handle, limit)
        }
        #[cfg(not(windows))]
        {
            let _ = limit;
            true
        }
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        #[cfg(windows)]
        win::close(self.handle);
    }
}

/// Starts `file` with `params` through the shell, as Explorer would: the program's own request for
/// administrator rights is shown. `Err` with the reason when it did not start.
pub fn shell_start(file: &str, params: &str) -> Result<Started, String> {
    #[cfg(windows)]
    {
        win::shell_start(file, params)
    }
    #[cfg(not(windows))]
    {
        let _ = (file, params);
        Err("Programs are started on Windows only.".into())
    }
}

/// Asks Windows to delete a file or a folder (its content first) at the next restart.
pub fn delete_at_restart(p: &Path) -> bool {
    #[cfg(windows)]
    {
        win::delete_at_restart(p)
    }
    #[cfg(not(windows))]
    {
        let _ = p;
        false
    }
}

/// The path is on a removable drive (a USB stick, a card): never scanned.
pub fn on_removable_drive(p: &str) -> bool {
    #[cfg(windows)]
    {
        win::on_removable_drive(p)
    }
    #[cfg(not(windows))]
    {
        let _ = p;
        false
    }
}

/// A package's indirect string (`@{Package?ms-resource://…}`) in the user's language.
pub fn load_indirect_string(source: &str) -> Option<String> {
    #[cfg(windows)]
    {
        win::load_indirect_string(source)
    }
    #[cfg(not(windows))]
    {
        let _ = source;
        None
    }
}

#[cfg(windows)]
mod win {
    use super::{Proc, Started};
    use std::path::Path;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{GetProcessId, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHLoadIndirectString,
        ShellExecuteExW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn processes() -> Vec<Proc> {
        let mut out = Vec::new();
        // SAFETY: the snapshot handle is checked and closed; the entry is sized as the API asks.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return out;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut e) != 0 {
                loop {
                    let len = e
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(e.szExeFile.len());
                    out.push(Proc {
                        pid: e.th32ProcessID,
                        parent: e.th32ParentProcessID,
                        name: String::from_utf16_lossy(&e.szExeFile[..len]),
                    });
                    if Process32NextW(snap, &mut e) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
        out
    }

    pub fn shell_start(file: &str, params: &str) -> Result<Started, String> {
        let f = wide(file);
        let p = wide(params);
        let verb = wide("open");
        // SAFETY: every pointer outlives the call; the structure is zeroed and sized.
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
            info.lpVerb = verb.as_ptr();
            info.lpFile = f.as_ptr();
            info.lpParameters = if params.is_empty() {
                std::ptr::null()
            } else {
                p.as_ptr()
            };
            info.nShow = 1; // SW_SHOWNORMAL: the uninstaller's own window is the person's to answer
            if ShellExecuteExW(&mut info) == 0 || info.hProcess.is_null() {
                return Err(format!(
                    "Windows could not start {file}: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let handle = info.hProcess as isize;
            Ok(Started {
                handle,
                pid: GetProcessId(info.hProcess),
            })
        }
    }

    pub fn wait(handle: isize, limit: Duration) -> bool {
        let ms = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: the handle is the open process handle of `Started`.
        unsafe { WaitForSingleObject(handle as _, ms) == 0 }
    }

    pub fn close(handle: isize) {
        // SAFETY: closed once, by `Started`'s drop.
        unsafe {
            CloseHandle(handle as _);
        }
    }

    pub fn delete_at_restart(p: &Path) -> bool {
        let mut ok = true;
        let Ok(md) = std::fs::symlink_metadata(p) else {
            return false;
        };
        if crate::clean::is_link(&md) {
            return false;
        }
        if md.is_dir() {
            let Ok(rd) = std::fs::read_dir(p) else {
                return false;
            };
            for entry in rd {
                ok &= entry.is_ok_and(|e| delete_at_restart(&e.path()));
            }
        }
        let w = wide(&p.to_string_lossy());
        // SAFETY: a null new name with DELAY_UNTIL_REBOOT queues the deletion.
        ok & (unsafe { MoveFileExW(w.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) }
            != 0)
    }

    pub fn on_removable_drive(p: &str) -> bool {
        let n = p.trim().trim_matches('"');
        let b = n.as_bytes();
        if b.len() < 2 || b[1] != b':' {
            return false;
        }
        let root = wide(&format!("{}\\", &n[..2]));
        // SAFETY: a nul-terminated root path. DRIVE_REMOVABLE is 2.
        unsafe { GetDriveTypeW(root.as_ptr()) == 2 }
    }

    pub fn load_indirect_string(source: &str) -> Option<String> {
        let src = wide(source);
        let mut buf = vec![0u16; 512];
        // SAFETY: the buffer's length is passed; the reserved pointer is null.
        let hr = unsafe {
            SHLoadIndirectString(
                src.as_ptr(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                std::ptr::null(),
            )
        };
        if hr != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let s = String::from_utf16_lossy(&buf[..len]);
        (!s.trim().is_empty()).then_some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descendants_follow_every_generation() {
        let procs = vec![
            Proc::new(10, 1, "setup.exe"),
            Proc::new(11, 10, "setup.tmp"),
            Proc::new(12, 11, "msiexec.exe"),
            Proc::new(13, 1, "other.exe"),
        ];
        assert_eq!(descendants(10, &procs), [11, 12]);
        assert!(descendants(13, &procs).is_empty());
    }
}

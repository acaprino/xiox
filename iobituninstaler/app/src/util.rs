//! Paths, Windows helpers and the never-delete rules shared by scan, clean and monitor.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::os::windows::process::CommandExt;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

/// Folder where the app keeps logs, backups and history.
pub fn data_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("Sgombro")
}

pub fn ensure_dir(p: &Path) {
    let _ = std::fs::create_dir_all(p);
}

/// Lower-case, backslashes, no trailing backslash, no quotes.
pub fn norm(p: &str) -> String {
    let mut s = p.trim().trim_matches('"').replace('/', "\\").to_lowercase();
    while s.ends_with('\\') && s.len() > 3 {
        s.pop();
    }
    s
}

/// `child` is `parent` itself or inside it, on a separator boundary.
/// Empty values never match (an empty prefix would match everything).
pub fn is_inside(child: &str, parent: &str) -> bool {
    let c = norm(child);
    let p = norm(parent);
    if p.len() < 4 || c.is_empty() {
        return false;
    }
    c == p || (c.starts_with(&p) && c.as_bytes().get(p.len()) == Some(&b'\\'))
}

/// Text (a command line, a value) mentions a path inside `dir`.
pub fn mentions_dir(text: &str, dir: &str) -> bool {
    let d = norm(dir);
    if d.len() < 4 {
        return false;
    }
    let t = text.to_lowercase().replace('/', "\\");
    let mut start = 0;
    while let Some(i) = t[start..].find(&d) {
        let end = start + i + d.len();
        match t.as_bytes().get(end) {
            None | Some(b'\\') | Some(b'"') | Some(b' ') | Some(b',') | Some(b';') => return true,
            _ => start = end,
        }
    }
    false
}

/// Folders that must never be removed as a whole.
pub fn protected_dirs() -> Vec<String> {
    let mut v = vec![];
    for k in [
        "SystemDrive", "SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432",
        "CommonProgramFiles", "CommonProgramFiles(x86)", "CommonProgramW6432", "ProgramData",
        "USERPROFILE", "APPDATA", "LOCALAPPDATA", "PUBLIC", "ALLUSERSPROFILE", "TEMP", "TMP",
    ] {
        let e = env(k);
        if !e.is_empty() {
            v.push(norm(&e));
        }
    }
    let up = env("USERPROFILE");
    let la = env("LOCALAPPDATA");
    let sr = env("SystemRoot");
    let pd = env("ProgramData");
    let ad = env("APPDATA");
    for p in [
        format!("{up}\\Desktop"), format!("{up}\\Documents"), format!("{up}\\Downloads"),
        format!("{up}\\AppData"), format!("{up}\\AppData\\LocalLow"), format!("{la}\\Programs"),
        format!("{la}\\Temp"), format!("{la}\\Microsoft"), format!("{la}\\Packages"),
        format!("{ad}\\Microsoft"), format!("{pd}\\Microsoft"), format!("{sr}\\System32"),
        format!("{sr}\\SysWOW64"), format!("{sr}\\Prefetch"), format!("{sr}\\System32\\Tasks"),
        format!("{ad}\\Microsoft\\Windows\\Start Menu\\Programs"),
        format!("{pd}\\Microsoft\\Windows\\Start Menu\\Programs"),
        format!("{ad}\\Microsoft\\Windows\\Start Menu\\Programs\\Startup"),
        format!("{pd}\\Microsoft\\Windows\\Start Menu\\Programs\\Startup"),
        "C:\\Users".into(), "C:\\Users\\Default".into(), "C:\\Users\\Public".into(),
        format!("{pd}\\Package Cache"), format!("{sr}\\Installer"),
    ] {
        v.push(norm(&p));
    }
    // every drive root
    for c in b'A'..=b'Z' {
        v.push(format!("{}:", c as char).to_lowercase());
        v.push(format!("{}:\\", c as char).to_lowercase());
    }
    v
}

pub fn is_protected_dir(p: &str) -> bool {
    let n = norm(p);
    if n.len() <= 3 {
        return true;
    }
    let sr = norm(&env("SystemRoot"));
    // anything inside Windows except Prefetch files / Tasks files is off limits as a folder
    if !sr.is_empty() && is_inside(&n, &sr) && !n.contains("\\prefetch\\") && !n.contains("\\tasks\\") {
        return true;
    }
    protected_dirs().iter().any(|d| *d == n)
}

/// Removable drives are never scanned (original: WMI "Removable Media", function 0x5786e8).
pub fn on_removable_drive(p: &str) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let n = norm(p);
    if n.len() < 2 || n.as_bytes()[1] != b':' {
        return false;
    }
    let root = format!("{}\\", &n[..2]);
    let w = wide(&root);
    // DRIVE_REMOVABLE = 2
    unsafe { GetDriveTypeW(w.as_ptr()) == 2 }
}

pub fn is_admin() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

/// Start `file` with `params` through the shell (handles UAC prompts of installers/uninstallers).
/// Returns the process handle, or None when it could not start.
pub fn shell_start(file: &str, params: &str, verb: &str, hidden: bool) -> Option<isize> {
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    let f = wide(file);
    let p = wide(params);
    let v = wide(verb);
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = v.as_ptr();
    info.lpFile = f.as_ptr();
    info.lpParameters = if params.is_empty() { std::ptr::null() } else { p.as_ptr() };
    info.nShow = if hidden { 0 } else { 1 };
    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok == 0 || info.hProcess.is_null() {
        None
    } else {
        Some(info.hProcess as isize)
    }
}

pub fn process_id(h: isize) -> u32 {
    unsafe { windows_sys::Win32::System::Threading::GetProcessId(h as _) }
}

/// Wait up to `ms` milliseconds; true when the process ended.
pub fn wait_process(h: isize, ms: u32) -> bool {
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    unsafe { WaitForSingleObject(h as _, ms) == 0 }
}

pub fn close_handle(h: isize) {
    unsafe {
        windows_sys::Win32::Foundation::CloseHandle(h as _);
    }
}

/// Relaunch this program elevated; true when the new copy started.
pub fn relaunch_elevated(args: &str) -> bool {
    let exe = std::env::current_exe().unwrap_or_default();
    match shell_start(&exe.to_string_lossy(), args, "runas", false) {
        Some(h) => {
            close_handle(h);
            true
        }
        None => false,
    }
}

/// Run a console tool without a window; returns (success, output).
pub fn run_quiet(program: &str, args: &[&str]) -> (bool, String) {
    match Command::new(program).args(args).creation_flags(CREATE_NO_WINDOW).output() {
        Ok(o) => {
            let mut s = String::from_utf8_lossy(&o.stdout).to_string();
            s.push_str(&String::from_utf8_lossy(&o.stderr));
            (o.status.success(), s)
        }
        Err(e) => (false, e.to_string()),
    }
}

/// Running processes: (pid, parent pid, exe name).
pub fn processes() -> Vec<(u32, u32, String)> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    let mut out = vec![];
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap as isize == -1 {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                let name = String::from_utf16_lossy(&e.szExeFile[..len]);
                out.push((e.th32ProcessID, e.th32ParentProcessID, name));
                if Process32NextW(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        windows_sys::Win32::Foundation::CloseHandle(snap);
    }
    out
}

/// All descendants of `root` that are still running.
pub fn descendants(root: u32) -> Vec<u32> {
    let procs = processes();
    let mut set = vec![root];
    let mut i = 0;
    while i < set.len() {
        let p = set[i];
        for (pid, ppid, _) in &procs {
            if *ppid == p && !set.contains(pid) && *pid != 0 {
                set.push(*pid);
            }
        }
        i += 1;
    }
    set.retain(|p| *p != root && procs.iter().any(|(pid, _, _)| pid == p));
    set
}

pub fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB", b / 1024.0 / 1024.0 / 1024.0)
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / 1024.0 / 1024.0)
    } else if b >= 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// Size of a file or folder tree (no reparse-point following).
pub fn tree_size(p: &Path) -> (u64, u64) {
    let mut size = 0u64;
    let mut count = 0u64;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(md) = std::fs::symlink_metadata(&d) else { continue };
        if md.is_file() {
            size += md.len();
            count += 1;
        } else if md.is_dir() && !is_reparse(&md) {
            if let Ok(rd) = std::fs::read_dir(&d) {
                for e in rd.flatten() {
                    stack.push(e.path());
                }
            }
        }
    }
    (size, count)
}

pub fn is_reparse(md: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    md.file_attributes() & 0x400 != 0
}

pub fn now_stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn file_stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// Split a command line into (program, arguments).
pub fn split_command(cmd: &str) -> (String, String) {
    let c = cmd.trim();
    if let Some(rest) = c.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (rest[..end].to_string(), rest[end + 1..].trim().to_string());
        }
    }
    let low = c.to_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".com"] {
        if let Some(i) = low.find(ext) {
            let end = i + ext.len();
            return (c[..end].to_string(), c[end..].trim().to_string());
        }
    }
    match c.split_once(' ') {
        Some((a, b)) => (a.to_string(), b.trim().to_string()),
        None => (c.to_string(), String::new()),
    }
}

/// Folder of a path found in a registry value like `"C:\x\app.exe",0` or `C:\x\unins.exe /S`.
pub fn folder_of_command(v: &str) -> Option<String> {
    let (prog, _) = split_command(v);
    let prog = prog.split(',').next().unwrap_or("").trim().trim_matches('"').to_string();
    if prog.is_empty() || !prog.contains('\\') {
        return None;
    }
    let low = prog.to_lowercase();
    if low.ends_with("msiexec.exe") || low.ends_with("rundll32.exe") || low.contains("\\system32\\") || low.contains("\\syswow64\\") {
        return None;
    }
    Path::new(&prog).parent().map(|p| p.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inside_boundary() {
        assert!(is_inside("C:\\Apps\\Foo\\x.exe", "c:\\apps\\foo"));
        assert!(!is_inside("C:\\Apps\\Foo2\\x.exe", "c:\\apps\\foo"));
        assert!(!is_inside("C:\\Apps", ""));
        assert!(mentions_dir("\"C:\\Apps\\Foo\\a.exe\" /x", "C:\\Apps\\Foo"));
        assert!(!mentions_dir("C:\\Apps\\Foobar\\a.exe", "C:\\Apps\\Foo"));
    }
    #[test]
    fn split() {
        assert_eq!(split_command("\"C:\\a b\\u.exe\" /S").0, "C:\\a b\\u.exe");
        assert_eq!(split_command("C:\\a b\\u.exe /S").1, "/S");
        assert_eq!(folder_of_command("\"C:\\x\\app.exe\",0").unwrap(), "C:\\x");
        assert!(folder_of_command("MsiExec.exe /X{1}").is_none());
    }
}

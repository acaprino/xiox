//! Small helpers around Windows: admin rights, accounts, memory, recycle bin.

use std::path::Path;

pub fn is_admin() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

/// Account of the process (e.g. the administrator that approved the UAC prompt).
fn process_user() -> Option<String> {
    use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;
    let mut buf = [0u16; 257];
    let mut len = buf.len() as u32;
    if unsafe { GetUserNameW(buf.as_mut_ptr(), &mut len) } == 0 || len == 0 {
        return None;
    }
    // `len` counts the terminating NUL.
    Some(String::from_utf16_lossy(&buf[..(len as usize - 1).min(buf.len())]))
}

/// Account that opened the interactive session (the person at the keyboard).
fn session_user() -> Option<String> {
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
    };
    let mut p: *mut u16 = std::ptr::null_mut();
    let mut bytes = 0u32;
    let ok = unsafe { WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSUserName, &mut p, &mut bytes) };
    if ok == 0 || p.is_null() {
        return None;
    }
    let name = unsafe {
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    };
    unsafe { WTSFreeMemory(p.cast()) };
    Some(name)
}

/// Only a positive SID match permits reading saved confirmations. Display names alone
/// cannot distinguish a local account from a domain account with the same name.
pub fn profile_mismatch() -> Option<(String, String)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
    static MISMATCH: std::sync::OnceLock<Option<(String, String)>> = std::sync::OnceLock::new();
    MISMATCH.get_or_init(|| {
        let mut pid = 0;
        // SAFETY: the shell owns this window. The output slot is valid for this call.
        unsafe { GetWindowThreadProcessId(GetShellWindow(), &mut pid) };
        let same = (pid != 0).then(|| crate::rules::same_user(pid)).flatten();
        account_warning(same, process_user(), session_user())
    }).clone()
}

fn account_warning(same: Option<bool>, process: Option<String>, session: Option<String>) -> Option<(String, String)> {
    if same == Some(true) {
        return None;
    }
    let current = process.unwrap_or_else(|| "current account".into());
    let other = session.filter(|name| same == Some(false) && !name.is_empty() && !name.eq_ignore_ascii_case(&current));
    Some((current, other.unwrap_or_default()))
}

pub struct Memory {
    pub total: u64,
    pub available: u64,
}

pub fn memory() -> Memory {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    unsafe { GlobalMemoryStatusEx(&mut m) };
    Memory { total: m.ullTotalPhys, available: m.ullAvailPhys }
}

/// (bytes, items) in the recycle bin of every drive.
pub fn recycle_bin_info() -> (u64, u64) {
    use windows_sys::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};
    let mut info: SHQUERYRBINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHQUERYRBINFO>() as u32;
    let hr = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
    if hr == 0 {
        (info.i64Size.max(0) as u64, info.i64NumItems.max(0) as u64)
    } else {
        (0, 0)
    }
}

pub fn empty_recycle_bin() -> bool {
    // SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND
    let hr = unsafe {
        windows_sys::Win32::UI::Shell::SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), 0x1 | 0x2 | 0x4)
    };
    hr == 0
}

/// Replaces %VAR% with the environment variable's value.
pub fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find('%') {
        out.push_str(&rest[..a]);
        let after = &rest[a + 1..];
        if let Some(b) = after.find('%') {
            let name = &after[..b];
            match std::env::var(name) {
                Ok(v) if !name.is_empty() => out.push_str(&v),
                _ => {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                }
            }
            rest = &after[b + 1..];
        } else {
            out.push('%');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

pub fn windir() -> String {
    std::env::var("WINDIR").or_else(|_| std::env::var("SystemRoot")).unwrap_or_else(|_| "C:\\Windows".into())
}

pub fn env_or(name: &str, fallback: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| fallback.to_string())
}

pub use xiox_model::fmt_size;

/// Folder where the app keeps its backups (Documents\Xiox).
pub fn data_dir() -> std::path::PathBuf {
    let base = std::env::var("USERPROFILE").map(|p| Path::new(&p).join("Documents")).unwrap_or_else(|_| ".".into());
    data_dir_in(&base)
}

/// [`data_dir`] under the given Documents folder.
pub fn data_dir_in(documents: &Path) -> std::path::PathBuf {
    let d = documents.join(xiox_model::APP_DIR);
    let _ = std::fs::create_dir_all(&d);
    d
}

/// A count for the user, grouped with commas (en-US): `18204` is `18,204`. Sizes keep their own
/// format ([`fmt_size`]). Every file / item / issue count that reaches a view goes through this.
pub fn fmt_count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `1 item`, `0 items`, `18,204 items`: the count (grouped, see [`fmt_count`]) and the word that
/// agrees with it. Any unsigned count type works.
pub fn plural<N: TryInto<u64>>(n: N, one: &str, many: &str) -> String {
    let n = n.try_into().unwrap_or(u64::MAX);
    format!("{} {}", fmt_count(n), if n == 1 { one } else { many })
}

/// Local date and time as "AAAAMMGG_HHMMSS" (from the system clock, UTC offset ignored).
pub fn stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = secs / 86400;
    let rem = secs % 86400;
    let (y, m, d) = civil(days as i64);
    format!("{:04}{:02}{:02}_{:02}{:02}{:02}", y, m, d, rem / 3600, (rem / 60) % 60, rem % 60)
}

fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The installer alone provides a protected profiles directory. The window writes settings
/// as administrator. The unelevated sentinel reads its account's settings and writes only state.
pub fn configure_profile() -> Result<(), String> {
    use xiox_rules::updater::check_admin_only;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("Missing application directory")?;
    let profiles = dir.join("profiles");
    if !profiles.try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    check_admin_only(dir)?;
    check_admin_only(&profiles)?;
    let sid = crate::rules::user_sid();
    let local = crate::sysclean::local_app_data_dir().ok_or("Missing local profile")?;
    let profile = account_paths(&profiles, sid, &local)?;
    let prefs = &profile.preferences;
    if is_admin() {
        match std::fs::create_dir(prefs) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => check_admin_only(prefs)?,
            Err(e) => return Err(e.to_string()),
        }
        let icacls = crate::sysclean::system32_dir().ok_or("System32 not found")?.join("icacls.exe");
        run_tool(std::process::Command::new(&icacls).arg(prefs).args([
            "/setowner", "*S-1-5-32-544", "/L", "/Q",
        ]), 15)?;
        run_tool(std::process::Command::new(icacls).arg(prefs).args([
            "/inheritance:r", "/grant:r", &format!("*{sid}:(OI)(CI)RX"),
            "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "/Q",
        ]), 15)?;
    }
    check_admin_only(prefs)?;
    xiox_app::prefs::set_installed_profile(profile)
}

fn account_paths(profiles: &Path, sid: &str, local: &Path) -> Result<xiox_app::prefs::InstalledProfile, String> {
    if !sid.starts_with("S-1-") || !sid[4..].bytes().all(|b| b.is_ascii_digit() || b == b'-') || sid.len() == 4 {
        return Err("Cannot identify the Windows account".into());
    }
    Ok(xiox_app::prefs::InstalledProfile {
        preferences: profiles.join(sid),
        tray_state: local.join(xiox_model::APP_DIR),
    })
}

/// A protected installation may keep a small local diagnostic. Panic messages can contain
/// file names, commands or session data, so only the source position and version are logged.
pub fn install_panic_log() {
    use std::sync::Mutex;
    let previous = std::panic::take_hook();
    let writing = Mutex::new(());
    std::panic::set_hook(Box::new(move |info| {
        if let (Ok(_guard), Some(loc)) = (writing.try_lock(), info.location()) {
            let source = std::path::Path::new(loc.file()).file_name().and_then(|n| n.to_str()).unwrap_or("unknown");
            let line = format!("{} UTC Xiox {} panic {source}:{}:{}\n", stamp(), env!("CARGO_PKG_VERSION"), loc.line(), loc.column());
            let _ = record_panic(&line);
        }
        previous(info);
    }));
}

fn record_panic(line: &str) -> Option<()> {
    use xiox_rules::updater::check_admin_only;
    let dir = &xiox_app::prefs::installed_profile()?.preferences;
    check_admin_only(dir).ok()?;
    let log = dir.join("xiox.log");
    if log.try_exists().ok()? {
        check_admin_only(&log).ok()?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).read(true).open(log).ok()?;
    xiox_rules::updater::check_admin_only_file(&file).ok()?;
    append_diagnostic(&mut file, line).ok()
}

fn append_diagnostic(file: &mut std::fs::File, line: &str) -> std::io::Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    if file.seek(SeekFrom::End(0))?.saturating_add(line.len() as u64) > 64 * 1024 {
        file.set_len(0)?;
        file.rewind()?;
    }
    file.write_all(line.as_bytes())
}

pub(crate) fn cleanup_status(report: &xiox_model::CleanReport) -> String {
    let freed = format!("{} freed", fmt_size(report.freed_bytes));
    if report.recycled_bytes == 0 {
        return freed;
    }
    let recycled = format!("{} sent to the Recycle Bin", fmt_size(report.recycled_bytes));
    if report.freed_bytes == 0 { recycled } else { format!("{freed} · {recycled}") }
}

pub(crate) fn run_tool(cmd: &mut std::process::Command, seconds: u64) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    cmd.stdin(std::process::Stdio::null()).creation_flags(0x0800_0000);
    let limits = xiox_mukade::Limits {
        timeout: std::time::Duration::from_secs(seconds),
        max_stdout: 4 * 1024 * 1024,
    };
    let out = xiox_mukade::run_bounded(cmd, limits).map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let detail = [out.stderr, out.stdout].iter()
        .map(|bytes| command_text(bytes))
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| out.status.to_string());
    Err(detail.chars().take(2048).collect())
}

fn command_text(bytes: &[u8]) -> String {
    // wsl.exe can emit UTF-16LE even without a byte order mark.
    let pairs = bytes.as_chunks::<2>().0;
    let text = if bytes.starts_with(&[0xff, 0xfe]) || pairs.iter().any(|pair| pair[1] == 0) {
        let wide: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
        String::from_utf16_lossy(&wide)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.trim_start_matches('\u{feff}').trim_matches(['\0', '\r', '\n', ' ', '\t']).to_string()
}

#[cfg(test)]
#[test]
fn command_errors_accept_utf8_and_windows_wide_text() {
    let line = "Errore: unità bloccata\r\n";
    for text in [line.to_string(), format!("\u{feff}{line}")] {
        let bytes: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(command_text(&bytes), line.trim());
    }
    assert_eq!(command_text(line.as_bytes()), line.trim());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_accounts_never_share_confirmations_or_tray_state() {
        let profiles = Path::new(r"C:\Program Files\Xiox\profiles");
        let local = Path::new(r"C:\Users\one\AppData\Local");
        let first = account_paths(profiles, "S-1-5-21-1", local).unwrap();
        let other = account_paths(profiles, "S-1-5-21-2", Path::new(r"C:\Users\two\AppData\Local")).unwrap();
        assert_ne!(first.preferences, other.preferences);
        assert!(first.preferences.starts_with(profiles));
        assert_ne!(first.tray_state, other.tray_state);
        assert!(first.tray_state.starts_with(local));
        assert!(account_paths(profiles, "", local).is_err());
        assert!(account_paths(profiles, r"S-1-5\..", local).is_err());
    }

    #[test]
    fn diagnostic_limit_keeps_the_latest_event() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.log");
        let mut file = std::fs::OpenOptions::new().create_new(true).write(true).open(&path).unwrap();
        file.set_len(64 * 1024).unwrap();
        append_diagnostic(&mut file, "new event\n").unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "new event\n");
    }

    /// I backup stanno in `Documents\Xiox`, che si crea al primo uso.
    #[test]
    fn backups_folder_is_xiox_under_documents_and_is_created() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(data_dir_in(t.path()), t.path().join("Xiox"));
        assert!(t.path().join("Xiox").is_dir());
    }

    #[test]
    fn counts_are_grouped_and_agree_with_their_word() {
        assert_eq!(fmt_count(0), "0");
        assert_eq!(fmt_count(999), "999");
        assert_eq!(fmt_count(1_000), "1,000");
        assert_eq!(fmt_count(18_204), "18,204");
        assert_eq!(fmt_count(1_234_567), "1,234,567");
        assert_eq!(plural(0usize, "item", "items"), "0 items");
        assert_eq!(plural(1u64, "item", "items"), "1 item");
        assert_eq!(plural(2u32, "item", "items"), "2 items");
        assert_eq!(plural(18_204usize, "file", "files"), "18,204 files");
    }

    #[test]
    fn only_a_verified_session_sid_can_reuse_confirmations() {
        let accounts = |same| account_warning(same, Some("Alfio".into()), Some("alfio".into()));
        assert!(accounts(Some(true)).is_none());
        assert!(accounts(Some(false)).is_some());
        assert!(accounts(None).is_some());
        assert!(account_warning(None, None, None).is_some());
    }
}

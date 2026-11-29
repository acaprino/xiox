//! The tray program beside this one (`xiox-sentinel`): started so its icon stays when the window closes, asked through
//! an event it makes to bring the window forward, and configured through `pref.json`, which only this window writes.

use std::path::{Path, PathBuf};
use std::time::Duration;
use xiox_app::prefs::Store;
use xiox_app::tray::{self, AutoClean, SENTINEL_EXE, SentinelSettings};
use xiox_core::view::{AutoCleanView, AutoEntryView, SentinelView};

/// Why a run that may not deal with the sentinel refuses a change.
pub const NOT_HERE: &str = "The tray is not changed by this window.";

/// Only the window on the real profile deals with the sentinel: not the fixtures, not `--only-root`, and not one that
/// runs as another account (an administrator's, typed at the prompt), whose settings and tray are not this person's.
pub fn enabled(fake: bool, only_root: bool, other_account: bool) -> bool {
    !fake && !only_root && !other_account
}

fn auto_view(chosen: &AutoClean) -> AutoCleanView {
    let entries = xiox_core::autoclean::eligible()
        .into_iter()
        .map(|e| AutoEntryView { chosen: chosen.entries.contains(&e.key), key: e.key, label: e.label, group: e.group })
        .collect();
    AutoCleanView { enabled: chosen.enabled, every_days: chosen.every_days, entries }
}

/// Whether to start a sentinel now: none runs, and either the tray is on, or the switches just changed and one must
/// still take back its start at sign-in (it does so and ends at once).
fn starts(in_tray: bool, running: bool, changed: bool) -> bool {
    !running && (in_tray || changed)
}

/// The window's side of the sentinel; without a folder it does nothing.
#[derive(Clone, Debug)]
pub struct Sentinel {
    dir: Option<PathBuf>,
}

impl Sentinel {
    pub fn new(enabled: bool) -> Sentinel {
        let dir = enabled.then(|| std::env::current_exe().ok()?.parent().map(Path::to_path_buf)).flatten();
        Sentinel { dir }
    }

    pub fn view(&self) -> SentinelView {
        let (settings, alerts) = match &self.dir {
            Some(dir) => (tray::load(&Store::beside_exe()), tray::recent_alerts(dir)),
            None => (SentinelSettings::default(), Vec::new()),
        };
        SentinelView {
            available: self.dir.is_some(),
            in_tray: settings.in_tray,
            start_with_windows: settings.start_with_windows,
            watch: settings.watch,
            alerts,
            auto: if self.dir.is_some() { auto_view(&tray::load_autoclean(&Store::beside_exe())) } else { AutoCleanView::default() },
        }
    }

    /// Keeps the automatic cleaning chosen; entries that may not be cleaned automatically are left out.
    pub fn set_auto(&self, mut chosen: AutoClean) -> Result<SentinelView, String> {
        if self.dir.is_none() {
            return Err(NOT_HERE.to_string());
        }
        let eligible = xiox_core::autoclean::eligible();
        chosen.entries.retain(|key| eligible.iter().any(|e| &e.key == key));
        chosen.every_days = chosen.every_days.clamp(1, 30);
        tray::save_autoclean(&Store::beside_exe(), &chosen)?;
        self.start(true);
        Ok(self.view())
    }

    /// Keeps the choice and starts the sentinel when it now has to run (it reads the choice itself, and ends or
    /// changes its start at sign-in within seconds).
    pub fn set(&self, settings: SentinelSettings) -> Result<SentinelView, String> {
        if self.dir.is_none() {
            return Err(NOT_HERE.to_string());
        }
        tray::save(&Store::beside_exe(), settings)?;
        self.start(true);
        Ok(self.view())
    }

    /// Starts the sentinel if the tray is on, its program is beside this one and none of this folder runs.
    pub fn ensure_running(&self) {
        self.start(false);
    }

    fn start(&self, changed: bool) {
        let Some(dir) = &self.dir else { return };
        let exe = dir.join(SENTINEL_EXE);
        if exe.is_file() && starts(tray::load(&Store::beside_exe()).in_tray, running(&tray::names(dir).mutex), changed) {
            start_unraised(&exe);
        }
    }

    /// Calls `raise_window` each time the sentinel asks for the window.
    pub fn listen(&self, raise_window: impl Fn() + Send + 'static) {
        let Some(dir) = &self.dir else { return };
        let name = tray::names(dir).raise;
        std::thread::spawn(move || {
            loop {
                if wait_for(&name) {
                    raise_window();
                } else {
                    // The sentinel makes the event: until it runs there is nothing to wait for.
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
        });
    }
}

/// `explorer.exe` of the Windows folder, by its full path: a bare name is looked for beside this program first, in a
/// folder its user can write, and would run raised.
#[cfg(windows)]
fn explorer() -> Option<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut buffer = [0u16; 260];
    // SAFETY: the buffer is given with its length.
    let len = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    (len > 0 && len < buffer.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..len])).join("explorer.exe"))
}

/// Explorer starts it with the person's own rights: a child of this raised window would inherit them.
#[cfg(windows)]
fn start_unraised(exe: &Path) {
    use std::os::windows::process::CommandExt;
    if let Some(explorer) = explorer() {
        // Always quoted: Explorer splits an unquoted path at a comma.
        let _ = std::process::Command::new(explorer).raw_arg(format!("\"{}\"", exe.display())).spawn();
    }
}

#[cfg(not(windows))]
fn start_unraised(_exe: &Path) {}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// A mutex of this name exists: the sentinel runs.
#[cfg(windows)]
fn running(mutex: &str) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    let name = wide(mutex);
    // SAFETY: a nul-terminated string; the handle, if any, is closed at once.
    unsafe {
        let handle = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
        if handle.is_null() {
            return false;
        }
        CloseHandle(handle);
    }
    true
}

/// Waits until the event of this name is set; `false` at once when there is no such event.
#[cfg(windows)]
fn wait_for(event: &str) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{INFINITE, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject};
    let name = wide(event);
    // SAFETY: a nul-terminated string; the handle is closed after the wait.
    unsafe {
        let handle = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
        if handle.is_null() {
            return false;
        }
        let signalled = WaitForSingleObject(handle, INFINITE) == WAIT_OBJECT_0;
        CloseHandle(handle);
        signalled
    }
}

#[cfg(not(windows))]
fn running(_mutex: &str) -> bool {
    false
}

#[cfg(not(windows))]
fn wait_for(_event: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_real_window_of_this_person_deals_with_the_sentinel() {
        assert!(enabled(false, false, false));
        assert!(!enabled(true, false, false));
        assert!(!enabled(false, true, false));
        assert!(!enabled(false, false, true));
    }

    #[test]
    fn a_change_starts_a_sentinel_to_take_back_its_start_at_sign_in() {
        assert!(starts(true, false, false));
        assert!(starts(false, false, true), "the tray switched off with no sentinel running");
        assert!(!starts(false, false, false));
        assert!(!starts(true, true, true));
    }

    #[cfg(windows)]
    #[test]
    fn explorer_is_named_by_its_full_path_in_the_windows_folder() {
        let explorer = explorer().unwrap();
        assert!(explorer.is_absolute() && explorer.is_file(), "{}", explorer.display());
        assert_eq!(explorer.file_name().unwrap(), "explorer.exe");
        assert_ne!(explorer.parent(), std::env::current_exe().unwrap().parent());
    }

    #[test]
    fn a_window_that_may_not_changes_nothing_and_shows_no_switches() {
        let sentinel = Sentinel::new(false);
        assert!(!sentinel.view().available);
        assert_eq!(sentinel.set(SentinelSettings::default()), Err(NOT_HERE.to_string()));
        sentinel.ensure_running();
        sentinel.listen(|| panic!("nothing to listen to"));
    }
}

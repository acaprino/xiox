//! The tray program beside this one (`xiox-sentinel`): started so its icon stays when the window closes, asked through
//! an event it makes to bring the window forward, and configured through `pref.json`, which only this window writes.

use std::path::{Path, PathBuf};
use std::time::Duration;
use xiox_app::prefs::Store;
use xiox_app::tray::{self, SENTINEL_EXE, SentinelSettings};
use xiox_core::view::SentinelView;

/// Why a run that may not deal with the sentinel refuses a change.
pub const NOT_HERE: &str = "The tray is not changed by this window.";

/// Only the window on the real profile deals with the sentinel: not the fixtures, not `--only-root`.
pub fn enabled(fake: bool, only_root: bool) -> bool {
    !fake && !only_root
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
        let settings = if self.dir.is_some() { tray::load(&Store::beside_exe()) } else { SentinelSettings::default() };
        SentinelView { available: self.dir.is_some(), in_tray: settings.in_tray, start_with_windows: settings.start_with_windows }
    }

    /// Keeps the choice and starts the sentinel when it now has to run (it reads the choice itself, and ends or
    /// changes its start at sign-in within seconds).
    pub fn set(&self, settings: SentinelSettings) -> Result<SentinelView, String> {
        if self.dir.is_none() {
            return Err(NOT_HERE.to_string());
        }
        tray::save(&Store::beside_exe(), settings)?;
        self.ensure_running();
        Ok(self.view())
    }

    /// Starts the sentinel if the tray is on, its program is beside this one and none of this folder runs.
    pub fn ensure_running(&self) {
        let Some(dir) = &self.dir else { return };
        let exe = dir.join(SENTINEL_EXE);
        if !tray::load(&Store::beside_exe()).in_tray || !exe.is_file() || running(&tray::names(dir).mutex) {
            return;
        }
        // Explorer starts it with the person's own rights: a child of this raised window would inherit them.
        let _ = std::process::Command::new("explorer.exe").arg(exe).spawn();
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
    fn only_the_real_window_deals_with_the_sentinel() {
        assert!(enabled(false, false));
        assert!(!enabled(true, false));
        assert!(!enabled(false, true));
        assert!(!enabled(true, true));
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

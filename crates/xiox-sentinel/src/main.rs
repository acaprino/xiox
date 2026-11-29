#![cfg_attr(windows, windows_subsystem = "windows")]
//! Xiox in the notification area, beside `xiox-ui.exe`: its icon opens the window, and it can start at sign-in. It has
//! no window of its own and no administrator rights; the window starts it, or Windows does at sign-in.
//!
//! `xiox-sentinel` runs; `xiox-sentinel --quit` asks the one of this folder to end (the uninstaller).

#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    use xiox_app::prefs::Store;
    use xiox_app::tray::{load, names};

    let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(std::path::Path::to_path_buf)) else {
        return;
    };
    let names = names(&dir);
    if std::env::args().nth(1).as_deref() == Some("--quit") {
        win::quit_running(&names);
        return;
    }
    if !xiox_sentinel::may_run(win::raised(), win::uac_on()) {
        return;
    }
    let Some(_instance) = win::single_instance(&names.mutex) else {
        return;
    };
    let settings = load(&Store::beside_exe());
    if !settings.in_tray {
        win::apply_run_key(settings, &dir);
        return;
    }
    win::run(&dir, &names);
}

#[cfg(not(windows))]
fn main() {}

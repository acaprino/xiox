#![cfg_attr(windows, windows_subsystem = "windows")]
//! Xiox in the notification area, beside `xiox-ui.exe`: its icon opens the window, and it can start at sign-in. It has
//! no window of its own and no administrator rights; the window starts it, or Windows does at sign-in.
//!
//! `xiox-sentinel` runs; `xiox-sentinel --quit` asks the one of this folder to end (the uninstaller). `--discover` and
//! `--check <project>` are the watcher's jobs, run as its children.

#[cfg(windows)]
mod watch;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    use xiox_app::prefs::Store;
    use xiox_app::tray::{load, names};

    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|a| a.to_str()) {
        Some("--discover") => {
            if let Ok(text) = serde_json::to_string(&xiox_sentinel::jobs::discover()) {
                println!("{text}");
            }
            return;
        }
        Some("--check") => {
            let input = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
            let saved: Option<xiox_observer::Baseline> = serde_json::from_str(&input).unwrap_or_default();
            let outcome = args.get(1).and_then(|root| xiox_sentinel::jobs::check_project(std::path::Path::new(root), saved.as_ref()));
            match outcome.and_then(|o| serde_json::to_string(&o).ok()) {
                Some(text) => println!("{text}"),
                None => std::process::exit(1),
            }
            return;
        }
        _ => {}
    }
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

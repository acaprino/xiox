#![cfg_attr(windows, windows_subsystem = "windows")]
//! Xiox in the notification area, beside `xiox-ui.exe`: its icon opens the window, and it can start at sign-in. It has
//! no window of its own and no administrator rights; the window starts it, or Windows does at sign-in.
//!
//! `xiox-sentinel` runs; `xiox-sentinel --quit` asks the one of this folder to end (the uninstaller). `--discover` and
//! `--check <project>` are the watcher's jobs, and `--clean` the automatic cleaning, run as its children.

#[cfg(windows)]
mod record;
#[cfg(windows)]
mod watch;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    use xiox_app::prefs::Store;
    use xiox_app::tray::{load, names};

    if let Err(message) = xiox_core::sys::configure_profile() {
        eprintln!("xiox-sentinel: {message}");
        std::process::exit(1);
    }
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|a| a.to_str()) {
        Some("--discover") => {
            // Waits for its parent to close the input: by then it is in the parent's job, and so is what it starts.
            let _ = std::io::read_to_string(std::io::stdin());
            win::go_background();
            if let Ok(text) = serde_json::to_string(&xiox_sentinel::jobs::discover()) {
                println!("{text}");
            }
            return;
        }
        Some("--check") => {
            let input = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
            let saved: xiox_sentinel::state::Watched = serde_json::from_str(&input).unwrap_or_default();
            win::go_background();
            let outcome = args
                .get(1)
                .and_then(|root| xiox_sentinel::jobs::check_project(std::path::Path::new(root), saved.baseline.as_ref(), saved.trees));
            match outcome.and_then(|o| serde_json::to_string(&o).ok()) {
                Some(text) => println!("{text}"),
                None => std::process::exit(1),
            }
            return;
        }
        Some("--clean") => {
            let _ = std::io::read_to_string(std::io::stdin());
            win::go_background();
            let store = Store::beside_exe();
            let schedule = xiox_app::tray::load_autoclean(&store);
            let report = if schedule.enabled { xiox_core::autoclean::run(&store) } else { Default::default() };
            if let Ok(text) = serde_json::to_string(&report) {
                println!("{text}");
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

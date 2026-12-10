//! The recorder's thread: while «Record installations» is on (and the tray not paused) it keeps a snapshot of the
//! places programs install to, watches for installers, and after each installation saves what it created as a log that
//! Programs offers for removal. Each log is told to the person once.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use xiox_app::prefs::Store;
use xiox_app::tray::load;
use xiox_model::Alert;
use xiox_uninstall::monitor::{Monitor, POLL, save_log};
use xiox_uninstall::scan::Context;
use xiox_uninstall::{Places, registry, system};

/// How often the switch is read again.
const SETTINGS_EVERY: Duration = Duration::from_secs(10);

/// Starts the thread; `tell` gets the notice of each installation recorded.
pub fn start(paused: Arc<AtomicBool>, tell: impl Fn(Vec<Alert>) + Send + 'static) {
    std::thread::spawn(move || {
        // The snapshots read the disk: below everything the person is doing.
        crate::win::thread_background();
        let places = Places::from_env();
        let ctx = Context { reg: registry::system(), places: &places };
        let mut monitor: Option<Monitor> = None;
        let mut on = false;
        let mut read_at: Option<Instant> = None;
        loop {
            std::thread::sleep(POLL);
            if read_at.is_none_or(|at| at.elapsed() >= SETTINGS_EVERY) {
                on = load(&Store::beside_exe()).records_installs();
                read_at = Some(Instant::now());
            }
            let stopped = || paused.load(Ordering::SeqCst);
            if !on || stopped() {
                // Switched off or paused: the next start takes a snapshot of its own.
                monitor = None;
                continue;
            }
            let procs = system::processes();
            let Some(m) = monitor.as_mut() else {
                let first = Monitor::start(ctx, &procs, &stopped);
                // A snapshot cut short would make everything look new.
                monitor = (!stopped()).then_some(first);
                continue;
            };
            if let Some(log) = m.tick(ctx, &procs, Instant::now(), &stopped)
                && save_log(&places, &log).is_ok()
            {
                tell(vec![xiox_sentinel::installs::alert(&log, xiox_app::now_ms())]);
            }
        }
    });
}

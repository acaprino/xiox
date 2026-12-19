//! Process sampling stays responsive while the low-priority worker inventories the disk.
//! Each enabled period owns a fresh baseline. Pausing discards unfinished comparisons.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};
use xiox_app::prefs::Store;
use xiox_app::tray::load;
use xiox_model::Alert;
use xiox_uninstall::monitor::{Monitor, POLL, save_log};
use xiox_uninstall::scan::Context;
use xiox_uninstall::watch::{Event, Watch};
use xiox_uninstall::{Places, installer_info, registry, system};

const SETTINGS_EVERY: Duration = Duration::from_secs(2);

pub fn start(paused: Arc<AtomicBool>, tell: impl Fn(Vec<Alert>) + Send + Sync + 'static) {
    std::thread::spawn(move || {
        let store = Store::beside_exe();
        let enabled = || !paused.load(Ordering::SeqCst) && load(&store).records_installs();
        loop {
            if !enabled() {
                std::thread::sleep(SETTINGS_EVERY);
                continue;
            }
            let stopped = AtomicBool::new(false);
            let stop = || stopped.load(Ordering::Acquire) || paused.load(Ordering::SeqCst);
            let starts = AtomicU64::new(0);
            std::thread::scope(|scope| {
                let starts = &starts;
                let (tx, rx) = channel();
                let notify = &tell;
                scope.spawn(move || {
                    crate::win::thread_background();
                    let places = Places::from_env();
                    let ctx = Context {
                        reg: registry::system(),
                        places: &places,
                    };
                    let mut monitor = Monitor::start(ctx, &[], &stop);
                    while !stop() {
                        let previous = starts.load(Ordering::Acquire);
                        let (event, at) = match rx.recv_timeout(SETTINGS_EVERY) {
                            Ok(pair) => pair,
                            Err(RecvTimeoutError::Timeout) => (Event::Nothing, Instant::now()),
                            Err(RecvTimeoutError::Disconnected) => return,
                        };
                        // A periodic refresh must never absorb files of an installer that
                        // started while it was walking the disk. Its Began event is queued.
                        let idle = event == Event::Nothing;
                        let interrupted =
                            || stop() || (idle && starts.load(Ordering::Acquire) != previous);
                        if let Some(log) = monitor.observe(ctx, event, at, &interrupted)
                            && !stop()
                        {
                            let at_ms = xiox_app::now_ms();
                            let alert = match save_log(&places, &log) {
                                Ok(_) => xiox_sentinel::installs::alert(&log, at_ms),
                                Err(why) => Alert {
                                    at_ms,
                                    title: "Installation log could not be saved".into(),
                                    text: format!("{} · {why}", log.title()),
                                },
                            };
                            notify(vec![alert]);
                        }
                    }
                });
                let mut read_at = Instant::now();
                let mut watch = Watch::listening(&system::processes());
                while !stop() {
                    if read_at.elapsed() >= SETTINGS_EVERY {
                        if !enabled() {
                            break;
                        }
                        read_at = Instant::now();
                    }
                    let processes = system::processes();
                    if !processes.is_empty() {
                        let now = Instant::now();
                        let event = watch.tick_with(&processes, now, installer_info::installer);
                        if let Event::Began(label) = &event {
                            starts.fetch_add(1, Ordering::Release);
                            tell(vec![Alert {
                                at_ms: xiox_app::now_ms(),
                                title: "Recording installation".into(),
                                text: format!(
                                    "{label} started. Xiox is tracking changes for Recorded installs."
                                ),
                            }]);
                        }
                        if event != Event::Nothing && tx.send((event, now)).is_err() {
                            break;
                        }
                    }
                    std::thread::sleep(POLL);
                }
                stopped.store(true, Ordering::Release);
                drop(tx);
            });
        }
    });
}

//! When an installation starts and ends, told from the processes alone: a new process named like
//! an installer (`setup`, `install`) or an `msiexec` the person started begins one; it ends when
//! the installers have gone quiet. A child left open (such as the installed app) has a grace
//! period so it cannot hold the next installation in the same log indefinitely.
//!
//! [`Watch::tick`] is fed the processes regularly with the time of the reading, so
//! the whole state machine is tested on made-up readings.

use crate::system::Proc;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// The longest an installation is followed.
pub const LIMIT: Duration = Duration::from_secs(60 * 60);
/// How long the installer's processes must be gone before the installation counts as ended.
pub const SETTLE: Duration = Duration::from_secs(15);
/// An unidentified worker may still be writing after the launcher exits.
const CHILD_GRACE: Duration = Duration::from_secs(60);

/// Processes never taken for installers: the shell, the browsers, Windows' own servicing, the
/// uninstallers' temporary copies, and Xiox.
const NOT_INSTALLERS: &[&str] = &[
    "explorer.exe",
    "iexplore.exe",
    "opera.exe",
    "safari.exe",
    "chrome.exe",
    "firefox.exe",
    "microsoftedge.exe",
    "msedge.exe",
    "svchost.exe",
    "services.exe",
    "cmd.exe",
    "taskeng.exe",
    "consent.exe",
    "trustedinstaller.exe",
    "tiworker.exe",
    "setuphost.exe",
    "setupplatform.exe",
    "installagent.exe",
    "microsoftedgeupdate.exe",
    "onedrivesetup.exe",
    "msiexec.exe",
    "xiox.exe",
    "xiox-ui.exe",
    "xiox-sentinel.exe",
    "wsappx.exe",
];

/// The executable's name is an installer's.
pub fn is_installer(name: &str) -> bool {
    let n = name.to_lowercase();
    if NOT_INSTALLERS.contains(&n.as_str())
        || n.contains("uninstall")
        || n.starts_with("unins")
        || n.starts_with("au_")
    {
        return false;
    }
    n.contains("setup")
        || n.contains("instal")
        || n.contains("bootstrapper")
        || (n.starts_with("is-") && n.ends_with(".tmp"))
}

/// An installation begins with this new process: an installer, or an `msiexec` not started by
/// the service manager (Windows' own servicing runs it from there).
fn begins(p: &Proc, procs: &[Proc], metadata: &impl Fn(&Proc) -> bool) -> bool {
    if p.name.eq_ignore_ascii_case("msiexec.exe") {
        return !procs
            .iter()
            .any(|q| q.pid == p.parent && q.name.eq_ignore_ascii_case("services.exe"));
    }
    let name = p.name.to_ascii_lowercase();
    is_installer(&name)
        || (name.ends_with(".exe")
            && !NOT_INSTALLERS.contains(&name.as_str())
            && !name.starts_with("unins")
            && !name.contains("uninstall")
            && !name.starts_with("au_")
            && metadata(p))
}

fn installer_tree(procs: &[Proc], starters: &[&Proc]) -> HashSet<u32> {
    let mut tree = starters.iter().map(|p| p.pid).collect();
    extend_tree(&mut tree, procs);
    tree
}

fn extend_tree(tree: &mut HashSet<u32>, procs: &[Proc]) {
    loop {
        let before = tree.len();
        for p in procs {
            if tree.contains(&p.parent) {
                tree.insert(p.pid);
            }
        }
        if tree.len() == before {
            break;
        }
    }
}

/// What a reading changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Nothing,
    /// An installation began; the names of its installers.
    Began(String),
    /// It ended (or the hour ran out): its label and how long it took.
    Ended {
        label: String,
        took: Duration,
    },
}

enum Phase {
    Idle,
    Installing {
        tree: HashSet<u32>,
        installers: HashSet<u32>,
        label: String,
        since: Instant,
        quiet_since: Option<Instant>,
    },
}

pub struct Watch {
    known: HashSet<u32>,
    phase: Phase,
}

impl Watch {
    /// Starts from the processes running now: none of them begins an installation.
    pub fn new(procs: &[Proc]) -> Watch {
        Watch {
            known: procs.iter().map(|p| p.pid).collect(),
            phase: Phase::Idle,
        }
    }

    /// On enabling the tray, consider an already open setup on the first reading too.
    /// Avoid looking up version resources for every process on the computer at startup.
    pub fn listening(procs: &[Proc]) -> Watch {
        let mut watch = Self::new(procs);
        for p in procs {
            if begins(p, procs, &|_| false) {
                watch.known.remove(&p.pid);
            }
        }
        watch
    }

    /// The label of the installation being followed, if one is.
    pub fn installing(&self) -> Option<&str> {
        match &self.phase {
            Phase::Installing { label, .. } => Some(label),
            Phase::Idle => None,
        }
    }

    /// One reading of the processes, taken at `now`.
    pub fn tick(&mut self, procs: &[Proc], now: Instant) -> Event {
        self.tick_with(procs, now, |_| false)
    }

    /// The recorder can inspect the executable's version resource for unfamiliar names.
    pub fn tick_with(
        &mut self,
        procs: &[Proc],
        now: Instant,
        metadata: impl Fn(&Proc) -> bool,
    ) -> Event {
        let starters: Vec<&Proc> = procs
            .iter()
            .filter(|p| !self.known.contains(&p.pid) && begins(p, procs, &metadata))
            .collect();
        let event = match &mut self.phase {
            Phase::Idle => {
                if starters.is_empty() {
                    Event::Nothing
                } else {
                    let mut names: Vec<String> = starters.iter().map(|p| p.name.clone()).collect();
                    names.sort();
                    names.dedup();
                    let label = names.join(", ");
                    self.phase = Phase::Installing {
                        tree: installer_tree(procs, &starters),
                        installers: starters.iter().map(|p| p.pid).collect(),
                        label: label.clone(),
                        since: now,
                        quiet_since: None,
                    };
                    Event::Began(label)
                }
            }
            Phase::Installing {
                tree,
                installers,
                label,
                since,
                quiet_since,
            } => {
                installers.extend(starters.iter().map(|p| p.pid));
                tree.extend(installers.iter().copied());
                extend_tree(tree, procs);
                tree.retain(|pid| procs.iter().any(|p| p.pid == *pid));
                installers.retain(|pid| tree.contains(pid));
                let took = now.saturating_duration_since(*since);
                let settled = if installers.is_empty() {
                    let quiet = now.saturating_duration_since(*quiet_since.get_or_insert(now));
                    quiet >= if tree.is_empty() { SETTLE } else { CHILD_GRACE }
                } else {
                    *quiet_since = None;
                    false
                };
                if settled || took >= LIMIT {
                    let label = std::mem::take(label);
                    self.phase = Phase::Idle;
                    Event::Ended { label, took }
                } else {
                    Event::Nothing
                }
            }
        };
        self.known = procs.iter().map(|p| p.pid).collect();
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_names() {
        for (name, installer) in [
            ("vlc-3.0-win64-setup.exe", true),
            ("Install_Foo.exe", true),
            ("is-AB12C.tmp", true),
            ("unins000.exe", false),
            ("TrustedInstaller.exe", false),
            ("chrome.exe", false),
            ("notepad.exe", false),
            ("msiexec.exe", false),
        ] {
            assert_eq!(is_installer(name), installer, "{name}");
        }
    }

    fn procs(list: &[(u32, u32, &str)]) -> Vec<Proc> {
        list.iter()
            .map(|&(pid, parent, name)| Proc::new(pid, parent, name))
            .collect()
    }

    /// Readings every 2 seconds: (seconds, processes), and the events they bring.
    fn replay(readings: &[(u64, Vec<Proc>)]) -> Vec<(u64, Event)> {
        let t0 = Instant::now();
        let base = procs(&[
            (4, 0, "System"),
            (600, 4, "services.exe"),
            (900, 4, "explorer.exe"),
        ]);
        let mut w = Watch::new(&base);
        readings
            .iter()
            .map(|(s, p)| {
                let mut all = base.clone();
                all.extend(p.iter().cloned());
                (*s, w.tick(&all, t0 + Duration::from_secs(*s)))
            })
            .filter(|(_, e)| *e != Event::Nothing)
            .collect()
    }

    #[test]
    fn an_installer_and_its_children_make_one_installation() {
        let setup = (100, 900, "foo-setup.exe");
        let child = (101, 100, "foo-setup.tmp");
        let msi = (102, 101, "msiexec.exe");
        let events = replay(&[
            (0, vec![]),
            (2, procs(&[setup])),
            (4, procs(&[setup, child])),
            (6, procs(&[child, msi])),
            (8, procs(&[msi])),
            (20, procs(&[msi])),
            (23, procs(&[])),
            (39, procs(&[])),
        ]);
        assert_eq!(
            events,
            [
                (2, Event::Began("foo-setup.exe".into())),
                (
                    39,
                    Event::Ended {
                        label: "foo-setup.exe".into(),
                        took: Duration::from_secs(37)
                    }
                ),
            ]
        );
    }

    #[test]
    fn windows_servicing_and_ordinary_programs_begin_nothing() {
        let events = replay(&[
            (0, procs(&[(200, 600, "msiexec.exe")])),
            (
                2,
                procs(&[(200, 600, "msiexec.exe"), (201, 900, "notepad.exe")]),
            ),
            (4, procs(&[(202, 900, "unins000.exe")])),
        ]);
        assert!(events.is_empty(), "{events:?}");
    }

    #[test]
    fn an_msi_the_person_opened_is_an_installation() {
        let events = replay(&[(2, procs(&[(300, 900, "msiexec.exe")])), (4, procs(&[]))]);
        assert_eq!(events, [(2, Event::Began("msiexec.exe".into()))]);
    }

    #[test]
    fn renamed_installers_are_checked_once_and_uninstallers_are_ignored() {
        let mut w = Watch::new(&[]);
        let t = Instant::now();
        let running = procs(&[(30, 2, "editor-x64.exe"), (31, 2, "editor-uninstall.exe")]);
        assert_eq!(
            w.tick_with(&running, t, |_| true),
            Event::Began("editor-x64.exe".into())
        );
        assert_eq!(
            w.tick_with(&running, t, |_| panic!("already seen")),
            Event::Nothing
        );
    }

    #[test]
    fn an_interactive_msi_is_not_finished_while_its_window_is_open() {
        let msi = (300, 900, "msiexec.exe");
        let events = replay(&[
            (2, procs(&[msi])),
            (4, procs(&[msi])),
            (40, procs(&[msi])),
            (45, vec![]),
            (61, vec![]),
        ]);
        assert_eq!(events[1].0, 61);
    }

    #[test]
    fn listening_finds_an_open_setup_without_reading_all_the_other_executables() {
        let running = procs(&[(30, 2, "editor.exe"), (31, 2, "setup.exe")]);
        let mut w = Watch::listening(&running);
        assert_eq!(
            w.tick_with(&running, Instant::now(), |_| panic!("already running")),
            Event::Began("setup.exe".into())
        );
    }

    #[test]
    fn launching_the_installed_app_does_not_keep_the_log_open_for_an_hour() {
        let app = (101, 100, "editor.exe");
        let events = replay(&[
            (0, procs(&[(100, 900, "setup.exe"), app])),
            (2, procs(&[app])),
            (18, procs(&[app])),
            (62, procs(&[app])),
            (64, procs(&[app, (500, 900, "another-setup.exe")])),
        ]);
        assert_eq!(events[1].0, 62);
        assert_eq!(events[2].1, Event::Began("another-setup.exe".into()));
    }

    #[test]
    fn an_installation_ends_after_an_hour_at_most() {
        let hung = (100, 900, "setup.exe");
        let events = replay(&[
            (2, procs(&[hung])),
            (1800, procs(&[hung])),
            (3602, procs(&[hung])),
        ]);
        assert_eq!(
            events[1],
            (
                3602,
                Event::Ended {
                    label: "setup.exe".into(),
                    took: LIMIT
                }
            )
        );
    }
}

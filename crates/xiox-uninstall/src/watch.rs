//! When an installation starts and ends, told from the processes alone: a new process named like
//! an installer (`setup`, `install`) or an `msiexec` the person started begins one; it ends when
//! that process and every process it started have been gone for a while, or after an hour.
//!
//! [`Watch::tick`] is fed the processes every couple of seconds with the time of the reading, so
//! the whole state machine is tested on made-up readings.

use crate::system::Proc;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// The longest an installation is followed.
pub const LIMIT: Duration = Duration::from_secs(60 * 60);
/// How long the installer's processes must be gone before the installation counts as ended.
pub const SETTLE: Duration = Duration::from_secs(15);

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
    "appinstaller.exe",
    "wsappx.exe",
];

/// The executable's name is an installer's.
pub fn is_installer(name: &str) -> bool {
    let n = name.to_lowercase();
    if NOT_INSTALLERS.contains(&n.as_str()) || n.starts_with("unins") || n.starts_with("au_") {
        return false;
    }
    n.contains("setup") || n.contains("instal") || (n.starts_with("is-") && n.ends_with(".tmp"))
}

/// An installation begins with this new process: an installer, or an `msiexec` not started by
/// the service manager (Windows' own servicing runs it from there).
fn begins(p: &Proc, procs: &[Proc]) -> bool {
    if p.name.eq_ignore_ascii_case("msiexec.exe") {
        return !procs
            .iter()
            .any(|q| q.pid == p.parent && q.name.eq_ignore_ascii_case("services.exe"));
    }
    is_installer(&p.name)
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

    /// The label of the installation being followed, if one is.
    pub fn installing(&self) -> Option<&str> {
        match &self.phase {
            Phase::Installing { label, .. } => Some(label),
            Phase::Idle => None,
        }
    }

    /// One reading of the processes, taken at `now`.
    pub fn tick(&mut self, procs: &[Proc], now: Instant) -> Event {
        let fresh: Vec<&Proc> = procs
            .iter()
            .filter(|p| !self.known.contains(&p.pid))
            .collect();
        let event = match &mut self.phase {
            Phase::Idle => {
                let starters: Vec<&Proc> =
                    fresh.iter().copied().filter(|p| begins(p, procs)).collect();
                if starters.is_empty() {
                    Event::Nothing
                } else {
                    let mut names: Vec<String> = starters.iter().map(|p| p.name.clone()).collect();
                    names.sort();
                    names.dedup();
                    let label = names.join(", ");
                    self.phase = Phase::Installing {
                        tree: starters.iter().map(|p| p.pid).collect(),
                        label: label.clone(),
                        since: now,
                        quiet_since: None,
                    };
                    Event::Began(label)
                }
            }
            Phase::Installing {
                tree,
                label,
                since,
                quiet_since,
            } => {
                // The installer's children, their children, and any new installer, join the tree.
                loop {
                    let before = tree.len();
                    for p in procs {
                        if tree.contains(&p.parent)
                            || (!self.known.contains(&p.pid) && begins(p, procs))
                        {
                            tree.insert(p.pid);
                        }
                    }
                    if tree.len() == before {
                        break;
                    }
                }
                // The Windows Installer service lingers after every install: it does not count.
                let alive = procs
                    .iter()
                    .any(|p| tree.contains(&p.pid) && !p.name.eq_ignore_ascii_case("msiexec.exe"));
                let took = now.saturating_duration_since(*since);
                if alive {
                    *quiet_since = None;
                }
                let settled = !alive
                    && quiet_since.is_some_and(|q| now.saturating_duration_since(q) >= SETTLE);
                if !alive && quiet_since.is_none() {
                    *quiet_since = Some(now);
                }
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
            (25, procs(&[])),
        ]);
        assert_eq!(
            events,
            [
                (2, Event::Began("foo-setup.exe".into())),
                (
                    23,
                    Event::Ended {
                        label: "foo-setup.exe".into(),
                        took: Duration::from_secs(21)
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

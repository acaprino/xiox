//! Running a program's own removal and waiting for it: a desktop program's uninstaller (with the
//! copies of itself it starts and lets the first process end), or Windows' package manager for a
//! Store app; and whether the program is still there afterwards.

use crate::program::{Program, Source, key_still_there, uninstall_command};
use crate::registry::Registry;
use crate::system::{Proc, descendants, processes, shell_start};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// The longest a program's uninstaller is waited for.
pub const LIMIT: Duration = Duration::from_secs(60 * 60);
/// How long no uninstaller process may run before the uninstall counts as ended.
const SETTLE: Duration = Duration::from_secs(3);

/// A process an uninstaller started to finish its work: a child of the uninstaller, or a new
/// process named like an uninstaller's copy (`Au_.exe`, `Un_A.exe`, `unins000.exe`, a setup's
/// temporary `.tmp`).
pub fn is_helper(p: &Proc, before: &HashSet<u32>, root: u32, procs: &[Proc]) -> bool {
    if p.pid == root || descendants(root, procs).contains(&p.pid) {
        return true;
    }
    if before.contains(&p.pid) {
        return false;
    }
    let n = p.name.to_lowercase();
    n.starts_with("au_")
        || n.starts_with("un_")
        || n.starts_with("unins")
        || n.contains("uninst")
        || (n.starts_with('_') && n.ends_with(".tmp"))
}

/// Runs the program's removal and waits for it to end. `step` hears what is waited for.
pub fn run(p: &Program, quiet: bool, step: &mut dyn FnMut(&str)) -> Result<(), String> {
    match &p.source {
        Source::Store { full_name, .. } => {
            step(&format!("Windows is removing {}…", p.name));
            crate::store::remove_package(full_name)
        }
        Source::Desktop { .. } => {
            let cmd = uninstall_command(p, quiet).ok_or("The program has no uninstaller.")?;
            let (file, args) = crate::paths::split_command(&cmd);
            let before: HashSet<u32> = processes().iter().map(|q| q.pid).collect();
            let started = shell_start(&file, &args)?;
            step(&format!(
                "Waiting for the uninstaller of {}: answer it in its window…",
                p.name
            ));
            let since = Instant::now();
            started.wait(LIMIT);
            let mut quiet_since: Option<Instant> = None;
            while since.elapsed() < LIMIT {
                let procs = processes();
                let busy = procs
                    .iter()
                    .any(|q| is_helper(q, &before, started.pid, &procs));
                if busy {
                    quiet_since = None;
                } else if quiet_since.get_or_insert_with(Instant::now).elapsed() >= SETTLE {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            Ok(())
        }
    }
}

/// The program is still installed: its Uninstall key, or its package family, is there.
pub fn still_installed(reg: &dyn Registry, p: &Program) -> Result<bool, String> {
    match &p.source {
        Source::Desktop { .. } => Ok(key_still_there(reg, p)),
        Source::Store { family_name, .. } => crate::store::family_installed(family_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_uninstallers_copies_count_as_the_uninstaller() {
        let procs = vec![
            Proc::new(10, 1, "unins000.exe"),
            Proc::new(11, 10, "unins000.tmp"),
            Proc::new(20, 1, "Au_.exe"),
            Proc::new(21, 1, "_iu14D2N.tmp"),
            Proc::new(30, 1, "notepad.exe"),
            Proc::new(40, 1, "Un_A.exe"),
        ];
        let before: HashSet<u32> = [30, 40].into_iter().collect();
        let helpers: Vec<u32> = procs
            .iter()
            .filter(|p| is_helper(p, &before, 10, &procs))
            .map(|p| p.pid)
            .collect();
        assert_eq!(
            helpers,
            [10, 11, 20, 21],
            "running before the uninstaller: not its helper"
        );
    }
}

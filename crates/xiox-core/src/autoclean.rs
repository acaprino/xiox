//! Automatic cleaning by the tray program: only entries the person chose, only files of their profile not changed for a
//! day. Never the Recycle Bin, an entry that needs the administrator, one with a warning, cookies or passwords, Winapp2
//! or the registry; a program that runs keeps its entries for next time.

use crate::cleaner::{self, CATEGORIES, Kind};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use xiox_model::path_key;
use xiox_project::key_within;
use xiox_rules::{Action, Cleaner, Env, Opt, Origin};

/// A file changed more recently than this stays.
pub const MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// One thing automatic cleaning may be given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub label: String,
    pub group: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Report {
    pub freed: u64,
    pub files: u64,
    pub failed: u64,
    /// Entries left for next time, with why.
    pub skipped: Vec<String>,
    /// Chosen entries that may no longer be cleaned automatically (an update gave them a warning, say).
    pub gone: Vec<String>,
}

/// What automatic cleaning may be given on this PC.
pub fn eligible() -> Vec<Entry> {
    eligible_from(&xiox_rules::embedded(&Env::for_rules()).0)
}

fn rule_key(cleaner: &Cleaner, option: &Opt) -> String {
    format!("rule:{}:{}", cleaner.id, option.id)
}

/// A rule of the program's own, with files to delete, no warning, and nothing that signs the person out.
fn admits(cleaner: &Cleaner, option: &Opt) -> bool {
    let signs_out = [&cleaner.id, &option.id, &option.label]
        .iter()
        .any(|s| ["cookie", "password"].iter().any(|word| s.to_lowercase().contains(word)));
    matches!(cleaner.origin, Origin::CleanerMl(_))
        && option.warning.is_none()
        && option.unsupported.is_none()
        && !signs_out
        && option.actions.iter().any(|a| matches!(a, Action::Files { .. }))
}

fn eligible_from(cleaners: &[Cleaner]) -> Vec<Entry> {
    let built_in = CATEGORIES
        .iter()
        .filter(|c| c.kind == Kind::Folders && !c.needs_admin)
        .map(|c| Entry { key: format!("cat:{}", c.name), label: c.name.to_string(), group: c.group.to_string() });
    let rules = cleaners.iter().flat_map(|c| {
        c.options.iter().filter(move |o| admits(c, o)).map(move |o| Entry {
            key: rule_key(c, o),
            label: format!("{} · {}", c.label, o.label),
            group: c.group.clone(),
        })
    });
    built_in.chain(rules).collect()
}

/// Inside `profile` (a `path_key`) and not changed for a day.
fn admissible(file: &Path, profile: &str, modified: Option<SystemTime>, now: SystemTime) -> bool {
    key_within(&path_key(file), profile) && modified.is_some_and(|m| now.duration_since(m).is_ok_and(|age| age >= MIN_AGE))
}

/// Cleans the `chosen` entries of this PC.
#[cfg(windows)]
pub fn run(chosen: &[String]) -> Report {
    let env = Env::for_rules();
    let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) else { return Report::default() };
    let cleaners = xiox_rules::embedded(&env).0;
    let world = World { cleaners: &cleaners, env: &env, profile: path_key(Path::new(&profile)), processes: crate::rules::processes(), now: SystemTime::now() };
    run_in(chosen, &world, &|index| cleaner::analyze(index, true).files.into_iter().map(|(path, _)| path).collect(), &|path| {
        xiox_rules::delete_checked(path, &env)
    })
}

struct World<'a> {
    cleaners: &'a [Cleaner],
    env: &'a Env,
    profile: String,
    processes: Vec<String>,
    now: SystemTime,
}

/// [`run`] with the built-in categories' files and the deletion injected.
fn run_in(chosen: &[String], world: &World, built_in: &dyn Fn(usize) -> Vec<PathBuf>, delete: &dyn Fn(&Path) -> Result<u64, String>) -> Report {
    let allowed = eligible_from(world.cleaners);
    let mut report = Report::default();
    for key in chosen {
        if !allowed.iter().any(|e| &e.key == key) {
            report.gone.push(key.clone());
            continue;
        }
        let files: Vec<PathBuf> = if let Some(name) = key.strip_prefix("cat:") {
            CATEGORIES.iter().position(|c| c.name == name).map(built_in).unwrap_or_default()
        } else {
            let rule = world.cleaners.iter().find_map(|c| c.options.iter().find(|o| &rule_key(c, o) == key).map(|o| (c, o)));
            let Some((cleaner, option)) = rule else { continue };
            if !xiox_rules::running(cleaner, &world.processes).is_empty() {
                report.skipped.push(format!("{} is running", cleaner.label));
                continue;
            }
            // No registry: files only.
            xiox_rules::collect(option, world.env, &|_| false).files.into_iter().map(|(path, _)| path).collect()
        };
        for file in files {
            let modified = std::fs::symlink_metadata(&file).ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok());
            if !admissible(&file, &world.profile, modified, world.now) {
                continue;
            }
            match delete(&file) {
                Ok(bytes) => {
                    report.freed += bytes;
                    report.files += 1;
                }
                Err(_) => report.failed += 1,
            }
        }
    }
    report.skipped.dedup();
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn option(id: &str, warning: Option<&str>) -> Opt {
        Opt {
            id: id.into(),
            label: id.into(),
            description: String::new(),
            warning: warning.map(String::from),
            default_on: true,
            actions: vec![Action::Files { path: r"C:\x".into(), patterns: Vec::new(), recurse: true, remove_self: false, search: xiox_rules::Search::WalkFiles }],
            excludes: Vec::new(),
            unsupported: None,
        }
    }

    fn cleaner(origin: Origin, options: Vec<Opt>) -> Cleaner {
        Cleaner { id: "app".into(), label: "App".into(), group: "Applications".into(), origin, description: String::new(), running: Vec::new(), options }
    }

    #[test]
    fn nothing_dangerous_is_eligible() {
        let own = cleaner(Origin::CleanerMl("app"), vec![option("cache", None), option("history", Some("loses history")), option("cookies", None), option("passwords", None)]);
        let community = cleaner(Origin::Winapp2, vec![option("cache", None)]);
        let keys: Vec<String> = eligible_from(&[own, community]).into_iter().map(|e| e.key).collect();
        assert_eq!(keys.iter().filter(|k| k.starts_with("rule:")).collect::<Vec<_>>(), ["rule:app:cache"]);
        assert!(keys.contains(&"cat:User temporary files".to_string()));
        for never in ["cat:Recycle Bin", "cat:Windows temporary files", "cat:Windows log files", "cat:Old Prefetch data", "cat:Delivery Optimization files"] {
            assert!(!keys.contains(&never.to_string()), "{never}");
        }
    }

    #[test]
    fn only_old_files_of_the_profile_are_deleted() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("me");
        std::fs::create_dir_all(&profile).unwrap();
        let inside = profile.join("a.tmp");
        let outside = temp.path().join("b.tmp");
        std::fs::write(&inside, "x").unwrap();
        std::fs::write(&outside, "x").unwrap();
        let env = Env::default();
        let deleted = RefCell::new(Vec::new());
        let mut world = World { cleaners: &[], env: &env, profile: path_key(&profile), processes: Vec::new(), now: SystemTime::now() };
        let chosen = ["cat:User temporary files".to_string(), "cat:Recycle Bin".to_string()];
        let files = |_: usize| vec![inside.clone(), outside.clone()];
        let delete = |path: &Path| {
            deleted.borrow_mut().push(path.to_path_buf());
            Ok(1)
        };

        let fresh = run_in(&chosen, &world, &files, &delete);
        assert_eq!((fresh.files, fresh.gone.as_slice()), (0, ["cat:Recycle Bin".to_string()].as_slice()), "changed today");

        world.now = SystemTime::now() + 2 * MIN_AGE;
        let old = run_in(&chosen, &world, &files, &delete);
        assert_eq!((old.files, old.freed), (1, 1));
        assert_eq!(deleted.into_inner(), [inside]);
    }
}

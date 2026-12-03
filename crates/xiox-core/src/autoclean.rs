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

/// The built-in category of the temporary folder, walked from the rules' `TEMP`.
const TEMP_CATEGORY: &str = "User temporary files";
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

/// What automatic cleaning may be given on this PC (only cleaners whose folders/keys exist here).
pub fn eligible() -> Vec<Entry> {
    let env = Env::for_rules();
    let present_cleaners: Vec<Cleaner> = xiox_rules::embedded(&env)
        .0
        .into_iter()
        .filter(|c| xiox_rules::present(c, &env, &crate::rules::reg_exists))
        .collect();
    eligible_from(&present_cleaners)
}

fn rule_key(cleaner: &Cleaner, option: &Opt) -> String {
    format!("rule:{}:{}", cleaner.id, option.id)
}

/// What is the person's own and not a cache, whatever the rule says: a word of its id or name.
const PERSONAL: [&str; 10] = ["cookie", "cookies", "password", "passwords", "history", "form", "forms", "session", "sessions", "recent"];

/// A rule of the program's own, with files to delete, no warning, and nothing personal.
fn admits(cleaner: &Cleaner, option: &Opt) -> bool {
    let personal = [&cleaner.id, &option.id, &option.label]
        .iter()
        .any(|s| s.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|word| PERSONAL.contains(&word)));
    matches!(cleaner.origin, Origin::CleanerMl(_))
        && option.warning.is_none()
        && option.unsupported.is_none()
        && !personal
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

/// Inside `profile` (a `path_key`) and neither changed nor created within a day: an extracted archive keeps the old
/// times of its files, and only their creation says they are new.
fn admissible(file: &Path, profile: &str, touched: Option<SystemTime>, now: SystemTime) -> bool {
    key_within(&path_key(file), profile) && touched.is_some_and(|t| now.duration_since(t).is_ok_and(|age| age >= MIN_AGE))
}

/// The folders automatic cleaning works in, from the rules' environment (Windows' known folders, `TEMP` only when it is
/// inside the profile): never the process's variables, which a script or a terminal may have pointed anywhere.
struct Roots {
    /// `path_key`s.
    profile: String,
    local: String,
    temp: PathBuf,
}

fn roots(env: &Env) -> Option<Roots> {
    let key = |name: &str| env.get(name).filter(|v| !v.is_empty()).map(|v| path_key(Path::new(v)));
    let (profile, local, temp) = (key("userprofile")?, key("localappdata")?, key("temp")?);
    // A drive, or a `TEMP` that is the profile or holds it, is no place to delete from.
    let sound = Path::new(&profile).parent().is_some_and(|p| p.parent().is_some())
        && key_within(&local, &profile)
        && key_within(&temp, &profile)
        && temp != profile
        && local != profile;
    sound.then(|| Roots { temp: PathBuf::from(env.get("temp").unwrap_or_default()), profile, local })
}

/// Every file below `dir`; links are not followed.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            // `DirEntry::metadata` does not follow links.
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                folders.push(entry.path());
            } else if meta.is_file() {
                files.push(entry.path());
            }
        }
    }
    files
}

/// Cleans the `chosen` entries of this PC.
#[cfg(windows)]
pub fn run(chosen: &[String]) -> Report {
    let env = Env::for_rules();
    let Some(roots) = roots(&env) else { return Report::default() };
    let cleaners = xiox_rules::embedded(&env).0;
    let world = World { cleaners: &cleaners, env: &env, profile: roots.profile.clone(), processes: &crate::rules::processes, now: SystemTime::now() };
    let built_in = |index: usize| -> Vec<PathBuf> {
        if CATEGORIES[index].name == TEMP_CATEGORY {
            return files_under(&roots.temp);
        }
        // The other built-in categories only where they are the program's data under AppData.
        let found = cleaner::analyze(index, true).files.into_iter().map(|(path, _)| path);
        found.filter(|path| key_within(&path_key(path), &roots.local)).collect()
    };
    run_in(chosen, &world, &built_in, &|path| xiox_rules::delete_checked(path, &env))
}

struct World<'a> {
    cleaners: &'a [Cleaner],
    env: &'a Env,
    profile: String,
    /// Read again before each rule: a program started meanwhile keeps its files.
    processes: &'a dyn Fn() -> Vec<String>,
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
            let runs = || !xiox_rules::running(cleaner, &(world.processes)()).is_empty();
            if runs() {
                report.skipped.push(format!("{} is running", cleaner.label));
                continue;
            }
            // No registry: files only. As the manual path does: only under the rule's own folders.
            let bases = crate::rules::rule_bases(option, world.env);
            let found: Vec<PathBuf> = xiox_rules::collect(option, world.env, &|_| false)
                .files
                .into_iter()
                .map(|(path, _)| path)
                .filter(|path| crate::rules::under_any(path, &bases))
                .collect();
            if runs() {
                report.skipped.push(format!("{} is running", cleaner.label));
                continue;
            }
            found
        };
        for file in files {
            let touched = std::fs::symlink_metadata(&file)
                .ok()
                .filter(|m| m.is_file())
                .and_then(|m| m.modified().ok().into_iter().chain(m.created().ok()).max());
            if !admissible(&file, &world.profile, touched, world.now) {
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
        let own = cleaner(
            Origin::CleanerMl("app"),
            vec![
                option("cache", None),
                option("platform_cache", None),
                option("history", Some("loses history")),
                option("cookies", None),
                option("passwords", None),
                option("shell_history", None),
                option("forms", None),
                option("recent_docs", None),
            ],
        );
        let community = cleaner(Origin::Winapp2, vec![option("cache", None)]);
        let keys: Vec<String> = eligible_from(&[own, community]).into_iter().map(|e| e.key).collect();
        assert_eq!(keys.iter().filter(|k| k.starts_with("rule:")).collect::<Vec<_>>(), ["rule:app:cache", "rule:app:platform_cache"]);
        assert!(keys.contains(&"cat:User temporary files".to_string()));
        for never in ["cat:Recycle Bin", "cat:Windows temporary files", "cat:Windows log files", "cat:Old Prefetch data", "cat:Delivery Optimization files"] {
            assert!(!keys.contains(&never.to_string()), "{never}");
        }
    }

    #[test]
    fn the_folders_must_be_sound() {
        let env = |temp: &str| {
            let pairs = [("userprofile", r"C:\Users\me"), ("localappdata", r"C:\Users\me\AppData\Local"), ("temp", temp)];
            Env(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
        };
        assert!(roots(&env(r"C:\Users\me\AppData\Local\Temp")).is_some());
        assert!(roots(&env(r"C:\Users\me")).is_none(), "TEMP is the profile");
        assert!(roots(&env(r"D:\claude-tmp")).is_none(), "TEMP outside the profile");
        assert!(roots(&Env::default()).is_none());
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
        let none = Vec::new;
        let mut world = World { cleaners: &[], env: &env, profile: path_key(&profile), processes: &none, now: SystemTime::now() };
        let chosen = ["cat:User temporary files".to_string(), "cat:Recycle Bin".to_string()];
        let files = |_: usize| vec![inside.clone(), outside.clone()];
        let delete = |path: &Path| {
            deleted.borrow_mut().push(path.to_path_buf());
            Ok(1)
        };

        let fresh = run_in(&chosen, &world, &files, &delete);
        assert_eq!((fresh.files, fresh.gone.as_slice()), (0, ["cat:Recycle Bin".to_string()].as_slice()), "changed today");

        // Old times kept from an archive: the file is still new.
        std::fs::File::options().write(true).open(&inside).unwrap().set_modified(SystemTime::now() - 30 * MIN_AGE).unwrap();
        assert_eq!(run_in(&chosen, &world, &files, &delete).files, 0, "created today");

        world.now = SystemTime::now() + 2 * MIN_AGE;
        let old = run_in(&chosen, &world, &files, &delete);
        assert_eq!((old.files, old.freed), (1, 1));
        assert_eq!(deleted.into_inner(), [inside]);
    }
}

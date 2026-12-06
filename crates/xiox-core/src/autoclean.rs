//! Automatic cleaning uses the saved Cleanup selection. It is limited to files of the user's profile
//! not changed or created for a day. Elevated categories, warnings, personal data, community rules
//! and registry actions are excluded. Running applications keep their files for the next run.

use crate::cleaner::{self, CATEGORIES, Kind};
use crate::cleanup::cache_files::{local_metadata, ordinary};
use crate::cleanup::prefs::Prefs;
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Report {
    pub freed: u64,
    pub files: u64,
    pub failed: u64,
    /// Entries left for next time, with why.
    pub skipped: Vec<String>,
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

fn category_selected(choices: &Prefs, category: &cleaner::Category) -> bool {
    category.kind == Kind::Folders && !category.needs_admin && choices.category_selected(category)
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
    let (profile, local) = (key("userprofile")?, key("localappdata")?);
    if !Path::new(&profile).parent().is_some_and(|p| p.parent().is_some()) || !key_within(&local, &profile) || local == profile {
        return None;
    }
    let default_temp = Path::new(env.get("localappdata")?).join("Temp");
    let temp_root = path_key(&default_temp);
    // Keep an RDP session's numbered folder under LocalAppData\Temp. A
    // process override elsewhere in the profile cannot redirect this job.
    let temp = env.get("temp").map(PathBuf::from)
        .filter(|path| key_within(&path_key(path), &temp_root))
        .unwrap_or(default_temp);
    Some(Roots { temp, profile, local })
}

/// Every file below `dir`; links are not followed.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        if !local_metadata(&folder).is_some_and(|md| md.is_dir()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            // `DirEntry::metadata` does not follow links.
            let Ok(meta) = entry.metadata() else { continue };
            if !ordinary(&meta) {
                continue;
            }
            if meta.is_dir() {
                folders.push(entry.path());
            } else if meta.is_file() {
                files.push(entry.path());
            }
        }
    }
    files
}

/// Cleans the eligible entries of the latest saved Cleanup selection.
#[cfg(windows)]
pub fn run(store: &xiox_app::prefs::Store) -> Report {
    let Ok(chosen) = Prefs::load(store) else {
        return Report { skipped: vec!["The saved Cleanup selection could not be read".into()], ..Report::default() };
    };
    let mut env = Env::for_rules();
    let Some(roots) = roots(&env) else { return Report::default() };
    // Built-in Temp cleanup and embedded rules use the same vetted root.
    let temp = roots.temp.to_string_lossy().into_owned();
    env.0.insert("temp".into(), temp.clone());
    env.0.insert("tmp".into(), temp);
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
    let guard = xiox_rules::Guard::new(&env);
    run_in(&chosen, &world, &built_in, &|path| xiox_rules::delete_checked_with(path, &guard))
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
fn run_in(chosen: &Prefs, world: &World, built_in: &dyn Fn(usize) -> Vec<PathBuf>, delete: &dyn Fn(&Path) -> Result<u64, String>) -> Report {
    let mut report = Report::default();
    for (index, _) in CATEGORIES.iter().enumerate().filter(|(_, c)| category_selected(chosen, c)) {
        clean_files(built_in(index), world, delete, &mut report);
    }
    for cleaner in world.cleaners {
        for option in cleaner.options.iter().filter(|o| chosen.rule_selected(cleaner, o) && admits(cleaner, o)) {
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
            clean_files(found, world, delete, &mut report);
        }
    }
    report.skipped.dedup();
    report
}

fn clean_files(files: Vec<PathBuf>, world: &World, delete: &dyn Fn(&Path) -> Result<u64, String>, report: &mut Report) {
    for file in files {
        let touched = local_metadata(&file)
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
        let allowed: Vec<_> = own.options.iter().filter(|o| admits(&own, o)).map(|o| o.id.as_str()).collect();
        assert_eq!(allowed, ["cache", "platform_cache"]);
        assert!(!admits(&community, &community.options[0]));
    }

    #[test]
    fn the_folders_must_be_sound() {
        let env = |temp: &str| {
            let pairs = [("userprofile", r"C:\Users\me"), ("localappdata", r"C:\Users\me\AppData\Local"), ("temp", temp)];
            Env(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
        };
        let temp = Path::new(r"C:\Users\me\AppData\Local\Temp");
        for redirected in [r"C:\Users\me", r"C:\Users\me\Documents\project-cache", r"D:\claude-tmp"] {
            assert_eq!(roots(&env(redirected)).unwrap().temp, temp);
        }
        assert_eq!(roots(&env(r"C:\Users\me\AppData\Local\Temp\2")).unwrap().temp, temp.join("2"));
        assert!(roots(&Env::default()).is_none());
    }

    #[test]
    fn unreadable_preferences_do_not_start_automatic_cleaning() {
        let temp = tempfile::tempdir().unwrap();
        let store = xiox_app::prefs::Store::at(temp.path().join("pref.json"));
        for broken in ["{broken JSON", r#"{"cleanup":[]}"#, r#"{"cleanup":{"categories":null}}"#] {
            std::fs::write(store.path(), broken).unwrap();
            let report = run(&store);
            assert_eq!(report.files, 0);
            assert_eq!(report.skipped, ["The saved Cleanup selection could not be read"]);
        }
    }

    #[test]
    fn only_old_files_of_the_profile_are_deleted() {
        let temp = tempfile::tempdir().unwrap();
        let root = xiox_model::normalize_path(&temp.path().canonicalize().unwrap());
        let profile = root.join("me");
        std::fs::create_dir_all(&profile).unwrap();
        let inside = profile.join("a.tmp");
        let outside = root.join("b.tmp");
        std::fs::write(&inside, "x").unwrap();
        std::fs::write(&outside, "x").unwrap();
        let env = Env::default();
        let deleted = RefCell::new(Vec::new());
        let none = Vec::new;
        let mut world = World { cleaners: &[], env: &env, profile: path_key(&profile), processes: &none, now: SystemTime::now() };
        let store = xiox_app::prefs::Store::at(root.join("pref.json"));
        let mut chosen = Prefs::load(&store).unwrap();
        let files = |index: usize| {
            assert!(CATEGORIES[index].kind != Kind::RecycleBin);
            assert!(!CATEGORIES[index].needs_admin);
            if CATEGORIES[index].name == TEMP_CATEGORY { vec![inside.clone(), outside.clone()] } else { Vec::new() }
        };
        let delete = |path: &Path| {
            deleted.borrow_mut().push(path.to_path_buf());
            Ok(1)
        };

        let fresh = run_in(&chosen, &world, &files, &delete);
        assert_eq!(fresh.files, 0, "changed today");

        // Old times kept from an archive: the file is still new.
        std::fs::File::options().write(true).open(&inside).unwrap().set_modified(SystemTime::now() - 30 * MIN_AGE).unwrap();
        assert_eq!(run_in(&chosen, &world, &files, &delete).files, 0, "created today");

        world.now = SystemTime::now() + 2 * MIN_AGE;
        chosen.categories.insert(TEMP_CATEGORY.into(), false);
        store.write(xiox_app::prefs::CLEANUP, &chosen).unwrap();
        assert_eq!(run_in(&Prefs::load(&store).unwrap(), &world, &files, &delete).files, 0, "unticked in Cleanup");
        chosen.categories.remove(TEMP_CATEGORY);
        store.write(xiox_app::prefs::CLEANUP, &chosen).unwrap();
        let old = run_in(&Prefs::load(&store).unwrap(), &world, &files, &delete);
        assert_eq!((old.files, old.freed), (1, 1));
        assert_eq!(deleted.into_inner(), [inside]);
    }

    #[test]
    fn uses_saved_rule_keys_and_skips_caution_even_when_selected() {
        let temp = tempfile::tempdir().unwrap();
        let root = xiox_model::normalize_path(&temp.path().canonicalize().unwrap());
        let make_option = |id: &str, warning| {
            let folder = root.join(id);
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("file.tmp"), "x").unwrap();
            let mut item = option(id, warning);
            let Action::Files { path, .. } = &mut item.actions[0] else { unreachable!() };
            *path = folder.to_string_lossy().into_owned();
            item
        };
        let cleaners = [cleaner(Origin::CleanerMl("app"), vec![
            make_option("chosen", None),
            make_option("unticked", None),
            make_option("caution", Some("Requires confirmation")),
        ])];
        let mut prefs = Prefs::default();
        prefs.items.insert("app/chosen".into(), true);
        prefs.items.insert("app/caution".into(), true);
        let env = Env::default();
        let world = World { cleaners: &cleaners, env: &env, profile: path_key(&root), processes: &Vec::new, now: SystemTime::now() + 2 * MIN_AGE };
        let deleted = RefCell::new(Vec::new());
        let report = run_in(&prefs, &world, &|_| Vec::new(), &|path| {
            deleted.borrow_mut().push(path.to_path_buf());
            Ok(1)
        });
        assert_eq!(report.files, 1);
        assert_eq!(deleted.into_inner(), [root.join(r"chosen\file.tmp")]);
    }
}

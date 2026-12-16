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
use xiox_rules::{Action, Cleaner, Env, ExcludeRule, Opt, Origin, PathExclusions};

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
pub(crate) fn option_eligible(cleaner: &Cleaner, option: &Opt) -> bool {
    let personal = [&cleaner.id, &option.id, &option.label]
        .iter()
        .any(|s| s.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|word| PERSONAL.contains(&word)));
    matches!(cleaner.origin, Origin::CleanerMl(_))
        && option.warning.is_none()
        && option.unsupported.is_none()
        && !personal
        && option.actions.iter().any(|a| matches!(a, Action::Files { .. }))
}

pub(crate) fn category_eligible(category: &cleaner::Category) -> bool {
    category.kind == Kind::Folders && !category.needs_admin
}

/// Inside `profile` (a `path_key`) and neither changed nor created within a day: an extracted archive keeps the old
/// times of its files, and only their creation says they are new.
fn admissible(file: &Path, profile: &str, touched: Option<SystemTime>, now: SystemTime) -> bool {
    key_within(&path_key(file), profile) && touched.is_some_and(|t| now.duration_since(t).is_ok_and(|age| age >= MIN_AGE))
}

/// The folders automatic cleaning works in, from the rules' environment (Windows' known folders, `TEMP` only when it is
/// inside the profile): never the process's variables, which a script or a terminal may have pointed anywhere.
struct Roots {
    /// Path key used for the final profile boundary check.
    profile: String,
    local: PathBuf,
    temp: PathBuf,
    default_temp: PathBuf,
}

fn session_number(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit())
}

fn session_child(path: &str, parent: &str) -> bool {
    path.strip_prefix(parent).and_then(|tail| tail.strip_prefix('\\')).is_some_and(session_number)
}

pub(crate) fn trusted_temp(env: &Env) -> Option<PathBuf> {
    roots(env).map(|paths| paths.temp)
}

fn roots(env: &Env) -> Option<Roots> {
    let profile = path_key(Path::new(env.get("userprofile")?));
    let local = PathBuf::from(env.get("localappdata")?);
    let local_key = path_key(&local);
    if !Path::new(&profile).parent().is_some_and(|p| p.parent().is_some()) || !key_within(&local_key, &profile) || local_key == profile {
        return None;
    }
    let default_temp = local.join("Temp");
    let temp_root = path_key(&default_temp);
    // Keep an RDP session's numbered folder under LocalAppData\Temp. A
    // process override elsewhere in the profile cannot redirect this job.
    let temp = env.get("temp").map(PathBuf::from)
        .filter(|path| {
            let key = path_key(path);
            key == temp_root || session_child(&key, &temp_root)
        })
        .unwrap_or_else(|| default_temp.clone());
    Some(Roots { temp, profile, local, default_temp })
}

fn category_targets(index: usize, env: &Env, roots: &Roots) -> Vec<cleaner::Target> {
    let win = Path::new(env.get("windir").unwrap_or_default());
    let program_data = Path::new(env.get("programdata").unwrap_or_default());
    let local = path_key(&roots.local);
    // Drop system targets before enumeration. The remaining targets all use
    // the same known Local AppData root as the embedded rules.
    cleaner::targets_in(index, win, &roots.local, program_data, &roots.temp)
        .into_iter()
        .filter(|target| key_within(&path_key(&target.dir), &local))
        .collect()
}

fn temp_files(roots: &Roots) -> Vec<PathBuf> {
    let default = path_key(&roots.temp) == path_key(&roots.default_temp);
    let mut files = Vec::new();
    let mut dirs = vec![(roots.temp.clone(), default)];
    while let Some((dir, skip_sessions)) = dirs.pop() {
        if !local_metadata(&dir).is_some_and(|md| md.is_dir()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let Ok(md) = entry.metadata() else { continue };
            if !ordinary(&md) {
                continue;
            }
            if md.is_dir() {
                // A numbered Temp directory is a separate session's root.
                // Its app-specific paths are interpreted in that session.
                if !skip_sessions || !entry.file_name().to_str().is_some_and(session_number) {
                    dirs.push((entry.path(), false));
                }
            } else if md.is_file() {
                files.push(entry.path());
            }
        }
    }
    files
}

fn rule_paths(option: &Opt) -> impl Iterator<Item = ExcludeRule> + '_ {
    option.actions.iter().filter_map(|action| match action {
        // Keep a protected rule's whole path. A broad cleanup must not
        // bypass its warning or process limit through a file pattern.
        Action::Files { path, .. } => Some(ExcludeRule { path: path.clone(), pattern: None }),
        _ => None,
    })
}

struct Protection<'a> {
    manual: PathExclusions,
    app_paths: PathExclusions,
    apps: Vec<(&'a Cleaner, &'a Opt, PathExclusions)>,
}

impl<'a> Protection<'a> {
    fn new(world: &World<'a>) -> Self {
        let mut manual = Vec::new();
        let mut app_paths = Vec::new();
        let mut apps = Vec::new();
        for cleaner in world.cleaners {
            manual.extend(cleaner.options.iter().filter(|option| !option_eligible(cleaner, option)).flat_map(rule_paths));
            for option in cleaner.options.iter().filter(|option| cleaner.gate(option).next().is_some()) {
                let paths: Vec<_> = rule_paths(option).collect();
                apps.push((cleaner, option, PathExclusions::new(&paths, world.env)));
                app_paths.extend(paths);
            }
        }
        Self { manual: PathExclusions::new(&manual, world.env), app_paths: PathExclusions::new(&app_paths, world.env), apps }
    }

    fn running_app_owns(&self, path: &Path, processes: &dyn Fn() -> crate::rules::Processes) -> bool {
        if !self.app_paths.file(path) {
            return false;
        }
        let active = processes();
        self.apps.iter().any(|(cleaner, option, paths)| {
            paths.file(path) && active.blocked(cleaner, option).is_some()
        })
    }
}

/// Cleans the eligible entries of the latest saved Cleanup selection.
#[cfg(windows)]
pub fn run(store: &xiox_app::prefs::Store) -> Report {
    let chosen = match load_selection(store) {
        Ok(chosen) => chosen,
        Err(report) => return report,
    };
    let mut env = Env::for_rules();
    let Some(roots) = roots(&env) else { return Report::default() };
    // Built-in Temp cleanup and embedded rules use the same vetted root.
    let temp = roots.temp.to_string_lossy().into_owned();
    env.0.insert("temp".into(), temp.clone());
    env.0.insert("tmp".into(), temp);
    let cleaners = xiox_rules::embedded(&env).0;
    let world = World {
        cleaners: &cleaners, env: &env, profile: roots.profile.clone(), processes: &crate::rules::Processes::current,
        now: SystemTime::now(), roots: Some(&roots),
    };
    let built_in = |index: usize| {
        if CATEGORIES[index].name == TEMP_CATEGORY {
            return temp_files(&roots);
        }
        let targets = category_targets(index, &env, &roots).into_iter()
            .filter(|target| local_metadata(&target.dir).is_some_and(|md| md.is_dir()));
        cleaner::analyze_targets(targets, true).files.into_iter().map(|(path, _)| path).collect()
    };
    let guard = xiox_rules::Guard::new(&env);
    run_in(&chosen, &world, &built_in, &|path, cutoff| xiox_rules::delete_old_file(path, &guard, cutoff))
}

fn load_selection(store: &xiox_app::prefs::Store) -> Result<Prefs, Report> {
    Prefs::load(store).map_err(|_| Report { skipped: vec!["The saved Cleanup selection could not be read".into()], ..Report::default() })
}

struct World<'a> {
    cleaners: &'a [Cleaner],
    env: &'a Env,
    profile: String,
    /// Read again before each rule: a program started meanwhile keeps its files.
    processes: &'a dyn Fn() -> crate::rules::Processes,
    now: SystemTime,
    roots: Option<&'a Roots>,
}

type DeleteOldFile<'a> = dyn Fn(&Path, SystemTime) -> Result<Option<u64>, String> + 'a;

/// [`run`] with the built-in categories' files and the deletion injected.
fn run_in(
    chosen: &Prefs, world: &World, built_in: &dyn Fn(usize) -> Vec<PathBuf>,
    delete: &DeleteOldFile<'_>,
) -> Report {
    let mut report = Report::default();
    let protection = Protection::new(world);
    for (index, _) in CATEGORIES.iter().enumerate().filter(|(_, c)| category_eligible(c) && chosen.category_selected(c)) {
        let files = built_in(index);
        clean_files(files, world, &protection, delete, &mut report);
    }
    for cleaner in world.cleaners {
        for option in cleaner.options.iter().filter(|o| chosen.rule_selected(cleaner, o) && option_eligible(cleaner, o)) {
            let runs = || (world.processes)().blocked(cleaner, option).is_some();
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
            clean_files(found, world, &protection, delete, &mut report);
        }
    }
    report.skipped.dedup();
    report
}

fn clean_files(
    files: Vec<PathBuf>, world: &World, protection: &Protection,
    delete: &DeleteOldFile<'_>, report: &mut Report,
) {
    let Some(cutoff) = world.now.checked_sub(MIN_AGE) else { return };
    for file in files {
        if protection.manual.file(&file) || is_other_temp_session(&file, world) {
            continue;
        }
        let touched = local_metadata(&file)
            .filter(|m| m.is_file())
            .and_then(|m| m.modified().ok().into_iter().chain(m.created().ok()).max());
        if !admissible(&file, &world.profile, touched, world.now) || protection.running_app_owns(&file, world.processes) {
            continue;
        }
        match delete(&file, cutoff) {
            Ok(Some(bytes)) => {
                report.freed += bytes;
                report.files += 1;
            }
            Ok(None) => {}
            Err(_) => report.failed += 1,
        }
    }
}

fn is_other_temp_session(path: &Path, world: &World) -> bool {
    let Some(roots) = world.roots else { return false };
    let base = path_key(&roots.default_temp);
    let file = path_key(path);
    let Some(relative) = file.strip_prefix(&base).and_then(|tail| tail.strip_prefix('\\')) else { return false };
    let current = path_key(&roots.temp);
    if current != base {
        return !key_within(&file, &current);
    }
    let Some((session, _)) = relative.split_once('\\') else { return false };
    session_number(session)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn option(id: &str, warning: Option<&str>) -> Opt {
        Opt {
            id: id.into(),
            label: id.into(),
            description: String::new(),
            warning: warning.map(String::from),
            default_on: true,
            actions: vec![Action::Files { path: r"C:\x".into(), patterns: Vec::new(), recurse: true, remove_self: false, search: xiox_rules::Search::WalkFiles }],
            excludes: Vec::new(),
            running: Vec::new(),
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
        let allowed: Vec<_> = own.options.iter().filter(|o| option_eligible(&own, o)).map(|o| o.id.as_str()).collect();
        assert_eq!(allowed, ["cache", "platform_cache"]);
        assert!(!option_eligible(&community, &community.options[0]));
    }

    #[test]
    fn the_folders_must_be_sound() {
        let env = |temp: &str| {
            let pairs = [("userprofile", r"C:\Users\me"), ("localappdata", r"C:\Users\me\AppData\Local"), ("temp", temp)];
            Env(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
        };
        let temp = Path::new(r"C:\Users\me\AppData\Local\Temp");
        for redirected in [
            r"C:\Users\me", r"C:\Users\me\Documents\project-cache", r"D:\claude-tmp",
            r"C:\Users\me\AppData\Local\Temp\blender_autosaves", r"C:\Users\me\AppData\Local\Temp\2\Roblox",
        ] {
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
            let report = load_selection(&store).unwrap_err();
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
        let none = || crate::rules::Processes::new(&[]);
        let mut world = World { cleaners: &[], env: &env, profile: path_key(&profile), processes: &none, now: SystemTime::now(), roots: None };
        let store = xiox_app::prefs::Store::at(root.join("pref.json"));
        let mut chosen = Prefs::load(&store).unwrap();
        let files = |index: usize| {
            assert!(CATEGORIES[index].kind != Kind::RecycleBin);
            assert!(!CATEGORIES[index].needs_admin);
            if CATEGORIES[index].name == TEMP_CATEGORY { vec![inside.clone(), outside.clone()] } else { Vec::new() }
        };
        let delete = |path: &Path, _: SystemTime| {
            deleted.borrow_mut().push(path.to_path_buf());
            Ok(Some(1))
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
        let world = World { cleaners: &cleaners, env: &env, profile: path_key(&root), processes: &|| crate::rules::Processes::new(&[]), now: SystemTime::now() + 2 * MIN_AGE, roots: None };
        let deleted = RefCell::new(Vec::new());
        let report = run_in(&prefs, &world, &|_| Vec::new(), &|path, _| {
            deleted.borrow_mut().push(path.to_path_buf());
            Ok(Some(1))
        });
        assert_eq!(report.files, 1);
        assert_eq!(deleted.into_inner(), [root.join(r"chosen\file.tmp")]);
    }

    #[test]
    fn broad_temp_sweep_keeps_caution_and_running_app_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = xiox_model::normalize_path(&temp.path().canonicalize().unwrap());
        let paths = ["other.tmp", r"Blender_autosaves\scene.blend", r"Roblox\working.tmp"].map(|name| root.join(name));
        for path in &paths {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        let make_cleaner = |id, leaf, warning, running| {
            let mut item = option("cache", warning);
            let Action::Files { path, .. } = &mut item.actions[0] else { unreachable!() };
            *path = root.join(leaf).to_string_lossy().into_owned();
            let mut cleaner = cleaner(Origin::CleanerMl(id), vec![item]);
            cleaner.id = id.into();
            cleaner.running = vec![running];
            cleaner
        };
        let cleaners = [
            make_cleaner("blender", "blender_*", Some("Contains autosaves"), "blender.exe".into()),
            make_cleaner("roblox", "Roblox", None, "Roblox.exe".into()),
        ];
        let env = Env::default();
        let launched = Cell::new(false);
        let processes = || {
            let name = if launched.get() { "Roblox.exe" } else { "explorer.exe" };
            crate::rules::Processes::new(&[name.into()])
        };
        let world = World {
            cleaners: &cleaners, env: &env, profile: path_key(&root),
            processes: &processes, now: SystemTime::now() + 2 * MIN_AGE, roots: None,
        };
        let built_in = |index: usize| {
            if CATEGORIES[index].name == TEMP_CATEGORY { paths.to_vec() } else { Vec::new() }
        };
        let deleted = RefCell::new(Vec::new());
        let report = run_in(&Prefs::default(), &world, &built_in, &|path, _| {
            deleted.borrow_mut().push(path.to_path_buf());
            launched.set(true);
            Ok(Some(1))
        });
        assert_eq!(report.files, 1);
        assert_eq!(deleted.into_inner(), [paths[0].clone()]);
    }

    #[test]
    fn temp_walk_stays_in_the_current_windows_session() {
        let fixture = tempfile::tempdir().unwrap();
        let profile = xiox_model::normalize_path(&fixture.path().canonicalize().unwrap());
        let local = profile.join(r"AppData\Local");
        let base = local.join("Temp");
        let numbered = base.join("2");
        let default_file = base.join("cache.tmp");
        let session_file = numbered.join("cache.tmp");
        std::fs::create_dir_all(&numbered).unwrap();
        std::fs::write(&default_file, "default").unwrap();
        std::fs::write(&session_file, "session").unwrap();
        let mut env = Env([
            ("userprofile".into(), profile.to_string_lossy().into_owned()),
            ("localappdata".into(), local.to_string_lossy().into_owned()),
        ].into_iter().collect());
        let default = roots(&env).unwrap();
        assert_eq!(temp_files(&default), [default_file.clone()]);
        let world = World { cleaners: &[], env: &env, profile: path_key(&profile), processes: &|| crate::rules::Processes::new(&[]), now: SystemTime::now(), roots: Some(&default) };
        assert!(is_other_temp_session(&session_file, &world));
        assert!(!is_other_temp_session(&default_file, &world));
        env.0.insert("temp".into(), numbered.to_string_lossy().into_owned());
        assert_eq!(temp_files(&roots(&env).unwrap()), [session_file]);
    }

    #[test]
    fn builds_only_user_targets_from_known_folders() {
        let root = r"C:\Users\me";
        let local = r"C:\Users\me\AppData\Local";
        let env = Env([
            ("userprofile", root), ("localappdata", local), ("windir", r"C:\Windows"), ("programdata", r"C:\ProgramData"),
        ].into_iter().map(|(key, value)| (key.to_owned(), value.to_owned())).collect());
        let roots = roots(&env).unwrap();
        for (category, expected) in [(1, "Temp"), (3, "CrashDumps"), (5, r"Microsoft\Windows\WER\ReportArchive"), (6, r"Microsoft\Windows\Explorer")] {
            let targets = category_targets(category, &env, &roots);
            assert_eq!(targets.first().unwrap().dir, Path::new(local).join(expected));
            assert!(targets.iter().all(|target| target.dir.starts_with(local)));
        }
    }
}

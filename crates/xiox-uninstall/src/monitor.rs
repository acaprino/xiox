//! The install monitor. Instead of the kernel drivers of the original, it takes a snapshot of the
//! system before an installation and compares it with one taken after: what is new was created by
//! the installation (or by something else in the same minutes: the scan ticks only what is the
//! program's). Only created items are seen, not changed or deleted ones.
//!
//! A snapshot keeps a 64-bit hash per key, value, file and folder, not their names, so the tray
//! program holds tens of megabytes, not hundreds; the names of what is new are read during the
//! second walk.
//!
//! What is walked: `HKLM\SOFTWARE`, `HKCU\Software` and the services (the noisy branches left
//! out), the values of the startup keys, SharedDLLs, Installer\Folders and the firewall rules,
//! Program Files, ProgramData, AppData, the desktops, the scheduled tasks and the drivers; and the
//! installed programs and Store packages, to name the log.

use crate::clean::{stamp, tree_size};
use crate::leftover::{Kind, Leftover};
use crate::paths::{is_inside, norm, text};
use crate::places::Places;
use crate::program::{Program, Source, visit_desktop};
use crate::registry::{Hive, Registry};
use crate::scan::{Context, SERVICES};
use crate::store::{PACKAGES, readable_name};
use crate::system::Proc;
use crate::watch::{Event, Watch};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often the processes are read.
pub const POLL: Duration = Duration::from_millis(500);
/// A snapshot older than this is taken again while nothing is being installed.
pub const REFRESH: Duration = Duration::from_secs(30 * 60);
/// How often the list of programs is compared, to catch an installation no process announced.
pub const PROGRAMS_CHECK: Duration = Duration::from_secs(15);

const KEY_ROOTS: [(Hive, &str); 3] = [
    (Hive::Hklm, "SOFTWARE"),
    (Hive::Hkcu, "Software"),
    (Hive::Hklm, SERVICES),
];

/// Registry branches that change by themselves all the time.
const KEY_NOISE: &[&str] = &[
    r"\microsoft\windows\currentversion\explorer",
    r"\classes\local settings",
    r"\microsoft\windows defender",
    r"\microsoft\windows search",
    r"\microsoft\windows\currentversion\installer\userdata\s-1-5-18\components",
    r"\classes\installer\components",
    r"\microsoft\windows nt\currentversion\appcompatflags",
    r"\microsoft\windows\currentversion\cloudstore",
    r"\microsoft\windows\currentversion\applistbackup",
    r"\microsoft\windows\currentversion\diagnostics",
    r"\microsoft\windows\windowsupdate",
    r"\microsoft\cryptography",
    r"\microsoft\sqmclient",
    r"\microsoft\windows nt\currentversion\notifications",
    r"\microsoft\windows\currentversion\notifications",
    r"\microsoft\windows\shell\bags",
    r"\microsoft\windows\currentversion\capabilityaccessmanager",
    r"\microsoft\office\",
    r"\microsoft\edge",
    r"\google\chrome",
    r"\mozilla",
];

/// Folders that change by themselves all the time.
const FILE_NOISE: &[&str] = &[
    r"\temp\",
    r"\tmp\",
    r"\inetcache\",
    r"\cache\",
    r"\caches\",
    r"\crashdumps\",
    r"\code cache\",
    r"\gpucache\",
    r"\d3dscache\",
    r"\packages\",
    r"\microsoft\windows\",
    r"\microsoft\edge\",
    r"\google\chrome\",
    r"\mozilla\firefox\profiles\",
    r"\nvidia",
    r"\windows defender\",
    r"\microsoft\onedrive\",
    r"\wer\",
    r"\diagnosis\",
    r"\microsoft\teams\",
    r"\connecteddevicesplatform\",
    r"\node_modules\",
    r"\.git\",
    r"\site-packages\",
    r"\__pycache__\",
    r"\.cache\",
    r"\windowsapps\",
];

fn noisy_key(path: &str) -> bool {
    let l = path.to_lowercase();
    KEY_NOISE.iter().any(|n| l.contains(n))
}

fn noisy_file(path: &str) -> bool {
    let l = format!("{}\\", norm(path));
    if l.contains(r"\start menu\") {
        return false; // shortcuts matter, though they live under Microsoft\Windows
    }
    FILE_NOISE.iter().any(|n| l.contains(n))
}

/// The keys whose values are watched one by one.
fn watched_values() -> Vec<(Hive, String)> {
    let mut v = Vec::new();
    for (hive, root) in [
        (Hive::Hkcu, "Software"),
        (Hive::Hklm, "SOFTWARE"),
        (Hive::Hklm, r"SOFTWARE\WOW6432Node"),
    ] {
        for run in ["Run", "RunOnce"] {
            v.push((
                hive,
                format!(r"{root}\Microsoft\Windows\CurrentVersion\{run}"),
            ));
        }
    }
    for p in [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\SharedDLLs",
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\SharedDLLs",
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\Folders",
        r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules",
    ] {
        v.push((Hive::Hklm, p.to_string()));
    }
    v
}

fn file_roots(places: &Places) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = places.program_files.clone();
    v.extend([
        places.program_data.clone(),
        places.app_data.clone(),
        places.local_app_data.clone(),
        places.local_low(),
        places.desktop.clone(),
        places.public.join("Desktop"),
        places.tasks_dir(),
        places.system_root.join("System32").join("drivers"),
    ]);
    v.retain(|p| !p.as_os_str().is_empty() && p.is_dir());
    v.sort();
    v.dedup();
    v
}

/// One thing a snapshot sees.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Entry {
    Key {
        hive: Hive,
        path: String,
    },
    Value {
        hive: Hive,
        path: String,
        name: String,
    },
    Path {
        path: String,
    },
}

impl Entry {
    fn hash(&self) -> u64 {
        let mut h = DefaultHasher::new();
        match self {
            Entry::Key { hive, path } => (0u8, hive, path.to_lowercase()).hash(&mut h),
            Entry::Value { hive, path, name } => {
                (1u8, hive, path.to_lowercase(), name.to_lowercase()).hash(&mut h)
            }
            Entry::Path { path } => (2u8, norm(path)).hash(&mut h),
        }
        h.finish()
    }
}

/// Walks what a snapshot sees, calling `visit` for each entry; stops early when `stop` says so.
pub fn walk(ctx: Context, stop: &dyn Fn() -> bool, visit: &mut dyn FnMut(Entry)) {
    for (hive, root) in KEY_ROOTS {
        let mut stack: Vec<(String, usize)> = vec![(root.to_string(), 0)];
        while let Some((path, depth)) = stack.pop() {
            if stop() {
                return;
            }
            let lower = path.to_lowercase();
            // Classes is huge: three levels below it show the new registrations.
            let max = lower
                .find(r"\classes")
                .map_or(9, |i| lower[..i].matches('\\').count() + 4);
            for sub in ctx.reg.subkeys(hive, &path).unwrap_or_default() {
                let p = format!(r"{path}\{sub}");
                if noisy_key(&p) {
                    continue;
                }
                if depth + 1 < max {
                    stack.push((p.clone(), depth + 1));
                }
                visit(Entry::Key { hive, path: p });
            }
        }
    }
    for (hive, path) in watched_values() {
        for (name, _) in ctx.reg.values(hive, &path) {
            visit(Entry::Value {
                hive,
                path: path.clone(),
                name,
            });
        }
    }
    // Xiox's own folder (`%LOCALAPPDATA%\Xiox`: these logs, the backups, caches) is no installation.
    let data = ctx.places.data_dir();
    let own = text(data.parent().unwrap_or(&data));
    for root in file_roots(ctx.places) {
        let mut stack = vec![root];
        while let Some(d) = stack.pop() {
            if stop() {
                return;
            }
            let Ok(rd) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                let ps = text(&p);
                if noisy_file(&ps) || is_inside(&ps, &own) {
                    continue;
                }
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir()
                    && !ft.is_symlink()
                    && !e.metadata().is_ok_and(|m| crate::clean::is_link(&m))
                {
                    stack.push(p);
                }
                visit(Entry::Path { path: ps });
            }
        }
    }
}

/// A program or package installed when the snapshot was taken: its id and its name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub id: String,
    pub name: String,
}

/// The installed programs and Store packages, by id.
pub fn installed(reg: &dyn Registry) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    visit_desktop(reg, |hive, path, _, name, _| {
        m.insert(format!(r"{}\{path}", hive.name()), name.to_owned());
    });
    for full in reg.subkeys(Hive::Hkcu, PACKAGES).unwrap_or_default() {
        let name = full.split('_').next().unwrap_or(&full);
        m.insert(format!("store:{full}"), readable_name(name));
    }
    m
}

/// The family of a package full name (`Name_Version_Arch_Resource_PublisherId`): `Name_PublisherId`.
pub fn family_of(full_name: &str) -> Option<String> {
    let parts: Vec<&str> = full_name.split('_').collect();
    (parts.len() == 5).then(|| format!("{}_{}", parts[0], parts[4]))
}

/// What the system held at one moment, as hashes.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    seen: HashSet<u64>,
    pub installed: BTreeMap<String, String>,
}

impl Snapshot {
    pub fn take(ctx: Context, stop: &dyn Fn() -> bool) -> Snapshot {
        // A setup can finish during this walk. Capture registrations before the first directory.
        let installed = installed(ctx.reg);
        let mut seen = HashSet::new();
        walk(ctx, stop, &mut |e| {
            seen.insert(e.hash());
        });
        Snapshot { seen, installed }
    }

    /// A new snapshot, and what it holds that this one did not.
    pub fn compare(&self, ctx: Context, stop: &dyn Fn() -> bool) -> (Snapshot, Vec<Entry>) {
        let installed = installed(ctx.reg);
        let mut seen = HashSet::with_capacity(self.seen.len());
        let mut new = Vec::new();
        walk(ctx, stop, &mut |e| {
            let h = e.hash();
            if !self.seen.contains(&h) {
                new.push(e);
            }
            seen.insert(h);
        });
        (Snapshot { seen, installed }, new)
    }

    pub fn len(&self) -> usize {
        self.seen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

/// The new entries as leftovers: the top-most new key or folder of each new branch, a new
/// service as a service, a new task file as a task, a new value as itself.
pub fn created(places: &Places, new: &[Entry]) -> Vec<Leftover> {
    let new_keys: HashSet<(Hive, String)> = new
        .iter()
        .filter_map(|e| match e {
            Entry::Key { hive, path } => Some((*hive, path.to_lowercase())),
            _ => None,
        })
        .collect();
    let new_paths: HashSet<String> = new
        .iter()
        .filter_map(|e| {
            if let Entry::Path { path } = e {
                Some(norm(path))
            } else {
                None
            }
        })
        .collect();
    let tasks = places.tasks_dir();
    let mut out = Vec::new();
    for e in new {
        match e {
            Entry::Key { hive, path } => {
                let parent_new = path
                    .rsplit_once('\\')
                    .is_some_and(|(p, _)| new_keys.contains(&(*hive, p.to_lowercase())));
                if parent_new {
                    continue;
                }
                let services = format!("{SERVICES}\\").to_lowercase();
                match path.to_lowercase().strip_prefix(&services) {
                    Some(rest) if !rest.contains('\\') => {
                        out.push(Leftover::new(
                            Kind::Service,
                            Some(Hive::Hklm),
                            &path[services.len()..],
                            "",
                            "Service created",
                        ));
                    }
                    _ => out.push(Leftover::key(*hive, path, "Key created")),
                }
            }
            Entry::Value { hive, path, name } => {
                let note = if path.to_lowercase().contains(r"\run") {
                    "Startup entry created"
                } else {
                    "Value created"
                };
                out.push(Leftover::reg_value(*hive, path, name, note));
            }
            Entry::Path { path } => {
                let parent_new = Path::new(path)
                    .parent()
                    .is_some_and(|p| new_paths.contains(&norm(&text(p))));
                if parent_new {
                    continue;
                }
                let p = Path::new(path);
                if is_inside(path, &text(&tasks)) && p.is_file() {
                    let rel = p
                        .strip_prefix(&tasks)
                        .map(text)
                        .unwrap_or_default()
                        .replace('/', "\\");
                    out.push(Leftover::file(
                        Kind::Task,
                        &format!("\\{rel}"),
                        "Scheduled task created",
                    ));
                    continue;
                }
                let kind = if p.is_dir() { Kind::Folder } else { Kind::File };
                let note = if kind == Kind::Folder {
                    "Folder created"
                } else {
                    "File created"
                };
                out.push(Leftover {
                    size: tree_size(p).0,
                    ..Leftover::file(kind, path, note)
                });
            }
        }
    }
    out
}

/// What one installation created.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallLog {
    pub id: String,
    /// The installers' names (empty when only a new program in the list showed the installation).
    pub label: String,
    pub took_s: u64,
    /// The programs and packages that appeared.
    pub programs: Vec<Installed>,
    pub items: Vec<Leftover>,
}

impl InstallLog {
    /// How the list names it.
    pub fn title(&self) -> String {
        match self.programs.as_slice() {
            [] if self.label.is_empty() => "Unknown installation".into(),
            [] => self.label.clone(),
            [one] => one.name.clone(),
            [first, rest @ ..] => format!("{} (+{} more)", first.name, rest.len()),
        }
    }

    /// The date of the log, `YYYY-MM-DD HH:MM` (UTC), from its id.
    pub fn when(&self) -> String {
        let id = &self.id;
        if id.len() >= 15 {
            format!(
                "{}-{}-{} {}:{}",
                &id[0..4],
                &id[4..6],
                &id[6..8],
                &id[9..11],
                &id[11..13]
            )
        } else {
            id.clone()
        }
    }

    pub fn bytes(&self) -> u64 {
        self.items.iter().map(|l| l.size).sum()
    }

    /// The log recorded the installation of `p`: by its id, by its package family, or by name.
    pub fn is_of(&self, p: &Program) -> bool {
        let family = match &p.source {
            Source::Store { family_name, .. } => Some(family_name.to_lowercase()),
            Source::Desktop { .. } => None,
        };
        self.programs.iter().any(|i| {
            i.id.eq_ignore_ascii_case(&p.id())
                || i.name.eq_ignore_ascii_case(&p.name)
                || family.as_ref().is_some_and(|f| {
                    i.id.strip_prefix("store:")
                        .and_then(family_of)
                        .is_some_and(|g| g.to_lowercase() == *f)
                })
        })
    }

    /// Worth keeping: something was installed, or enough was created to look like it.
    pub fn worth_keeping(&self) -> bool {
        !self.programs.is_empty() || (!self.label.is_empty() && !self.items.is_empty())
    }
}

/// Builds the log of what happened between two snapshots.
pub fn build_log(
    before: &Snapshot,
    after: &Snapshot,
    places: &Places,
    new: &[Entry],
    label: &str,
    took: Duration,
) -> InstallLog {
    let programs = after
        .installed
        .iter()
        .filter(|(id, _)| !before.installed.contains_key(*id))
        .map(|(id, name)| Installed {
            id: id.clone(),
            name: name.clone(),
        })
        .collect();
    InstallLog {
        id: stamp(),
        label: label.to_string(),
        took_s: took.as_secs(),
        programs,
        items: created(places, new),
    }
}

// ---------- the logs on disk ----------

pub fn logs_dir(places: &Places) -> PathBuf {
    places.data_dir().join("logs")
}

pub fn save_log(places: &Places, l: &InstallLog) -> Result<PathBuf, String> {
    let dir = logs_dir(places);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.json", l.id));
    let body = serde_json::to_string_pretty(l).map_err(|e| e.to_string())?;
    // Publish the directory entry only once a concurrent list can read the entire log.
    let pending = path.with_extension("tmp");
    std::fs::write(&pending, body)
        .and_then(|()| std::fs::rename(&pending, &path))
        .map_err(|e| e.to_string())?;
    Ok(path)
}

/// Every log, newest first.
pub fn load_logs(places: &Places) -> Vec<InstallLog> {
    let mut v: Vec<InstallLog> = std::fs::read_dir(logs_dir(places))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .filter_map(|s| serde_json::from_str(&s).ok())
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.id.cmp(&a.id));
    v
}

pub fn delete_log(places: &Places, id: &str) -> Result<(), String> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("not a log".into());
    }
    std::fs::remove_file(logs_dir(places).join(format!("{id}.json"))).map_err(|e| e.to_string())
}

/// What the logs recorded for `p`.
pub fn logged_for(places: &Places, p: &Program) -> Vec<Leftover> {
    load_logs(places)
        .into_iter()
        .filter(|l| l.is_of(p))
        .flat_map(|l| l.items)
        .collect()
}

// ---------- the monitor that runs in the background ----------

/// What the background monitor is doing, for its owner to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Listening,
    Installing(String),
}

/// The monitor: a baseline snapshot kept fresh, the process watch, and the log of each
/// installation once it ends. Its owner calls [`Monitor::tick`] every [`POLL`].
pub struct Monitor {
    baseline: Snapshot,
    taken: Instant,
    watch: Watch,
    programs_checked: Instant,
    recording: Option<String>,
    registration_at: Option<Instant>,
}

impl Monitor {
    /// Takes the first snapshot (half a minute to a minute on a PC with many programs).
    pub fn start(ctx: Context, procs: &[Proc], stop: &dyn Fn() -> bool) -> Monitor {
        let now = Instant::now();
        Monitor {
            baseline: Snapshot::take(ctx, stop),
            taken: now,
            watch: Watch::new(procs),
            programs_checked: now,
            recording: None,
            registration_at: None,
        }
    }

    pub fn state(&self) -> State {
        match self.recording.as_deref() {
            Some(label) => State::Installing(label.to_string()),
            None => State::Listening,
        }
    }

    /// One reading of the processes. The log of an installation that ended (and is worth
    /// keeping) comes back; the snapshot after it is the next baseline.
    pub fn tick(
        &mut self,
        ctx: Context,
        procs: &[Proc],
        now: Instant,
        stop: &dyn Fn() -> bool,
    ) -> Option<InstallLog> {
        let event = self.watch.tick(procs, now);
        self.observe(ctx, event, now, stop)
    }

    /// The tray samples processes independently so a disk walk cannot hide a short installer.
    pub fn observe(
        &mut self,
        ctx: Context,
        event: Event,
        now: Instant,
        stop: &dyn Fn() -> bool,
    ) -> Option<InstallLog> {
        if stop() {
            return None;
        }
        let (label, took) = match event {
            Event::Began(label) => {
                self.recording = Some(label);
                self.registration_at = None;
                return None;
            }
            Event::Ended { label, took } => {
                self.recording = None;
                (label, took)
            }
            Event::Nothing if self.recording.is_some() => return None,
            Event::Nothing => {
                if now.saturating_duration_since(self.programs_checked) < PROGRAMS_CHECK {
                    return None;
                }
                self.programs_checked = now;
                let current = installed(ctx.reg);
                if current
                    .keys()
                    .any(|id| !self.baseline.installed.contains_key(id))
                {
                    // A fast or unnamed installer may already be gone. Allow its writes to settle.
                    let since = *self.registration_at.get_or_insert(now);
                    let took = now.saturating_duration_since(since);
                    if took < crate::watch::SETTLE {
                        return None;
                    }
                    (String::new(), took)
                } else {
                    self.registration_at = None;
                    if now.saturating_duration_since(self.taken) >= REFRESH {
                        let after = Snapshot::take(ctx, stop);
                        if !stop()
                            && after
                                .installed
                                .keys()
                                .all(|k| self.baseline.installed.contains_key(k))
                        {
                            self.baseline = after;
                            self.taken = now;
                        }
                    }
                    return None;
                }
            }
        };
        self.registration_at = None;
        let (after, new) = self.baseline.compare(ctx, stop);
        if stop() {
            return None;
        }
        let log = build_log(&self.baseline, &after, ctx.places, &new, &label, took);
        self.baseline = after;
        self.taken = now;
        self.programs_checked = now;
        (!stop() && log.worth_keeping()).then_some(log)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::testing::under;
    use crate::program::UNINSTALL;
    use crate::registry::MemRegistry;

    fn write(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"12345").unwrap();
    }

    #[test]
    fn an_installation_is_what_appeared_between_two_snapshots() {
        let root = crate::places::testing::root();
        let places = under(root.path());
        write(&places.program_files[0].join("Old").join("old.exe"));
        let mut reg = MemRegistry::new()
            .with_key(Hive::Hklm, r"SOFTWARE\Old")
            .with_key(
                Hive::Hklm,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            )
            .with_key(Hive::Hkcu, r"Software\Classes\Local Settings")
            .with_value(
                Hive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Run",
                "Old",
                "old.exe",
            );
        let before = Snapshot::take(
            Context {
                reg: &reg,
                places: &places,
            },
            &|| false,
        );
        assert!(!before.is_empty());

        // The installation.
        write(&places.program_files[0].join("Foo").join("foo.exe"));
        write(
            &places.program_files[0]
                .join("Foo")
                .join("lib")
                .join("a.dll"),
        );
        write(&places.app_data.join("Foo").join("cfg.ini"));
        write(&places.tasks_dir().join("FooUpdate"));
        write(&places.local_app_data.join("Temp").join("noise.tmp"));
        write(&places.data_dir().join("logs").join("mine.json"));
        reg = reg
            .with_key(Hive::Hklm, r"SOFTWARE\Foo\Settings\Deep")
            .with_key(Hive::Hklm, &format!(r"{SERVICES}\FooSvc\Parameters"))
            .with_key(
                Hive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Noise",
            )
            .with_value(
                Hive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Run",
                "Foo",
                "foo.exe",
            )
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL}\Foo"),
                "DisplayName",
                "Foo 1.0",
            )
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL}\Foo"),
                "UninstallString",
                "unins.exe",
            )
            .with_key(
                Hive::Hkcu,
                &format!(r"{PACKAGES}\Acme.Notes_2.0.0.0_x64__abc123"),
            );

        let ctx = Context {
            reg: &reg,
            places: &places,
        };
        let (after, new) = before.compare(ctx, &|| false);
        let log = build_log(
            &before,
            &after,
            &places,
            &new,
            "foo-setup.exe",
            Duration::from_secs(40),
        );
        let root_text = text(root.path());
        let mut items: Vec<(String, String)> = log
            .items
            .iter()
            .map(|l| {
                (
                    l.display().replace(&root_text, "").replace('/', "\\"),
                    l.note.clone(),
                )
            })
            .collect();
        items.sort();
        let uninstall_key = format!(r"HKLM\{UNINSTALL}\Foo");
        let mut expected: Vec<(String, String)> = vec![
            (
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run → Foo".into(),
                "Startup entry created".into(),
            ),
            (r"HKLM\SOFTWARE\Foo".into(), "Key created".into()),
            (uninstall_key, "Key created".into()),
            ("Service FooSvc".into(), "Service created".into()),
            (r"Task \FooUpdate".into(), "Scheduled task created".into()),
            (r"\Program Files\Foo".into(), "Folder created".into()),
            (
                r"\Users\me\AppData\Roaming\Foo".into(),
                "Folder created".into(),
            ),
        ];
        expected.sort();
        assert_eq!(items, expected);
        assert_eq!(log.title(), "Foo 1.0 (+1 more)");
        assert_eq!(
            log.programs
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["Foo 1.0", "Notes"]
        );
        assert_eq!(log.bytes(), 15, "the two folders' files");
        assert!(log.worth_keeping());

        save_log(&places, &log).unwrap();
        let foo = crate::program::desktop_programs(&reg, false)
            .into_iter()
            .find(|p| p.name == "Foo 1.0")
            .unwrap();
        assert_eq!(logged_for(&places, &foo).len(), 7);
        let notes = Program {
            name: "Acme Notes".into(),
            publisher: String::new(),
            version: "2.1.0.0".into(),
            install_date: String::new(),
            size: 0,
            location: String::new(),
            system: false,
            source: Source::Store {
                full_name: "Acme.Notes_2.1.0.0_x64__abc123".into(),
                family_name: "Acme.Notes_abc123".into(),
            },
        };
        assert!(
            load_logs(&places)[0].is_of(&notes),
            "an update of the package is the same family"
        );
        delete_log(&places, &log.id).unwrap();
        assert!(load_logs(&places).is_empty());
        assert!(delete_log(&places, r"..\x").is_err());
    }

    #[test]
    fn package_families() {
        assert_eq!(
            family_of("Acme.Notes_2.0.0.0_x64__abc123").as_deref(),
            Some("Acme.Notes_abc123")
        );
        assert_eq!(family_of("nope"), None);
    }

    #[test]
    fn a_missed_process_still_records_a_short_installation_and_skips_a_cancelled_walk() {
        let root = crate::places::testing::root();
        let places = under(root.path());
        let empty = MemRegistry::new();
        let mut m = Monitor::start(
            Context {
                reg: &empty,
                places: &places,
            },
            &[],
            &|| false,
        );
        let reg = MemRegistry::new()
            .with_key(Hive::Hkcu, &format!(r"{PACKAGES}\Vendor.Reader_1_x64__xyz"));
        let ctx = Context {
            reg: &reg,
            places: &places,
        };
        let t = Instant::now() + PROGRAMS_CHECK;
        assert!(m.observe(ctx, Event::Nothing, t, &|| false).is_none());
        let log = m
            .observe(ctx, Event::Nothing, t + PROGRAMS_CHECK, &|| false)
            .unwrap();
        assert_eq!(log.programs[0].name, "Reader");
        assert!(
            m.observe(ctx, Event::Nothing, t + PROGRAMS_CHECK * 2, &|| false)
                .is_none()
        );
        write(&places.program_data.join("Reader").join("app.exe"));
        let done = || Event::Ended {
            label: "ReaderSetup.exe".into(),
            took: Duration::from_secs(2),
        };
        let polls = std::cell::Cell::new(0);
        assert!(
            m.observe(ctx, done(), t, &|| {
                polls.set(polls.get() + 1);
                polls.get() > 2
            })
            .is_none()
        );
        let log = m.observe(ctx, done(), t, &|| false).unwrap();
        assert_eq!(log.items.len(), 1);
    }

    #[test]
    fn the_monitor_logs_an_installation_when_its_installer_ends() {
        let root = crate::places::testing::root();
        let places = under(root.path());
        std::fs::create_dir_all(&places.program_data).unwrap();
        let reg = MemRegistry::new().with_key(Hive::Hklm, "SOFTWARE");
        let ctx = Context {
            reg: &reg,
            places: &places,
        };
        let t0 = Instant::now();
        let base = vec![Proc::new(900, 1, "explorer.exe")];
        let mut m = Monitor::start(ctx, &base, &|| false);
        let mut running = base.clone();
        running.push(Proc::new(100, 900, "bar-setup.exe"));
        assert_eq!(
            m.tick(ctx, &running, t0 + Duration::from_secs(2), &|| false),
            None
        );
        assert_eq!(m.state(), State::Installing("bar-setup.exe".into()));
        for i in 0..3 {
            write(&places.program_data.join("Bar").join(format!("{i}.dat")));
        }
        write(&places.app_data.join("Bar").join("x"));
        write(&places.local_app_data.join("Bar").join("y"));
        assert_eq!(
            m.tick(ctx, &base, t0 + Duration::from_secs(10), &|| false),
            None
        );
        let log = m
            .tick(ctx, &base, t0 + Duration::from_secs(26), &|| false)
            .expect("logged");
        assert_eq!(log.label, "bar-setup.exe");
        assert_eq!(log.items.len(), 3);
        assert_eq!(m.state(), State::Listening);
        assert_eq!(
            m.tick(ctx, &base, t0 + Duration::from_secs(90), &|| false),
            None,
            "nothing new since"
        );
    }
}

//! The leftover scan. Before the program's own uninstaller runs, its [`Fingerprint`] is taken (its
//! folder, the names it is searched by, its publisher's folder, its executables: its files are
//! still there). After it ran, [`scan`] looks for what is left, by exact name and by path:
//!
//! | Where | What makes it the program's |
//! |---|---|
//! | `Software` keys (HKCU, HKLM, WOW6432Node) | named like the program, or `Publisher\Program` |
//! | Run, RunOnce, App Paths, SharedDLLs, Installer\Folders | point into the program's folder |
//! | Services, COM servers | their image or server is in the folder |
//! | Tracing, MuiCache, Compatibility Assistant, firewall rules | name an executable or a file of the folder |
//! | AppData, LocalLow, ProgramData, Temp, the default profile | a folder named like the program |
//! | the profile's `.name` folders, Start menu folders | named like the program |
//! | shortcuts (Start menu, Quick Launch, desktops) | point into the folder |
//! | Prefetch | named after an executable of the program |
//! | scheduled tasks | their command is in the folder |
//! | the install monitor's log | created at install and still there |
//!
//! A Store app is searched by its package family ([`crate::store::leftovers`]) and by its log.
//!
//! Two rules stop the deep scan: a folder another installed program also uses (its files would be
//! taken), and a program that is still installed (its uninstaller did not finish).

mod shared;
pub use shared::Shared;

use crate::clean::{is_link, tree_size};
use crate::leftover::{Kind, Leftover, collapse};
use crate::names::{self, protected};
use crate::paths::{is_inside, mentions_dir, text};
use crate::places::Places;
use crate::program::{Program, Source, sharing};
use crate::registry::{Hive, Registry};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What the scan reads: the registry and where Windows keeps things.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub reg: &'a dyn Registry,
    pub places: &'a Places,
}

/// What the scan searches by, taken while the program's files are still there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub program: Program,
    /// The program's own folder, if it has one that may be removed.
    pub folder: Option<String>,
    /// Other programs installed in the same folder: the deep scan stops.
    pub shared_with: Vec<String>,
    pub names: Vec<String>,
    pub publisher: Option<String>,
    /// The executables in the folder (names only), for Prefetch and the tracing keys.
    pub exes: Vec<String>,
}

impl Fingerprint {
    /// A recorded item belongs to the program: it is in or names its folder, or one of its path's
    /// components is one of the program's names.
    pub fn owns(&self, path: &str) -> bool {
        if let Some(f) = &self.folder
            && (is_inside(path, f) || mentions_dir(path, f))
        {
            return true;
        }
        let mut all = self.names.clone();

        if let Source::Store { family_name, .. } = &self.program.source {
            all.push(family_name.clone());
        }
        names::path_names_any(path, &all)
    }
}

/// The fingerprint of `p`, among `all` the programs installed now.
pub fn fingerprint(ctx: Context, p: &Program, all: &[Program]) -> Fingerprint {
    let folder = p
        .folder()
        .filter(|f| !ctx.places.is_protected(f) && !crate::system::on_removable_drive(f));
    let shared_with = folder
        .as_ref()
        .map(|f| sharing(f, p, all))
        .unwrap_or_default();
    let mut exes = Vec::new();
    if let Some(f) = &folder {
        collect_exes(Path::new(f), 0, &mut exes);
    }
    Fingerprint {
        program: p.clone(),
        shared_with,
        names: p.search_names(),
        publisher: if p.is_store() {
            None
        } else {
            names::publisher_folder(&p.publisher)
        },
        folder,
        exes,
    }
}

fn collect_exes(d: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > 3 || out.len() > 200 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir() && !is_link(&m)) {
            collect_exes(&p, depth + 1, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) {
            let n = e.file_name().to_string_lossy().into_owned();
            if !out.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
                out.push(n);
            }
        }
    }
}

/// What the scan found, and why it stopped early if it did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub leftovers: Vec<Leftover>,
    pub notes: Vec<String>,
}

/// The scan after the program's uninstaller ran (or, `forced`, instead of it: then the
/// Uninstall entry itself is a leftover). `installed` are the programs installed now; `logged`
/// what the install monitor recorded for this program. `step` hears the phase and its fraction.
pub fn scan(
    ctx: Context,
    fp: &Fingerprint,
    installed: &[Program],
    logged: &[Leftover],
    forced: bool,
    step: &mut dyn FnMut(&str, f32),
) -> Found {
    let mut s = Scan {
        ctx,
        fp,
        out: Vec::new(),
    };
    let mut notes = Vec::new();
    let mut shared_install = false;
    match &fp.program.source {
        Source::Store { family_name, .. } => {
            step("Looking for the app's data", 0.3);
            s.out
                .extend(crate::store::leftovers(ctx.reg, ctx.places, family_name));
        }
        Source::Desktop { hive, key_path, .. } => {
            if forced && ctx.reg.exists(*hive, key_path) {
                s.push(Leftover::key(*hive, key_path, "Uninstall entry"));
            }
            let now_shared = fp
                .folder
                .as_ref()
                .map(|f| sharing(f, &fp.program, installed))
                .unwrap_or_default();
            let shared: Vec<&String> = fp.shared_with.iter().chain(&now_shared).collect();
            if shared.is_empty() {
                deep(&mut s, step);
            } else {
                shared_install = true;
                let mut names: Vec<&str> = shared.iter().map(|n| n.as_str()).collect();
                names.sort_unstable();
                names.dedup();
                notes.push(format!(
                    "The program's folder is also used by {}: the deep scan stopped, so as not to take their files.",
                    names.join(", ")
                ));
            }
        }
    }
    step("Checking what was recorded at install", 0.95);
    let shared = Shared::new(installed, Some(&fp.program));
    if !shared_install {
        for item in logged {
            if s.out.iter().any(|o| o.same(item)) {
                continue;
            }
            if let Some(l) = recorded(ctx, &shared, item, |path| fp.owns(path)) {
                s.push(l);
            }
        }
    }
    let mut leftovers = s.out;
    leftovers.retain(|l| !shared.protects(l) && crate::clean::refusal(ctx.places, l).is_none());
    collapse(&mut leftovers);
    Found { leftovers, notes }
}

fn deep(s: &mut Scan, step: &mut dyn FnMut(&str, f32)) {
    step("Registry: the program's keys", 0.05);
    s.registry_by_name();
    let folder = s.fp.folder.clone();
    if let Some(dir) = &folder {
        step("Registry: startup, paths and shared DLLs", 0.2);
        s.registry_by_path(dir);
        step("Registry: services and COM components", 0.35);
        s.services_and_com(dir);
    }
    step("Files: the program's data folders", 0.5);
    s.files_by_name();
    if let Some(dir) = &folder {
        if Path::new(dir).exists() {
            s.push_path(Kind::Folder, Path::new(dir), "Install folder", true);
        }
        step("Files: shortcuts and Prefetch", 0.65);
        s.shortcuts(dir);
        s.prefetch();
        step("Scheduled tasks", 0.8);
        s.tasks(dir);
    }
}

/// A recorded path can have disappeared, changed type, become shared, or grown since
/// installation. Use the same checks and current size in both kinds of review.
pub fn recorded(
    ctx: Context,
    shared: &Shared,
    item: &Leftover,
    owns: impl Fn(&str) -> bool,
) -> Option<Leftover> {
    let mut l = item.clone();
    l.logged = true;
    if shared.protects(&l) || crate::clean::refusal(ctx.places, &l).is_some() {
        return None;
    }
    match l.kind {
        Kind::File | Kind::Folder => {
            let path = Path::new(&l.path);
            let md = std::fs::symlink_metadata(path).ok()?;
            if is_link(&md) || md.is_dir() != (l.kind == Kind::Folder) {
                return None;
            }
            l.size = if md.is_dir() {
                tree_size(path).0
            } else {
                md.len()
            };
        }
        _ if !exists(ctx, &l) => return None,
        _ => {}
    }
    l.checked = owns(&l.path) || owns(&l.value);
    l.manual = !l.checked;
    l.note = format!("{} (recorded at install)", item.note);
    Some(l)
}

/// The item is still there.
pub fn exists(ctx: Context, l: &Leftover) -> bool {
    let hive = l.hive.unwrap_or(Hive::Hklm);
    match l.kind {
        Kind::RegKey => ctx.reg.exists(hive, &l.path),
        Kind::RegValue => ctx
            .reg
            .values(hive, &l.path)
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case(&l.value)),
        Kind::File | Kind::Folder => Path::new(&l.path).exists(),
        Kind::Task => task_file(ctx.places, &l.path).exists(),
        Kind::Service => ctx
            .reg
            .exists(Hive::Hklm, &format!(r"{SERVICES}\{}", l.path)),
    }
}

pub const SERVICES: &str = r"SYSTEM\CurrentControlSet\Services";

/// The XML file of a scheduled task (`\Vendor\Task`).
pub fn task_file(places: &Places, task: &str) -> PathBuf {
    let mut p = places.tasks_dir();
    for part in task.split(['\\', '/']).filter(|s| !s.is_empty()) {
        p.push(part);
    }
    p
}

const SOFTWARE_ROOTS: [(Hive, &str); 3] = [
    (Hive::Hkcu, "Software"),
    (Hive::Hklm, "SOFTWARE"),
    (Hive::Hklm, r"SOFTWARE\WOW6432Node"),
];

struct Scan<'a> {
    ctx: Context<'a>,
    fp: &'a Fingerprint,
    out: Vec<Leftover>,
}

impl Scan<'_> {
    /// Adds an item unless the rules keep it: a protected folder, a removable drive, a key whose
    /// last part is a protected name or that sits at the top of a hive, a repeat.
    fn push(&mut self, l: Leftover) {
        let places = self.ctx.places;
        match l.kind {
            Kind::Folder if places.is_protected(&l.path) => return,
            Kind::Folder | Kind::File if crate::system::on_removable_drive(&l.path) => return,
            Kind::RegKey
                if protected(crate::paths::last_name(&l.path)) || !l.path.contains('\\') =>
            {
                return;
            }
            _ => {}
        }
        if !self.out.iter().any(|o| o.same(&l)) {
            self.out.push(l);
        }
    }

    fn push_path(&mut self, kind: Kind, p: &Path, note: &str, checked: bool) {
        if !p.is_absolute() || !std::fs::symlink_metadata(p).is_ok_and(|m| !is_link(&m)) {
            return;
        }
        let mut l = Leftover::file(kind, &text(p), note);
        l.size = tree_size(p).0;
        l.checked = checked;
        l.manual = !checked;
        self.push(l);
    }

    fn registry_by_name(&mut self) {
        let reg = self.ctx.reg;
        let fp = self.fp;
        for (hive, root) in SOFTWARE_ROOTS {
            for n in &fp.names {
                let p = format!(r"{root}\{n}");
                if reg.exists(hive, &p) {
                    self.push(Leftover::key(hive, &p, "Key named like the program"));
                }
            }
            let Some(pb) = &fp.publisher else { continue };
            let pk = format!(r"{root}\{pb}");
            let Some(subs) = reg.subkeys(hive, &pk) else {
                continue;
            };
            for sub in &subs {
                if fp.names.iter().any(|n| n.eq_ignore_ascii_case(sub)) {
                    self.push(Leftover::key(
                        hive,
                        &format!(r"{pk}\{sub}"),
                        "The program's key under its publisher",
                    ));
                }
            }
        }
    }

    fn values_where(
        &mut self,
        hive: Hive,
        path: &str,
        note: &str,
        test: impl Fn(&str, &str) -> bool,
    ) {
        let hits: Vec<String> = self
            .ctx
            .reg
            .values(hive, path)
            .into_iter()
            .filter(|(n, d)| test(n, d))
            .map(|(n, _)| n)
            .collect();
        for h in hits {
            self.push(Leftover::reg_value(hive, path, &h, note));
        }
    }

    fn registry_by_path(&mut self, dir: &str) {
        let reg = self.ctx.reg;
        let exes: Vec<String> = self.fp.exes.iter().map(|e| e.to_lowercase()).collect();
        for (hive, root) in SOFTWARE_ROOTS {
            let cv = format!(r"{root}\Microsoft\Windows\CurrentVersion");
            for run in ["Run", "RunOnce"] {
                self.values_where(
                    hive,
                    &format!(r"{cv}\{run}"),
                    "Starts with Windows",
                    |_, d| mentions_dir(d, dir),
                );
            }
            self.values_where(hive, &format!(r"{cv}\SharedDLLs"), "Shared DLL", |n, _| {
                is_inside(n, dir)
            });
            self.values_where(
                hive,
                &format!(r"{cv}\Installer\Folders"),
                "Installer folder",
                |n, _| is_inside(n, dir),
            );
            let ap = format!(r"{cv}\App Paths");
            for sub in reg.subkeys(hive, &ap).unwrap_or_default() {
                let key = format!(r"{ap}\{sub}");
                let exe = reg.value(hive, &key, "").unwrap_or_default();
                let path = reg.value(hive, &key, "Path").unwrap_or_default();
                if mentions_dir(&exe, dir) || is_inside(&path, dir) {
                    self.push(Leftover::key(hive, &key, "Application path"));
                }
            }
            let tracing = format!(r"{root}\Microsoft\Tracing");
            for sub in reg.subkeys(hive, &tracing).unwrap_or_default() {
                let low = sub.to_lowercase();
                let ours = exes.iter().any(|e| {
                    let stem = e.trim_end_matches(".exe");
                    low == format!("{stem}_rasapi32") || low == format!("{stem}_rasmancs")
                });
                if ours {
                    self.push(Leftover::key(
                        hive,
                        &format!(r"{tracing}\{sub}"),
                        "Network trace",
                    ));
                }
            }
        }
        self.values_where(
            Hive::Hkcu,
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache",
            "Program name cache",
            |n, _| {
                let file = n.split(".FriendlyAppName").next().unwrap_or(n);
                is_inside(
                    file.split(".ApplicationCompany").next().unwrap_or(file),
                    dir,
                )
            },
        );
        self.values_where(
            Hive::Hkcu,
            r"Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Compatibility Assistant\Store",
            "Program compatibility",
            |n, _| is_inside(n, dir),
        );
        self.values_where(
            Hive::Hklm,
            r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules",
            "Firewall rule",
            |_, d| d.split('|').any(|part| part.strip_prefix("App=").is_some_and(|a| is_inside(a, dir))),
        );
    }

    fn services_and_com(&mut self, dir: &str) {
        let reg = self.ctx.reg;
        for sub in reg.subkeys(Hive::Hklm, SERVICES).unwrap_or_default() {
            let image = reg
                .value(Hive::Hklm, &format!(r"{SERVICES}\{sub}"), "ImagePath")
                .unwrap_or_default();
            if mentions_dir(&image, dir) {
                self.push(Leftover::new(
                    Kind::Service,
                    Some(Hive::Hklm),
                    &sub,
                    "",
                    "Service that runs a file of the program",
                ));
            }
        }
        for (hive, root) in [
            (Hive::Hklm, r"SOFTWARE\Classes\CLSID"),
            (Hive::Hklm, r"SOFTWARE\WOW6432Node\Classes\CLSID"),
            (Hive::Hkcu, r"Software\Classes\CLSID"),
        ] {
            for sub in reg.subkeys(hive, root).unwrap_or_default() {
                let ours = ["InprocServer32", "LocalServer32"].iter().any(|server| {
                    reg.value(hive, &format!(r"{root}\{sub}\{server}"), "")
                        .is_some_and(|d| mentions_dir(&d, dir))
                });
                if ours {
                    self.push(Leftover::key(
                        hive,
                        &format!(r"{root}\{sub}"),
                        "Registered COM component",
                    ));
                }
            }
        }
    }

    fn files_by_name(&mut self) {
        let fp = self.fp;
        let places = self.ctx.places;
        let mut roots = places.data_roots();
        if !places.user_profile.as_os_str().is_empty() {
            roots
                .extend([".config", ".cache", ".local/share"].map(|d| places.user_profile.join(d)));
        }
        for base in roots {
            if !base.is_absolute() {
                continue;
            }
            self.app_data(&base, false);
            if let Some(pb) = &fp.publisher {
                let company = base.join(pb);
                if std::fs::symlink_metadata(&company).is_ok_and(|m| m.is_dir() && !is_link(&m)) {
                    self.app_data(&company, true);
                }
            }
        }
        self.crash_dumps();
        let names = &fp.names;
        for n in names {
            let p = places
                .user_profile
                .join(format!(".{}", n.to_lowercase().replace(' ', "")));
            if p.is_dir() && !places.user_profile.as_os_str().is_empty() {
                self.push_path(
                    Kind::Folder,
                    &p,
                    "The program's folder in the profile",
                    true,
                );
            }
        }
        for menu in places.start_menus() {
            for n in names {
                let p = menu.join(n);
                if p.is_dir() {
                    self.push_path(Kind::Folder, &p, "Start menu folder", true);
                }
            }
        }
    }

    fn app_data(&mut self, base: &Path, under_publisher: bool) {
        let fp = self.fp;
        let Ok(entries) = std::fs::read_dir(base) else {
            return;
        };
        let names: Vec<_> = fp.names.iter().map(|n| n.to_lowercase()).collect();
        let belongs = |s: &str| names.iter().any(|n| n == s);
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() && belongs(&name) {
                let check = under_publisher
                    || (base != self.ctx.places.temp
                        && (names::without_version(&fp.program.name).to_lowercase() == name
                            || fp.program.name.to_lowercase() == name));
                let note = match (under_publisher, check) {
                    (true, _) => "The program's folder under its publisher",
                    (_, true) => "Data folder named like the program",
                    _ => "Possible data folder. Check before removing.",
                };
                self.push_path(Kind::Folder, &path, note, check);
            } else if kind.is_file()
                && let Some((stem, ext)) = name.rsplit_once('.')
                && matches!(
                    ext,
                    "log" | "ini" | "cfg" | "config" | "json" | "db" | "tmp"
                )
                && belongs(stem)
            {
                self.push_path(
                    Kind::File,
                    &path,
                    "Data file named like the program",
                    under_publisher,
                );
            }
        }
    }

    fn crash_dumps(&mut self) {
        let dir = self.ctx.places.local_app_data.join("CrashDumps");
        if !dir.is_absolute() {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if let Some((exe, pid)) = name.strip_suffix(".dmp").and_then(|s| s.rsplit_once('.'))
                && pid.parse::<u32>().is_ok()
                && self.fp.exes.iter().any(|x| x.eq_ignore_ascii_case(exe))
                && entry.file_type().is_ok_and(|t| t.is_file())
            {
                self.push_path(
                    Kind::File,
                    &entry.path(),
                    "Crash dump named after the executable",
                    false,
                );
            }
        }
    }

    fn shortcuts(&mut self, dir: &str) {
        let places = self.ctx.places;
        let [user_menu, common_menu] = places.start_menus();
        let quick_launch = places
            .app_data
            .join("Microsoft")
            .join("Internet Explorer")
            .join("Quick Launch");
        let places_to_look = [
            (user_menu, true),
            (common_menu, true),
            (quick_launch, true),
            (places.desktop.clone(), false),
            (places.public.join("Desktop"), false),
        ];
        for (place, deep) in places_to_look {
            if place.as_os_str().is_empty() {
                continue;
            }
            let mut stack = vec![(place, 0usize)];
            while let Some((d, depth)) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else {
                    continue;
                };
                for e in rd.flatten() {
                    let p = e.path();
                    if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir() && !is_link(&m)) {
                        if deep && depth < 4 {
                            stack.push((p, depth + 1));
                        }
                        continue;
                    }
                    let ext = p
                        .extension()
                        .map(|x| x.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    if (ext == "lnk" || ext == "url") && link_points_into(&p, dir) {
                        self.push_path(Kind::File, &p, "Shortcut to the program", true);
                    }
                }
            }
        }
    }

    fn prefetch(&mut self) {
        let dir = self.ctx.places.prefetch_dir();
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return;
        };
        let exes: Vec<String> = self.fp.exes.iter().map(|e| e.to_uppercase()).collect();
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_uppercase();
            if exes
                .iter()
                .any(|x| n.starts_with(&format!("{x}-")) && n.ends_with(".PF"))
            {
                self.push_path(Kind::File, &e.path(), "Prefetch data of the program", true);
            }
        }
    }

    fn tasks(&mut self, dir: &str) {
        let root = self.ctx.places.tasks_dir();
        let mut stack = vec![root.clone()];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir() && !is_link(&m)) {
                    stack.push(p);
                    continue;
                }
                if task_runs_from(&p, dir) {
                    let rel = p
                        .strip_prefix(&root)
                        .map(text)
                        .unwrap_or_default()
                        .replace('/', "\\");
                    self.push(Leftover::file(
                        Kind::Task,
                        &format!("\\{rel}"),
                        "Task that runs a file of the program",
                    ));
                }
            }
        }
    }
}

/// Reads a small file as text, UTF-16 (with its mark) or UTF-8.
fn small_text(p: &Path, limit: usize) -> Option<String> {
    let bytes = std::fs::read(p).ok()?;
    if bytes.len() > limit {
        return None;
    }
    Some(if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let u: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&u)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// A scheduled task's XML has a `<Command>` in `dir`.
pub fn task_runs_from(p: &Path, dir: &str) -> bool {
    small_text(p, 256 * 1024).is_some_and(|text| {
        text.split("<Command>")
            .skip(1)
            .any(|c| mentions_dir(c.split("</Command>").next().unwrap_or(""), dir))
    })
}

/// A `.lnk` or `.url` names a path in `dir` (its bytes, read as ANSI or as UTF-16).
pub fn link_points_into(file: &Path, dir: &str) -> bool {
    let Ok(bytes) = std::fs::read(file) else {
        return false;
    };
    if bytes.len() > 512 * 1024 {
        return false;
    }
    let ansi: String = bytes
        .iter()
        .map(|&b| {
            if b.is_ascii() && b != 0 {
                b as char
            } else {
                ' '
            }
        })
        .collect();
    let u16s: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let wide = String::from_utf16_lossy(&u16s).replace('\0', " ");
    mentions_dir(&ansi, dir) || mentions_dir(&wide, dir)
}

#[cfg(test)]
mod tests;

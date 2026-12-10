//! Leftover scan after an uninstall. Rules and places come from the original's
//! "Powerful Scan" (see MECHANICS.md for function addresses).

use crate::programs::{Program, list_programs, programs_sharing, still_installed};
use crate::util::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use winreg::RegKey;
use winreg::enums::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum Kind {
    RegKey,
    RegValue,
    File,
    Folder,
    Task,
    Service,
}

impl Kind {
    pub fn label(&self) -> &'static str {
        match self {
            Kind::RegKey => "Chiave di registro",
            Kind::RegValue => "Valore di registro",
            Kind::File => "File",
            Kind::Folder => "Cartella",
            Kind::Task => "Attività pianificata",
            Kind::Service => "Servizio",
        }
    }
    pub fn group(&self) -> &'static str {
        match self {
            Kind::RegKey | Kind::RegValue => "Registro",
            Kind::File | Kind::Folder => "File e cartelle",
            Kind::Task => "Attività pianificate",
            Kind::Service => "Servizi di sistema",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Leftover {
    pub kind: Kind,
    pub hive: String,
    pub path: String,
    pub value: String,
    pub note: String,
    pub size: u64,
    pub checked: bool,
    #[serde(default)]
    pub logged: bool,
}

impl Leftover {
    pub fn display(&self) -> String {
        match self.kind {
            Kind::RegKey => format!("{}\\{}", self.hive, self.path),
            Kind::RegValue => format!("{}\\{}  →  {}", self.hive, self.path, if self.value.is_empty() { "(predefinito)" } else { &self.value }),
            _ => self.path.clone(),
        }
    }
    pub fn exists(&self) -> bool {
        match self.kind {
            Kind::RegKey => open_key(&self.hive, &self.path).is_some(),
            Kind::RegValue => open_key(&self.hive, &self.path)
                .map(|k| k.get_raw_value(&self.value).is_ok())
                .unwrap_or(false),
            Kind::File | Kind::Folder => Path::new(&self.path).exists(),
            Kind::Task => task_file(&self.path).exists(),
            Kind::Service => open_key("HKLM", &format!("SYSTEM\\CurrentControlSet\\Services\\{}", self.path)).is_some(),
        }
    }
}

pub fn task_file(name: &str) -> PathBuf {
    PathBuf::from(format!("{}\\System32\\Tasks{}", env("SystemRoot"), name))
}

pub fn hkey(hive: &str) -> RegKey {
    RegKey::predef(if hive == "HKCU" { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE })
}

pub fn open_key(hive: &str, path: &str) -> Option<RegKey> {
    hkey(hive).open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY).ok()
}

/// Names never used as a match and never removed (0x70ba30, 0x70b790 + Windows folders).
const PROTECTED_NAMES: &[&str] = &[
    "classes", "clients", "intel", "imgburn", "caphyou", "wow6432node", "microsoft", "windows",
    "policies", "common files", "program files", "programs", "temp", "packages", "users",
    "default", "public", "desktop", "documents", "downloads", "startup", "appdata", "local",
    "roaming", "locallow", "programdata", "system32", "syswow64", "drivers", "fonts", "google",
    "mozilla", "nvidia", "amd", "realtek", "apple", "oracle", "java", "python",
    "directory", "drive", "lnkfile", "internetshortcut", "exefile", "dllfile", "ocxfile",
    "giffile", "icofile", "jpegfile", "paint.picture", "pngfile", "tifimage.document", "wmffile",
    "software", "system", "setup", "install", "installer", "update", "updater", "uninstall",
];

fn usable_name(n: &str) -> bool {
    let t = n.trim();
    t.chars().count() >= 4
        && !t.chars().any(|c| "\\/:*?\"<>|".contains(c))
        && !PROTECTED_NAMES.contains(&t.to_lowercase().as_str())
}

/// Publisher clean-up (0x70b010) plus folder-name rules (0x70aad8).
pub fn publisher_folder(p: &str) -> Option<String> {
    let mut s = p.trim().to_string();
    if s.to_lowercase().contains("microsoft") {
        return None; // "Microsoft"/"Windows" are rejected; Microsoft folders are shared by too much
    }
    for suffix in ["Inc.", "Co.,Ltd.", "Software GmbH"] {
        if let Some(i) = s.to_lowercase().find(&suffix.to_lowercase()) {
            s.replace_range(i..i + suffix.len(), "");
        }
    }
    let s = s.trim().trim_end_matches(',').trim().to_string();
    if s.eq_ignore_ascii_case("windows") || s.chars().count() <= 3 || !usable_name(&s) {
        return None;
    }
    Some(s)
}

/// DisplayName without trailing version numbers and bitness tags (estimated variant).
pub fn name_without_version(n: &str) -> String {
    let mut s = n.trim().to_string();
    // drop trailing "(...)" groups holding versions or bitness, e.g. "(64-bit x64)"
    while s.ends_with(')') {
        let Some(open) = s.rfind('(') else { break };
        let inner = s[open..].to_lowercase();
        if inner.chars().any(|c| c.is_ascii_digit()) || inner.contains("bit") || open == 0 {
            if open == 0 {
                break;
            }
            s.truncate(open);
            s = s.trim_end().to_string();
        } else {
            break;
        }
    }
    let mut words: Vec<&str> = s.split_whitespace().collect();
    while let Some(last) = words.last() {
        let l = last.trim_matches(|c| c == '(' || c == ')' || c == '[' || c == ']').to_lowercase();
        let looks_version = l.starts_with(|c: char| c.is_ascii_digit())
            || (l.starts_with('v') && l[1..].starts_with(|c: char| c.is_ascii_digit()));
        let arch = ["x64", "x86", "64-bit", "32-bit", "(64-bit)", "(32-bit)", "amd64", "arm64", "bit)", "64", "32", "-", "–"].contains(&l.as_str());
        if (looks_version || arch) && words.len() > 1 {
            words.pop();
        } else {
            break;
        }
    }
    words.join(" ")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Fingerprint {
    pub program: Program,
    pub folder: Option<String>,
    pub shared_with: Vec<String>,
    pub names: Vec<String>,
    pub publisher: Option<String>,
    pub exes: Vec<String>,
}

/// Collected before the uninstaller runs (its files are still there).
pub fn fingerprint(p: &Program, all: &[Program]) -> Fingerprint {
    let folder = p.folder().filter(|f| !is_protected_dir(f) && !on_removable_drive(f));
    let shared_with = folder.as_ref().map(|f| programs_sharing(f, p, all)).unwrap_or_default();
    let mut names: Vec<String> = vec![];
    let mut add = |n: &str| {
        let t = n.trim().to_string();
        if usable_name(&t) && !names.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
            names.push(t);
        }
    };
    add(&p.name);
    add(&name_without_version(&p.name));
    let key = p.key_name.trim_end_matches("_is1");
    if !key.starts_with('{') {
        add(key);
    }
    if let Some(f) = &folder {
        if let Some(last) = Path::new(f).file_name() {
            add(&last.to_string_lossy());
        }
    }
    let mut exes = vec![];
    if let Some(f) = &folder {
        collect_exes(Path::new(f), 0, &mut exes);
    }
    Fingerprint {
        program: p.clone(),
        folder,
        shared_with,
        names,
        publisher: publisher_folder(&p.publisher),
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
        if p.is_dir() {
            collect_exes(&p, depth + 1, out);
        } else if p.extension().map(|x| x.eq_ignore_ascii_case("exe")).unwrap_or(false) {
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            if !out.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
                out.push(n);
            }
        }
    }
}

pub struct Scan<'a> {
    fp: &'a Fingerprint,
    out: Vec<Leftover>,
    pub progress: Box<dyn FnMut(&str) + 'a>,
}

impl<'a> Scan<'a> {
    fn push(&mut self, kind: Kind, hive: &str, path: &str, value: &str, note: &str, checked: bool) {
        let p = path.trim_end_matches('\\');
        if matches!(kind, Kind::Folder) && (is_protected_dir(p) || on_removable_drive(p)) {
            return;
        }
        if matches!(kind, Kind::File) && on_removable_drive(p) {
            return;
        }
        if matches!(kind, Kind::RegKey) {
            let last = p.rsplit('\\').next().unwrap_or("").to_lowercase();
            if PROTECTED_NAMES.contains(&last.as_str()) || p.split('\\').count() < 2 {
                return;
            }
        }
        if self.out.iter().any(|o| o.kind == kind && o.hive == hive && o.path.eq_ignore_ascii_case(p) && o.value.eq_ignore_ascii_case(value)) {
            return;
        }
        let size = match kind {
            Kind::File | Kind::Folder => tree_size(Path::new(p)).0,
            _ => 0,
        };
        self.out.push(Leftover {
            kind,
            hive: hive.to_string(),
            path: p.to_string(),
            value: value.to_string(),
            note: note.to_string(),
            size,
            checked,
            logged: false,
        });
    }
}

const SOFTWARE_ROOTS: &[(&str, &str)] = &[
    ("HKCU", "Software"),
    ("HKLM", "SOFTWARE"),
    ("HKLM", "SOFTWARE\\WOW6432Node"),
];

/// Full leftover scan. `force` = the uninstall entry is reported even when it still exists.
pub fn scan_leftovers(fp: &Fingerprint, force: bool, progress: impl FnMut(&str)) -> (Vec<Leftover>, Vec<String>) {
    let mut notes = vec![];
    let mut s = Scan { fp, out: vec![], progress: Box::new(progress) };
    let prog = &fp.program;

    if still_installed(prog) && !force {
        notes.push("Il programma risulta ancora installato: la scansione dei residui è stata saltata.".into());
        return (s.out, notes);
    }
    if still_installed(prog) {
        s.push(Kind::RegKey, &prog.hive, &prog.key_path, "", "Voce di disinstallazione", true);
    }
    // the shared-folder rule (0x703080): stop the deep scan
    if !fp.shared_with.is_empty() {
        notes.push(format!(
            "La cartella del programma è condivisa con: {}. Scansione profonda interrotta per sicurezza.",
            fp.shared_with.join(", ")
        ));
        return (s.out, notes);
    }
    // a second program now owns the same folder
    if let Some(f) = &fp.folder {
        let now = list_programs(true);
        let sharing = programs_sharing(f, prog, &now);
        if !sharing.is_empty() {
            notes.push(format!("Cartella usata anche da: {}. Scansione profonda interrotta.", sharing.join(", ")));
            return (s.out, notes);
        }
    }

    (s.progress)("Registro: chiavi del programma");
    registry_by_name(&mut s);
    if let Some(dir) = fp.folder.clone() {
        (s.progress)("Registro: avvio automatico, percorsi, DLL condivise");
        registry_by_path(&mut s, &dir);
        (s.progress)("Registro: servizi e componenti COM");
        services_and_com(&mut s, &dir);
    }
    (s.progress)("File: cartelle dati del programma");
    files_by_name(&mut s);
    if let Some(dir) = fp.folder.clone() {
        if Path::new(&dir).exists() {
            s.push(Kind::Folder, "", &dir, "", "Cartella di installazione", true);
        }
        (s.progress)("File: collegamenti e Prefetch");
        shortcuts(&mut s, &dir);
        prefetch(&mut s);
        (s.progress)("Attività pianificate");
        tasks(&mut s, &dir);
    }
    let mut out = s.out;
    collapse(&mut out);
    (out, notes)
}

fn registry_by_name(s: &mut Scan) {
    let fp = s.fp;
    for (hive, root) in SOFTWARE_ROOTS {
        for n in &fp.names {
            let p = format!("{root}\\{n}");
            if open_key(hive, &p).is_some() {
                s.push(Kind::RegKey, hive, &p, "", "Chiave con il nome del programma", true);
            }
        }
        if let Some(pb) = &fp.publisher {
            let pk = format!("{root}\\{pb}");
            if let Some(k) = open_key(hive, &pk) {
                let subs: Vec<String> = k.enum_keys().flatten().collect();
                let values = k.enum_values().count();
                let mut all_ours = values == 0;
                for sub in &subs {
                    if fp.names.iter().any(|n| n.eq_ignore_ascii_case(sub)) {
                        s.push(Kind::RegKey, hive, &format!("{pk}\\{sub}"), "", "Chiave del programma sotto l'editore", true);
                    } else {
                        all_ours = false;
                    }
                }
                if all_ours {
                    s.push(Kind::RegKey, hive, &pk, "", "Chiave dell'editore (resta vuota)", true);
                }
            }
        }
    }
}

fn values_where(s: &mut Scan, hive: &str, path: &str, note: &str, test: impl Fn(&str, &str) -> bool) {
    let Some(k) = open_key(hive, path) else { return };
    let mut hits = vec![];
    for (name, val) in k.enum_values().flatten() {
        let data = val.to_string();
        if test(&name, &data) {
            hits.push(name);
        }
    }
    for h in hits {
        s.push(Kind::RegValue, hive, path, &h, note, true);
    }
}

fn registry_by_path(s: &mut Scan, dir: &str) {
    let exes: Vec<String> = s.fp.exes.iter().map(|e| e.to_lowercase()).collect();
    for (hive, root) in SOFTWARE_ROOTS {
        for run in ["Run", "RunOnce"] {
            values_where(s, hive, &format!("{root}\\Microsoft\\Windows\\CurrentVersion\\{run}"), "Avvio automatico", |_, d| mentions_dir(d, dir));
        }
        values_where(s, hive, &format!("{root}\\Microsoft\\Windows\\CurrentVersion\\SharedDLLs"), "DLL condivisa", |n, _| is_inside(n, dir));
        values_where(s, hive, &format!("{root}\\Microsoft\\Windows\\CurrentVersion\\Installer\\Folders"), "Cartella dell'installer", |n, _| is_inside(n, dir));
        let ap = format!("{root}\\Microsoft\\Windows\\CurrentVersion\\App Paths");
        if let Some(k) = open_key(hive, &ap) {
            let subs: Vec<String> = k.enum_keys().flatten().collect();
            for sub in subs {
                if let Ok(sk) = k.open_subkey(&sub) {
                    let d: String = sk.get_value("").unwrap_or_default();
                    let p: String = sk.get_value("Path").unwrap_or_default();
                    if mentions_dir(&d, dir) || is_inside(&p, dir) {
                        s.push(Kind::RegKey, hive, &format!("{ap}\\{sub}"), "", "Percorso applicazione", true);
                    }
                }
            }
        }
        // Tracing keys named after the program's executables
        let tr = format!("{root}\\Microsoft\\Tracing");
        if let Some(k) = open_key(hive, &tr) {
            let subs: Vec<String> = k.enum_keys().flatten().collect();
            for sub in subs {
                let low = sub.to_lowercase();
                if exes.iter().any(|e| {
                    let stem = e.trim_end_matches(".exe");
                    low == format!("{stem}_rasapi32") || low == format!("{stem}_rasmancs")
                }) {
                    s.push(Kind::RegKey, hive, &format!("{tr}\\{sub}"), "", "Traccia di rete", true);
                }
            }
        }
    }
    values_where(s, "HKCU", "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache", "Cache nomi programma", |n, _| is_inside(n.split(".FriendlyAppName").next().unwrap_or(n).split(".ApplicationCompany").next().unwrap_or(n), dir));
    values_where(s, "HKCU", "Software\\Microsoft\\Windows NT\\CurrentVersion\\AppCompatFlags\\Compatibility Assistant\\Store", "Compatibilità programma", |n, _| is_inside(n, dir));
    values_where(s, "HKLM", "SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy\\FirewallRules", "Regola firewall", |_, d| {
        d.split('|').any(|part| part.strip_prefix("App=").map(|a| is_inside(a, dir)).unwrap_or(false))
    });
}

fn services_and_com(s: &mut Scan, dir: &str) {
    if let Some(k) = open_key("HKLM", "SYSTEM\\CurrentControlSet\\Services") {
        let subs: Vec<String> = k.enum_keys().flatten().collect();
        for sub in subs {
            if let Ok(sk) = k.open_subkey(&sub) {
                let img: String = sk.get_value("ImagePath").unwrap_or_default();
                if mentions_dir(&img, dir) {
                    s.push(Kind::Service, "HKLM", &sub, "", "Servizio che avvia un file del programma", true);
                }
            }
        }
    }
    for (hive, root) in [
        ("HKLM", "SOFTWARE\\Classes\\CLSID"),
        ("HKLM", "SOFTWARE\\WOW6432Node\\Classes\\CLSID"),
        ("HKCU", "Software\\Classes\\CLSID"),
    ] {
        let Some(k) = open_key(hive, root) else { continue };
        let subs: Vec<String> = k.enum_keys().flatten().collect();
        for sub in subs {
            for server in ["InprocServer32", "LocalServer32"] {
                if let Ok(sk) = k.open_subkey(format!("{sub}\\{server}")) {
                    let d: String = sk.get_value("").unwrap_or_default();
                    if mentions_dir(&d, dir) {
                        s.push(Kind::RegKey, hive, &format!("{root}\\{sub}"), "", "Componente COM registrato", true);
                    }
                }
            }
        }
    }
}

fn base_folders() -> Vec<String> {
    let ad = env("APPDATA");
    let la = env("LOCALAPPDATA");
    let up = env("USERPROFILE");
    let drive = env("SystemDrive");
    vec![
        ad.clone(),
        format!("{drive}\\Users\\Default\\AppData\\Roaming"),
        la.clone(),
        format!("{la}\\Programs"),
        format!("{up}\\AppData\\LocalLow"),
        env("ProgramData"),
        env("TEMP"),
    ]
}

/// More than 100 entries: listed but not ticked (0x7176c4 gives up at 101).
fn small_enough(p: &Path) -> bool {
    std::fs::read_dir(p).map(|rd| rd.take(101).count() <= 100).unwrap_or(false)
}

fn files_by_name(s: &mut Scan) {
    let fp = s.fp;
    for base in base_folders() {
        if base.trim().is_empty() {
            continue;
        }
        let b = Path::new(&base);
        for n in &fp.names {
            let p = b.join(n);
            if p.is_dir() {
                let ok = small_enough(&p);
                let note = if ok { "Cartella dati con il nome del programma" } else { "Cartella con il nome del programma (molti file: controlla)" };
                s.push(Kind::Folder, "", &p.to_string_lossy(), "", note, ok);
            }
        }
        if let Some(pb) = &fp.publisher {
            let pp = b.join(pb);
            if pp.is_dir() {
                let children: Vec<String> = std::fs::read_dir(&pp)
                    .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect())
                    .unwrap_or_default();
                let mut all_ours = true;
                for c in &children {
                    if fp.names.iter().any(|n| n.eq_ignore_ascii_case(c)) {
                        s.push(Kind::Folder, "", &pp.join(c).to_string_lossy(), "", "Cartella del programma sotto l'editore", true);
                    } else {
                        all_ours = false;
                    }
                }
                if all_ours {
                    s.push(Kind::Folder, "", &pp.to_string_lossy(), "", "Cartella dell'editore (resta vuota)", true);
                }
            }
        }
    }
    // user ".name" folders (0x71a070)
    let up = env("USERPROFILE");
    for n in fp.names.iter().chain(fp.publisher.iter()) {
        let p = Path::new(&up).join(format!(".{}", n.to_lowercase().replace(' ', "")));
        if p.is_dir() {
            s.push(Kind::Folder, "", &p.to_string_lossy(), "", "Cartella utente del programma", true);
        }
    }
    // Start Menu folders named like the program
    for sm in start_menus() {
        for n in fp.names.iter().chain(fp.publisher.iter()) {
            let p = Path::new(&sm).join(n);
            if p.is_dir() {
                s.push(Kind::Folder, "", &p.to_string_lossy(), "", "Cartella del menu Start", true);
            }
        }
    }
}

fn start_menus() -> Vec<String> {
    vec![
        format!("{}\\Microsoft\\Windows\\Start Menu\\Programs", env("APPDATA")),
        format!("{}\\Microsoft\\Windows\\Start Menu\\Programs", env("ProgramData")),
    ]
}

fn desktop_dir() -> String {
    open_key("HKCU", "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Shell Folders")
        .and_then(|k| k.get_value::<String, _>("Desktop").ok())
        .unwrap_or_else(|| format!("{}\\Desktop", env("USERPROFILE")))
}

/// A .lnk/.url points into `dir` when its bytes mention the folder (ANSI or UTF-16).
fn link_points_into(file: &Path, dir: &str) -> bool {
    let Ok(bytes) = std::fs::read(file) else { return false };
    if bytes.len() > 512 * 1024 {
        return false;
    }
    let ansi: String = bytes.iter().map(|&b| if b.is_ascii() && b != 0 { b as char } else { ' ' }).collect();
    let u16s: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let wide = String::from_utf16_lossy(&u16s).replace('\0', " ");
    mentions_dir(&ansi, dir) || mentions_dir(&wide, dir)
}

fn shortcuts(s: &mut Scan, dir: &str) {
    // 5 places, as in the original (0x719110 called 5x)
    let places = vec![
        (start_menus()[0].clone(), true),
        (start_menus()[1].clone(), true),
        (format!("{}\\Microsoft\\Internet Explorer\\Quick Launch", env("APPDATA")), true),
        (desktop_dir(), false),
        (format!("{}\\Desktop", env("PUBLIC")), false),
    ];
    for (place, deep) in places {
        let mut stack = vec![(PathBuf::from(place), 0usize)];
        while let Some((d, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    if deep && depth < 4 {
                        stack.push((p, depth + 1));
                    }
                    continue;
                }
                let ext = p.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                if (ext == "lnk" || ext == "url") && link_points_into(&p, dir) {
                    s.push(Kind::File, "", &p.to_string_lossy(), "", "Collegamento al programma", true);
                }
            }
        }
    }
}

fn prefetch(s: &mut Scan) {
    let dir = PathBuf::from(format!("{}\\Prefetch", env("SystemRoot")));
    let Ok(rd) = std::fs::read_dir(&dir) else { return };
    let exes: Vec<String> = s.fp.exes.iter().map(|e| e.to_uppercase()).collect();
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_uppercase();
        if exes.iter().any(|x| n.starts_with(&format!("{x}-")) && n.ends_with(".PF")) {
            s.push(Kind::File, "", &e.path().to_string_lossy(), "", "Dati Prefetch del programma", true);
        }
    }
}

fn tasks(s: &mut Scan, dir: &str) {
    let root = PathBuf::from(format!("{}\\System32\\Tasks", env("SystemRoot")));
    let mut stack = vec![root.clone()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let Ok(bytes) = std::fs::read(&p) else { continue };
            if bytes.len() > 256 * 1024 {
                continue; // "XML too more info skip"
            }
            let text = if bytes.starts_with(&[0xFF, 0xFE]) {
                let u: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                String::from_utf16_lossy(&u)
            } else {
                String::from_utf8_lossy(&bytes).to_string()
            };
            let cmd_hit = text
                .split("<Command>")
                .skip(1)
                .any(|c| mentions_dir(c.split("</Command>").next().unwrap_or(""), dir));
            if cmd_hit {
                let rel = p.strip_prefix(&root).map(|r| format!("\\{}", r.to_string_lossy())).unwrap_or_default();
                s.push(Kind::Task, "", &rel, "", "Attività che avvia un file del programma", true);
            }
        }
    }
}

/// A recorded item belongs to the program: inside its folder, or a path component
/// (file name without extension too) equals one of its names. Used to pre-tick logged items.
pub fn related_to(fp: &Fingerprint, path: &str) -> bool {
    if let Some(f) = &fp.folder {
        if is_inside(path, f) || mentions_dir(path, f) {
            return true;
        }
    }
    let names: Vec<String> = fp.names.iter().chain(fp.publisher.iter()).map(|n| n.to_lowercase()).collect();
    path.split(['\\', '/']).any(|c| {
        let c = c.to_lowercase();
        let stem = c.rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or_else(|| c.clone());
        names.iter().any(|n| *n == c || *n == stem)
    })
}

/// Drop items already covered by a parent folder or parent key in the list.
pub fn collapse(v: &mut Vec<Leftover>) {
    let folders: Vec<String> = v.iter().filter(|l| l.kind == Kind::Folder).map(|l| l.path.clone()).collect();
    let keys: Vec<(String, String)> = v.iter().filter(|l| l.kind == Kind::RegKey).map(|l| (l.hive.clone(), l.path.clone())).collect();
    v.retain(|l| match l.kind {
        Kind::Folder | Kind::File => !folders.iter().any(|f| norm(f) != norm(&l.path) && is_inside(&l.path, f)),
        Kind::RegKey => !keys.iter().any(|(h, k)| *h == l.hive && norm(k) != norm(&l.path) && is_inside(&l.path, k)),
        Kind::RegValue => !keys.iter().any(|(h, k)| *h == l.hive && is_inside(&l.path, k)),
        _ => true,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publisher_rules() {
        assert_eq!(publisher_folder("Acme Software GmbH").as_deref(), Some("Acme"));
        assert_eq!(publisher_folder("Foo Co.,Ltd.").as_deref(), None); // "Foo" too short
        assert_eq!(publisher_folder("Microsoft Corporation"), None);
        assert_eq!(publisher_folder("Windows"), None);
        assert_eq!(publisher_folder("VideoLAN").as_deref(), Some("VideoLAN"));
    }
    #[test]
    fn version_strip() {
        assert_eq!(name_without_version("7-Zip 23.01 (x64)"), "7-Zip");
        assert_eq!(name_without_version("Notepad++ (64-bit x64)"), "Notepad++");
        assert_eq!(name_without_version("VLC media player"), "VLC media player");
    }
    #[test]
    fn protected_names_not_usable() {
        assert!(!usable_name("Microsoft"));
        assert!(!usable_name("abc"));
        assert!(usable_name("Audacity"));
    }
}

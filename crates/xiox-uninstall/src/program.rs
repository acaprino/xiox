//! What is installed: the desktop programs of the Uninstall keys (HKLM in both views, HKCU) and
//! the apps of the Microsoft Store ([`crate::store`]), as one kind of [`Program`].

use crate::names;
use crate::paths::{folder_of_command, folder_of_icon, is_inside};
use crate::registry::{Hive, Registry};
use serde::{Deserialize, Serialize};

pub const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
pub const UNINSTALL32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

/// Where a program comes from, and what its own removal needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// A desktop program: its Uninstall key and its uninstaller.
    Desktop {
        hive: Hive,
        /// The key's path under the hive.
        key_path: String,
        key_name: String,
        uninstall: String,
        quiet_uninstall: String,
        display_icon: String,
        msi: bool,
    },
    /// A Store (MSIX/AppX) package, removed by Windows' package manager.
    Store {
        full_name: String,
        family_name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    pub publisher: String,
    pub version: String,
    /// `YYYYMMDD` as the Uninstall key stores it; empty when unknown.
    pub install_date: String,
    /// Bytes, as the program declares them (Store apps: unknown, 0).
    pub size: u64,
    /// Where it is installed, as declared.
    pub location: String,
    /// A system component or a system app: listed only on request.
    pub system: bool,
    pub source: Source,
}

impl Program {
    /// A stable id: the Uninstall key (`HKLM\SOFTWARE\…\Uninstall\Foo`) or `store:<full name>`.
    pub fn id(&self) -> String {
        match &self.source {
            Source::Desktop { hive, key_path, .. } => format!("{}\\{key_path}", hive.name()),
            Source::Store { full_name, .. } => format!("store:{full_name}"),
        }
    }

    pub fn is_store(&self) -> bool {
        matches!(self.source, Source::Store { .. })
    }

    /// The program's folder: `InstallLocation`, then the folder of `DisplayIcon`, then that of the
    /// uninstaller. A Store app's folder is Windows' (WindowsApps): it has none of its own here.
    pub fn folder(&self) -> Option<String> {
        let Source::Desktop {
            display_icon,
            uninstall,
            ..
        } = &self.source
        else {
            return None;
        };
        let loc = self.location.trim().trim_matches('"').trim();
        if !loc.is_empty() && loc.contains('\\') {
            return Some(loc.trim_end_matches('\\').to_string());
        }
        folder_of_icon(display_icon).or_else(|| folder_of_command(uninstall))
    }

    /// `YYYY-MM-DD`, or empty.
    pub fn date_display(&self) -> String {
        let d = self.install_date.trim();
        if d.len() == 8 && d.chars().all(|c| c.is_ascii_digit()) {
            format!("{}-{}-{}", &d[0..4], &d[4..6], &d[6..8])
        } else {
            String::new()
        }
    }

    /// The names the program is searched by.
    pub fn search_names(&self) -> Vec<String> {
        let plain = names::without_version(&self.name);
        let mut candidates: Vec<String> = vec![self.name.clone(), plain];
        match &self.source {
            Source::Desktop { key_name, .. } => {
                if let Some(k) = names::key_name(key_name) {
                    candidates.push(k.to_string());
                }
                if let Some(f) = self.folder() {
                    candidates.push(crate::paths::last_name(&f).to_string());
                }
            }
            Source::Store { family_name, .. } => {
                if let Some((name, _)) = family_name.split_once('_') {
                    candidates.push(name.to_string());
                }
            }
        }
        names::search_names(candidates.iter().map(String::as_str))
    }
}

fn number(reg: &dyn Registry, hive: Hive, path: &str, name: &str) -> u64 {
    reg.value(hive, path, name)
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0)
}

/// The desktop programs, sorted by name, each once (the same name, version and publisher in two
/// places is one program). System components, updates and child entries only with `include_system`.
pub fn desktop_programs(reg: &dyn Registry, include_system: bool) -> Vec<Program> {
    let mut out = registrations(reg, include_system);
    sort_and_merge(&mut out);
    out
}

/// Visit the identity fields only. Sentinel does this frequently, even on an idle PC.
pub(crate) fn visit_desktop(
    reg: &dyn Registry,
    mut visit: impl FnMut(Hive, &str, &str, &str, &str),
) {
    for (hive, base) in [
        (Hive::Hklm, UNINSTALL),
        (Hive::Hklm, UNINSTALL32),
        (Hive::Hkcu, UNINSTALL),
    ] {
        for sub in reg.subkeys(hive, base).unwrap_or_default() {
            let path = format!("{base}\\{sub}");
            let get = |n: &str| reg.value(hive, &path, n).unwrap_or_default();
            let name = get("DisplayName");
            let uninstall = get("UninstallString");
            if name.trim().is_empty() || uninstall.trim().is_empty() {
                continue;
            }
            visit(hive, &path, &sub, name.trim(), &uninstall);
        }
    }
}

/// Keep every location for shared-folder checks, including duplicate registrations
/// and system components hidden in the list.
pub fn registrations(reg: &dyn Registry, include_system: bool) -> Vec<Program> {
    let mut out = Vec::new();
    visit_desktop(reg, |hive, path, sub, name, uninstall| {
        let get = |n: &str| reg.value(hive, path, n).unwrap_or_default();
        let system = number(reg, hive, path, "SystemComponent") == 1
            || !get("ParentKeyName").is_empty()
            || !get("ReleaseType").is_empty();
        if system && !include_system {
            return;
        }
        out.push(Program {
            name: name.to_owned(),
            publisher: get("Publisher").trim().to_string(),
            version: get("DisplayVersion").trim().to_string(),
            install_date: get("InstallDate").trim().to_string(),
            size: number(reg, hive, path, "EstimatedSize") * 1024,
            location: get("InstallLocation"),
            system,
            source: Source::Desktop {
                hive,
                key_path: path.to_owned(),
                key_name: sub.to_owned(),
                quiet_uninstall: get("QuietUninstallString"),
                display_icon: get("DisplayIcon"),
                msi: number(reg, hive, path, "WindowsInstaller") == 1,
                uninstall: uninstall.to_owned(),
            },
        });
    });
    out
}

/// Sorted by name; the same name, version and publisher twice is kept once.
pub fn sort_and_merge(v: &mut Vec<Program>) {
    v.sort_by_key(|p| (p.name.to_lowercase(), p.id()));
    v.dedup_by(|a, b| a.name == b.name && a.version == b.version && a.publisher == b.publisher);
}

/// The desktop program's Uninstall key is still there (its uninstaller did not remove it).
pub fn key_still_there(reg: &dyn Registry, p: &Program) -> bool {
    match &p.source {
        Source::Desktop { hive, key_path, .. } => reg.exists(*hive, key_path),
        Source::Store { .. } => false,
    }
}

/// Other installed programs with an equal, nested or parent directory. The
/// deep scan of `me` would take their files too.
pub fn sharing(dir: &str, me: &Program, all: &[Program]) -> Vec<String> {
    all.iter()
        .filter(|p| !p.id().eq_ignore_ascii_case(&me.id()))
        .filter(|p| {
            p.folder()
                .is_some_and(|f| is_inside(&f, dir) || is_inside(dir, &f))
        })
        .map(|p| p.name.clone())
        .collect()
}

/// The command that removes a desktop program: the quiet one when asked and declared; an MSI
/// entry switched from `/I` (repair) to `/X` (remove), with `/qb` when quiet.
pub fn uninstall_command(p: &Program, quiet: bool) -> Option<String> {
    let Source::Desktop {
        uninstall,
        quiet_uninstall,
        ..
    } = &p.source
    else {
        return None;
    };
    if quiet && !quiet_uninstall.trim().is_empty() {
        return Some(quiet_uninstall.trim().to_string());
    }
    let s = uninstall.trim().to_string();
    let low = s.to_lowercase();
    if low.contains("msiexec") {
        let fixed = s
            .replace("/I{", "/X{")
            .replace("/i{", "/X{")
            .replace("/I {", "/X {")
            .replace("/i {", "/X {");
        if quiet && !low.contains("/q") {
            return Some(format!("{fixed} /qb"));
        }
        return Some(fixed);
    }
    Some(s)
}

/// Today as `YYYYMMDD` (UTC), for "installed in the last days".
pub fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    yyyymmdd(secs / 86_400)
}

/// The civil date of a day count since 1970-01-01, as `YYYYMMDD`.
pub fn yyyymmdd(days: u64) -> String {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}")
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A desktop program installed in `folder`, with its Uninstall key under HKLM.
    pub fn desktop(name: &str, publisher: &str, folder: &str) -> Program {
        Program {
            name: name.into(),
            publisher: publisher.into(),
            version: "1.0".into(),
            install_date: "20261201".into(),
            size: 0,
            location: folder.into(),
            system: false,
            source: Source::Desktop {
                hive: Hive::Hklm,
                key_path: format!("{UNINSTALL}\\{name}_is1"),
                key_name: format!("{name}_is1"),
                uninstall: format!("\"{folder}\\unins000.exe\""),
                quiet_uninstall: String::new(),
                display_icon: String::new(),
                msi: false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::desktop;
    use super::*;
    use crate::registry::MemRegistry;

    fn uninstall_keys() -> MemRegistry {
        MemRegistry::new()
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL}\7-Zip"),
                "DisplayName",
                "7-Zip 23.01 (x64)",
            )
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL}\7-Zip"),
                "UninstallString",
                r#""C:\Program Files\7-Zip\Uninstall.exe""#,
            )
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL}\7-Zip"),
                "Publisher",
                "Igor Pavlov",
            )
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL}\7-Zip"),
                "EstimatedSize",
                "5800",
            )
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL}\{{AC76BA86}}"),
                "DisplayName",
                "Reader",
            )
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL}\{{AC76BA86}}"),
                "UninstallString",
                "MsiExec.exe /I{AC76BA86}",
            )
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL}\{{AC76BA86}}"),
                "WindowsInstaller",
                "1",
            )
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL32}\KB1"),
                "DisplayName",
                "Update for Foo",
            )
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL32}\KB1"),
                "UninstallString",
                "x.exe",
            )
            .with_value(
                Hive::Hklm,
                &format!(r"{UNINSTALL32}\KB1"),
                "ParentKeyName",
                "Foo",
            )
            .with_value(
                Hive::Hkcu,
                &format!(r"{UNINSTALL}\NoUninstaller"),
                "DisplayName",
                "Half",
            )
            .with_value(
                Hive::Hkcu,
                &format!(r"{UNINSTALL}\Tool"),
                "DisplayName",
                "Tool",
            )
            .with_value(
                Hive::Hkcu,
                &format!(r"{UNINSTALL}\Tool"),
                "UninstallString",
                r"C:\Users\me\AppData\Local\Tool\unins.exe /x",
            )
    }

    #[test]
    fn the_uninstall_keys_are_the_desktop_programs() {
        let reg = uninstall_keys();
        let shown: Vec<(String, String)> = desktop_programs(&reg, false)
            .iter()
            .map(|p| (p.name.clone(), p.folder().unwrap_or_default()))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "7-Zip 23.01 (x64)".to_string(),
                    r"C:\Program Files\7-Zip".to_string()
                ),
                ("Reader".to_string(), String::new()),
                (
                    "Tool".to_string(),
                    r"C:\Users\me\AppData\Local\Tool".to_string()
                ),
            ]
        );
        assert_eq!(
            desktop_programs(&reg, true).len(),
            4,
            "the update is a system entry"
        );
        let zip = &desktop_programs(&reg, false)[0];
        assert_eq!(zip.size, 5800 * 1024);
        assert_eq!(zip.search_names(), ["7-Zip 23.01 (x64)", "7-Zip"]);
    }

    #[test]
    fn msi_entries_are_removed_not_repaired() {
        let reg = uninstall_keys();
        let reader = desktop_programs(&reg, false)
            .into_iter()
            .find(|p| p.name == "Reader")
            .unwrap();
        assert_eq!(
            uninstall_command(&reader, false).as_deref(),
            Some("MsiExec.exe /X{AC76BA86}")
        );
        assert_eq!(
            uninstall_command(&reader, true).as_deref(),
            Some("MsiExec.exe /X{AC76BA86} /qb")
        );
        let mut spaced = reader;
        if let Source::Desktop { uninstall, .. } = &mut spaced.source {
            *uninstall = "MsiExec.exe /i {AC76BA86}".into();
        }
        assert_eq!(
            uninstall_command(&spaced, false).as_deref(),
            Some("MsiExec.exe /X {AC76BA86}")
        );
    }

    #[test]
    fn a_folder_inside_another_programs_folder_is_shared() {
        let suite = desktop("Suite", "Acme", r"C:\Acme");
        let tool = desktop("Suite Tool", "Acme", r"C:\Acme\Tool");
        let other = desktop("Other", "Else", r"C:\Acme2");
        let all = vec![suite.clone(), tool, other];
        assert_eq!(sharing(r"C:\Acme", &suite, &all), ["Suite Tool"]);
    }

    #[test]
    fn day_counts_become_civil_dates() {
        assert_eq!(yyyymmdd(0), "19700101");
        assert_eq!(yyyymmdd(20_797), "20261210");
        assert_eq!(yyyymmdd(11_016), "20000229");
    }
}

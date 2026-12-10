//! Installed programs, read from the Uninstall keys (HKLM 64/32-bit, HKCU) — as in 0x702b34.

use crate::util::{folder_of_command, norm};
use serde::{Deserialize, Serialize};
use winreg::RegKey;
use winreg::enums::*;

pub const UNINSTALL: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
pub const UNINSTALL32: &str = "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub install_date: String, // YYYYMMDD as stored
    pub size_kb: u64,
    pub install_location: String,
    pub display_icon: String,
    pub uninstall_string: String,
    pub quiet_uninstall_string: String,
    pub hive: String, // "HKLM" or "HKCU"
    pub key_path: String, // full path under the hive
    pub key_name: String,
    pub msi: bool,
}

impl Program {
    /// InstallLocation, then the DisplayIcon folder, then the UninstallString folder (0x702b34).
    pub fn folder(&self) -> Option<String> {
        let loc = self.install_location.trim().trim_matches('"').trim();
        if !loc.is_empty() && loc.contains('\\') {
            return Some(loc.trim_end_matches('\\').to_string());
        }
        if let Some(f) = folder_of_command(&self.display_icon) {
            return Some(f);
        }
        folder_of_command(&self.uninstall_string)
    }

    pub fn id(&self) -> String {
        format!("{}\\{}", self.hive, self.key_path)
    }

    pub fn date_display(&self) -> String {
        let d = self.install_date.trim();
        if d.len() == 8 && d.chars().all(|c| c.is_ascii_digit()) {
            format!("{}/{}/{}", &d[6..8], &d[4..6], &d[0..4])
        } else {
            String::new()
        }
    }

    pub fn install_days_ago(&self) -> Option<i64> {
        let d = self.install_date.trim();
        let date = chrono::NaiveDate::parse_from_str(d, "%Y%m%d").ok()?;
        Some((chrono::Local::now().date_naive() - date).num_days())
    }
}

fn read_str(k: &RegKey, name: &str) -> String {
    k.get_value::<String, _>(name).unwrap_or_default()
}

fn read_u32(k: &RegKey, name: &str) -> u64 {
    k.get_value::<u32, _>(name).map(|v| v as u64).unwrap_or(0)
}

pub fn list_programs(include_system: bool) -> Vec<Program> {
    let mut out: Vec<Program> = vec![];
    let sources = [
        (HKEY_LOCAL_MACHINE, "HKLM", UNINSTALL),
        (HKEY_LOCAL_MACHINE, "HKLM", UNINSTALL32),
        (HKEY_CURRENT_USER, "HKCU", UNINSTALL),
    ];
    for (hk, hname, path) in sources {
        let root = RegKey::predef(hk);
        let Ok(base) = root.open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY) else { continue };
        for sub in base.enum_keys().flatten() {
            let Ok(k) = base.open_subkey_with_flags(&sub, KEY_READ | KEY_WOW64_64KEY) else { continue };
            let name = read_str(&k, "DisplayName");
            let uninstall = read_str(&k, "UninstallString");
            if name.trim().is_empty() || uninstall.trim().is_empty() {
                continue;
            }
            let system = read_u32(&k, "SystemComponent") == 1
                || !read_str(&k, "ParentKeyName").is_empty()
                || !read_str(&k, "ReleaseType").is_empty();
            if system && !include_system {
                continue;
            }
            out.push(Program {
                name: name.trim().to_string(),
                publisher: read_str(&k, "Publisher").trim().to_string(),
                version: read_str(&k, "DisplayVersion"),
                install_date: read_str(&k, "InstallDate"),
                size_kb: read_u32(&k, "EstimatedSize"),
                install_location: read_str(&k, "InstallLocation"),
                display_icon: read_str(&k, "DisplayIcon"),
                uninstall_string: uninstall,
                quiet_uninstall_string: read_str(&k, "QuietUninstallString"),
                hive: hname.to_string(),
                key_path: format!("{path}\\{sub}"),
                key_name: sub.clone(),
                msi: read_u32(&k, "WindowsInstaller") == 1,
            });
        }
    }
    // same program listed in two places: keep one
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out.dedup_by(|a, b| a.name == b.name && a.version == b.version && a.publisher == b.publisher);
    out
}

/// The uninstall entry is still there (program not removed).
pub fn still_installed(p: &Program) -> bool {
    let hk = if p.hive == "HKCU" { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE };
    RegKey::predef(hk)
        .open_subkey_with_flags(&p.key_path, KEY_READ | KEY_WOW64_64KEY)
        .is_ok()
}

/// Other installed programs whose folder sits inside `dir` ("CheckSameLocationSoft", 0x702b34).
pub fn programs_sharing(dir: &str, me: &Program, all: &[Program]) -> Vec<String> {
    let mut v = vec![];
    for p in all {
        if p.name == me.name || p.id() == me.id() {
            continue;
        }
        if let Some(f) = p.folder() {
            if crate::util::is_inside(&f, dir) || norm(&f) == norm(dir) {
                v.push(p.name.clone());
            }
        }
    }
    v
}

/// Command that removes the program: MSI entries are switched from /I to /X.
pub fn uninstall_command(p: &Program, quiet: bool) -> String {
    if quiet && !p.quiet_uninstall_string.trim().is_empty() {
        return p.quiet_uninstall_string.clone();
    }
    let s = p.uninstall_string.trim().to_string();
    let low = s.to_lowercase();
    if low.contains("msiexec") {
        let fixed = s.replace("/I{", "/X{").replace("/i{", "/X{");
        if quiet && !low.contains("/q") {
            return format!("{fixed} /qb");
        }
        return fixed;
    }
    s
}

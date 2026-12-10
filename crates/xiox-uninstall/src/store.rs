//! The apps of the Microsoft Store: MSIX/AppX packages, listed and removed by Windows' package
//! manager (PowerShell's `Get-AppxPackage` and `Remove-AppxPackage`), and what a removed package
//! leaves behind for the user: its data folder, its execution alias, its container's registry keys
//! and its firewall rules.
//!
//! Frameworks (runtimes other apps need), resource packages and the parts of Windows that cannot
//! be removed are never offered.

use crate::leftover::{Kind, Leftover};
use crate::paths::text;
use crate::places::Places;
use crate::program::{Program, Source};
use crate::registry::{Hive, Registry};
use serde::Deserialize;

/// The per-user package repository: a key per installed package (full name), with its display name.
pub const PACKAGES: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
const APP_CONTAINER: &str =
    r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer";
const SYSTEM_APP_DATA: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";
const FIREWALL_RULES: [&str; 2] = [
    r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules",
    r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\RestrictedServices\AppIso\FirewallRules",
];

/// One package as `Get-AppxPackage` describes it (the fields the list script selects).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Package {
    pub name: String,
    pub full_name: String,
    pub family: String,
    pub publisher: String,
    pub version: String,
    pub location: String,
    /// `None`, `Developer`, `Enterprise`, `Store` or `System`.
    pub signature: String,
    pub non_removable: bool,
    pub framework: bool,
}

/// The PowerShell that lists the user's main packages as JSON (an array, also of one).
pub const LIST_SCRIPT: &str = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; \
ConvertTo-Json -Compress -InputObject @(Get-AppxPackage -PackageTypeFilter Main | ForEach-Object { \
[pscustomobject]@{ Name=$_.Name; FullName=$_.PackageFullName; Family=$_.PackageFamilyName; \
Publisher=$_.Publisher; Version=\"$($_.Version)\"; Location=$_.InstallLocation; \
Signature=\"$($_.SignatureKind)\"; NonRemovable=[bool]$_.NonRemovable; Framework=[bool]$_.IsFramework } })";

/// The packages in the list script's output (an array, or one object). Unreadable text: none.
pub fn parse_packages(json: &str) -> Vec<Package> {
    let json = json.trim().trim_start_matches('\u{feff}');
    if json.starts_with('{') {
        return serde_json::from_str::<Package>(json)
            .map(|p| vec![p])
            .unwrap_or_default();
    }
    serde_json::from_str(json).unwrap_or_default()
}

/// A package name as Windows writes it: letters, digits, `.`, `_`, `-` and `~` only. Anything else
/// never reaches a command line.
pub fn valid_full_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 256
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_~".contains(c))
}

/// The organisation of a publisher's distinguished name (`CN=…, O=Acme Ltd, …`), else its common name.
pub fn publisher_name(dn: &str) -> String {
    let field = |key: &str| {
        dn.split(',').map(str::trim).find_map(|part| {
            part.strip_prefix(key)
                .map(|v| v.trim_matches('"').trim().to_string())
        })
    };
    field("O=")
        .or_else(|| field("CN="))
        .unwrap_or_else(|| dn.trim().to_string())
}

/// A readable name out of a package name: `Microsoft.WindowsCalculator` is `Windows Calculator`.
pub fn readable_name(package: &str) -> String {
    let last = package.rsplit('.').next().unwrap_or(package);
    let mut out = String::new();
    let chars: Vec<char> = last.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
        if i > 0
            && c.is_uppercase()
            && (chars[i - 1].is_lowercase() || next_lower && chars[i - 1].is_uppercase())
        {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// The package as a program, if it may be offered: not a framework, and not a part of Windows
/// (system-signed, non-removable or in `SystemApps`) unless `include_system`.
pub fn to_program(
    p: &Package,
    display_name: Option<String>,
    include_system: bool,
) -> Option<Program> {
    if p.framework || !valid_full_name(&p.full_name) || p.family.is_empty() {
        return None;
    }
    let system = p.non_removable
        || p.signature.eq_ignore_ascii_case("System")
        || p.location.to_lowercase().contains("\\systemapps\\");
    if system && !include_system {
        return None;
    }
    let name = display_name
        .filter(|n| !n.trim().is_empty() && !n.starts_with("ms-resource:") && !n.starts_with("@{"))
        .unwrap_or_else(|| readable_name(&p.name));
    Some(Program {
        name: name.trim().to_string(),
        publisher: publisher_name(&p.publisher),
        version: p.version.clone(),
        install_date: String::new(),
        size: 0,
        location: p.location.clone(),
        system,
        source: Source::Store {
            full_name: p.full_name.clone(),
            family_name: p.family.clone(),
        },
    })
}

/// The indirect string Windows resolves into a package's display name: the repository's own value
/// when it is one already (`@{…}`), or the `ms-resource:` of the manifest made into one.
pub fn indirect_name(full_name: &str, package_name: &str, value: &str) -> Option<String> {
    let v = value.trim();
    if v.starts_with("@{") {
        return Some(v.to_string());
    }
    let id = v.strip_prefix("ms-resource:")?;
    let uri = if id.starts_with("//") {
        format!("ms-resource:{id}")
    } else if id.contains('/') {
        format!(
            "ms-resource://{package_name}/{}",
            id.trim_start_matches('/')
        )
    } else {
        format!("ms-resource://{package_name}/resources/{id}")
    };
    Some(format!("@{{{full_name}?{uri}}}"))
}

/// The display name the repository has for a package, resolved; `None` when it has none.
pub fn display_name(reg: &dyn Registry, p: &Package) -> Option<String> {
    let raw = reg.value(
        Hive::Hkcu,
        &format!("{PACKAGES}\\{}", p.full_name),
        "DisplayName",
    )?;
    match indirect_name(&p.full_name, &p.name, &raw) {
        Some(indirect) => crate::system::load_indirect_string(&indirect),
        None => Some(raw),
    }
}

/// The user's Store apps (the system ones too with `include_system`), sorted by name.
pub fn store_programs(reg: &dyn Registry, include_system: bool) -> Result<Vec<Program>, String> {
    let packages = list_packages()?;
    let mut out: Vec<Program> = packages
        .iter()
        .filter_map(|p| to_program(p, display_name(reg, p), include_system))
        .collect();
    crate::program::sort_and_merge(&mut out);
    Ok(out)
}

/// The user's main packages, from PowerShell.
pub fn list_packages() -> Result<Vec<Package>, String> {
    let (ok, output) = crate::system::powershell(LIST_SCRIPT);
    if !ok {
        return Err(first_line(
            &output,
            "Windows could not list the Store apps.",
        ));
    }
    Ok(parse_packages(&output))
}

/// The package (any version) of this family is still installed for the user.
pub fn family_installed(family: &str) -> Result<bool, String> {
    Ok(list_packages()?
        .iter()
        .any(|p| p.family.eq_ignore_ascii_case(family)))
}

/// Removes the package for the signed-in user, through Windows' package manager.
pub fn remove_package(full_name: &str) -> Result<(), String> {
    if !valid_full_name(full_name) {
        return Err("That is not a package name.".into());
    }
    let script = format!(
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8; try {{ Remove-AppxPackage -Package '{full_name}' -ErrorAction Stop }} \
         catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}"
    );
    let (ok, output) = crate::system::powershell(&script);
    if ok {
        Ok(())
    } else {
        Err(first_line(&output, "Windows could not remove the app."))
    }
}

fn first_line(output: &str, fallback: &str) -> String {
    output
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map_or_else(|| fallback.to_string(), str::to_string)
}

/// What a removed package of `family` left for the user: folders named after the family, the
/// container's keys (by family, and the mapping whose moniker is the family) and the firewall rules
/// of the family or of its container.
pub fn leftovers(reg: &dyn Registry, places: &Places, family: &str) -> Vec<Leftover> {
    let mut out = Vec::new();
    if family.is_empty() || !valid_full_name(family) {
        return out;
    }
    for (dir, note) in [
        (
            places.local_app_data.join("Packages").join(family),
            "App data folder",
        ),
        (
            places
                .local_app_data
                .join("Microsoft")
                .join("WindowsApps")
                .join(family),
            "App execution alias",
        ),
        (
            places.program_data.join("Packages").join(family),
            "App data shared by its users",
        ),
    ] {
        if dir.is_dir() && !places.local_app_data.as_os_str().is_empty() {
            let size = crate::clean::tree_size(&dir).0;
            out.push(Leftover {
                size,
                ..Leftover::file(Kind::Folder, &text(&dir), note)
            });
        }
    }
    let lower = family.to_lowercase();
    let storage = format!(r"{APP_CONTAINER}\Storage\{lower}");
    if reg.exists(Hive::Hkcu, &storage) {
        out.push(Leftover::key(
            Hive::Hkcu,
            &storage,
            "App container settings",
        ));
    }
    let app_data = format!(r"{SYSTEM_APP_DATA}\{family}");
    if reg.exists(Hive::Hkcu, &app_data) {
        out.push(Leftover::key(Hive::Hkcu, &app_data, "App system data"));
    }
    let mappings = format!(r"{APP_CONTAINER}\Mappings");
    let mut sids = Vec::new();
    for sid in reg.subkeys(Hive::Hkcu, &mappings).unwrap_or_default() {
        let key = format!(r"{mappings}\{sid}");
        if reg
            .value(Hive::Hkcu, &key, "Moniker")
            .is_some_and(|m| m.eq_ignore_ascii_case(family))
        {
            out.push(Leftover::key(Hive::Hkcu, &key, "App container identity"));
            sids.push(sid.to_lowercase());
        }
    }
    for rules in FIREWALL_RULES {
        for (name, data) in reg.values(Hive::Hklm, rules) {
            let fields: Vec<String> = data.split('|').map(str::to_lowercase).collect();
            let ours = fields.iter().any(|f| {
                f.strip_prefix("pfn=").is_some_and(|v| v == lower)
                    || f.strip_prefix("apppkgid=")
                        .is_some_and(|v| sids.iter().any(|s| s == v))
            });
            if ours {
                out.push(Leftover::reg_value(
                    Hive::Hklm,
                    rules,
                    &name,
                    "Firewall rule of the app",
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::testing::under;
    use crate::registry::MemRegistry;

    const LISTED: &str = r#"[
      {"Name":"Microsoft.WindowsCalculator","FullName":"Microsoft.WindowsCalculator_11.2405.2.0_x64__8wekyb3d8bbwe","Family":"Microsoft.WindowsCalculator_8wekyb3d8bbwe","Publisher":"CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond, S=Washington, C=US","Version":"11.2405.2.0","Location":"C:\\Program Files\\WindowsApps\\Microsoft.WindowsCalculator_11.2405.2.0_x64__8wekyb3d8bbwe","Signature":"Store","NonRemovable":false,"Framework":false},
      {"Name":"Microsoft.Windows.ShellExperienceHost","FullName":"Microsoft.Windows.ShellExperienceHost_10.0.1_neutral_neutral_cw5n1h2txyewy","Family":"Microsoft.Windows.ShellExperienceHost_cw5n1h2txyewy","Publisher":"CN=Microsoft Windows","Version":"10.0.1","Location":"C:\\Windows\\SystemApps\\ShellExperienceHost_cw5n1h2txyewy","Signature":"System","NonRemovable":true,"Framework":false},
      {"Name":"Microsoft.VCLibs.140.00","FullName":"Microsoft.VCLibs.140.00_14.0.33519.0_x64__8wekyb3d8bbwe","Family":"Microsoft.VCLibs.140.00_8wekyb3d8bbwe","Publisher":"CN=Microsoft Corporation","Version":"14.0","Location":"C:\\x","Signature":"Store","NonRemovable":false,"Framework":true},
      {"Name":"SpotifyAB.SpotifyMusic","FullName":"SpotifyAB.SpotifyMusic_1.2.3.0_x64__zpdnekdrzrea0","Family":"SpotifyAB.SpotifyMusic_zpdnekdrzrea0","Publisher":"CN=453637B3-4E12-4CDF-B0D3-2A3C863BF6EF","Version":"1.2.3.0","Location":"C:\\Program Files\\WindowsApps\\SpotifyAB.SpotifyMusic_1.2.3.0_x64__zpdnekdrzrea0","Signature":"Store","NonRemovable":false,"Framework":false}
    ]"#;

    #[test]
    fn the_listed_packages_become_programs_without_frameworks_or_windows() {
        let packages = parse_packages(LISTED);
        assert_eq!(packages.len(), 4);
        let shown: Vec<(String, String, bool)> = packages
            .iter()
            .filter_map(|p| to_program(p, None, true))
            .map(|p| (p.name, p.publisher, p.system))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "Windows Calculator".into(),
                    "Microsoft Corporation".into(),
                    false
                ),
                (
                    "Shell Experience Host".into(),
                    "Microsoft Windows".into(),
                    true
                ),
                (
                    "Spotify Music".into(),
                    "453637B3-4E12-4CDF-B0D3-2A3C863BF6EF".into(),
                    false
                ),
            ]
        );
        assert_eq!(
            packages
                .iter()
                .filter_map(|p| to_program(p, None, false))
                .count(),
            2
        );
        let one = parse_packages(
            &serde_json::to_string(&serde_json::from_str::<serde_json::Value>(LISTED).unwrap()[3])
                .unwrap(),
        );
        assert_eq!(
            one.len(),
            1,
            "PowerShell writes a single package as an object"
        );
        assert!(parse_packages("not json").is_empty());
    }

    #[test]
    fn a_resolved_display_name_wins_over_the_package_name() {
        let p = &parse_packages(LISTED)[3];
        assert_eq!(
            to_program(p, Some("Spotify".into()), false).unwrap().name,
            "Spotify"
        );
        assert_eq!(
            to_program(p, Some("ms-resource:AppName".into()), false)
                .unwrap()
                .name,
            "Spotify Music"
        );
    }

    #[test]
    fn manifest_resources_become_indirect_strings() {
        let full = "A.B_1.0.0.0_x64__abc";
        assert_eq!(
            indirect_name(full, "A.B", "ms-resource:AppName").as_deref(),
            Some("@{A.B_1.0.0.0_x64__abc?ms-resource://A.B/resources/AppName}")
        );
        assert_eq!(
            indirect_name(full, "A.B", "ms-resource:Res/Name").as_deref(),
            Some("@{A.B_1.0.0.0_x64__abc?ms-resource://A.B/Res/Name}")
        );
        assert_eq!(
            indirect_name(full, "A.B", "@{x?y}").as_deref(),
            Some("@{x?y}")
        );
        assert_eq!(indirect_name(full, "A.B", "Plain Name"), None);
    }

    #[test]
    fn only_package_names_reach_a_command_line() {
        assert!(valid_full_name(
            "SpotifyAB.SpotifyMusic_1.2.3.0_x64__zpdnekdrzrea0"
        ));
        assert!(!valid_full_name("x'; Remove-Item C:\\ -Recurse; '"));
        assert!(!valid_full_name(""));
    }

    #[test]
    fn a_removed_package_leaves_its_folders_keys_and_rules() {
        let root = crate::places::testing::root();
        let places = under(root.path());
        let family = "SpotifyAB.SpotifyMusic_zpdnekdrzrea0";
        std::fs::create_dir_all(
            places
                .local_app_data
                .join("Packages")
                .join(family)
                .join("LocalState"),
        )
        .unwrap();
        std::fs::write(
            places
                .local_app_data
                .join("Packages")
                .join(family)
                .join("LocalState")
                .join("a.db"),
            b"12345",
        )
        .unwrap();
        std::fs::create_dir_all(places.local_app_data.join("Packages").join("Other_123")).unwrap();
        let sid = "S-1-15-2-111";
        let reg = MemRegistry::new()
            .with_key(
                Hive::Hkcu,
                &format!(r"{APP_CONTAINER}\Storage\spotifyab.spotifymusic_zpdnekdrzrea0"),
            )
            .with_key(Hive::Hkcu, &format!(r"{APP_CONTAINER}\Storage\other_123"))
            .with_value(
                Hive::Hkcu,
                &format!(r"{APP_CONTAINER}\Mappings\{sid}"),
                "Moniker",
                "spotifyab.spotifymusic_zpdnekdrzrea0",
            )
            .with_value(
                Hive::Hkcu,
                &format!(r"{APP_CONTAINER}\Mappings\S-1-15-2-222"),
                "Moniker",
                "other_123",
            )
            .with_value(
                Hive::Hklm,
                FIREWALL_RULES[0],
                "{R1}",
                &format!("v2.30|Action=Allow|PFN={family}|Name=Spotify|"),
            )
            .with_value(
                Hive::Hklm,
                FIREWALL_RULES[1],
                "{R2}",
                &format!("v2.30|Action=Block|AppPkgId={sid}|"),
            )
            .with_value(
                Hive::Hklm,
                FIREWALL_RULES[0],
                "{R3}",
                "v2.30|Action=Allow|PFN=Other_123|",
            );
        let found: Vec<String> = leftovers(&reg, &places, family)
            .iter()
            .map(Leftover::display)
            .collect();
        assert_eq!(found.len(), 5, "{found:#?}");
        assert!(found[0].ends_with(family));
        assert!(found.iter().any(|f| f.ends_with(r"Mappings\S-1-15-2-111")));
        assert!(
            found.iter().any(|f| f.ends_with("→ {R1}"))
                && found.iter().any(|f| f.ends_with("→ {R2}"))
        );
        assert_eq!(leftovers(&reg, &places, family)[0].size, 5);
        assert!(leftovers(&reg, &places, "x;y").is_empty());
    }
}

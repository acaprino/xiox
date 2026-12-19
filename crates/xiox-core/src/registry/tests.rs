//! Registry decisions on synthetic values, without modifying Windows.
use super::*;
use entry::{Key, Value};
use winreg::RegValue;

struct FakeDisk;

impl Disk for FakeDisk {
    fn look(&self, path: &str) -> Seen {
        match path {
            r"C:\Live" => Seen::Folder,
            r"C:\Live\App.exe" => Seen::File,
            r"D:\Unknown" => Seen::Unknown,
            _ => Seen::Gone,
        }
    }

    fn twins(&self, _: &str) -> Vec<String> {
        vec![]
    }
}

fn judge() -> Judge<'static> {
    Judge { disk: &FakeDisk, windir: r"C:\Windows" }
}

fn string(s: &str) -> Value {
    let bytes = s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<_>>();
    RegValue { bytes: bytes.into(), vtype: REG_SZ }.into()
}

fn key(pairs: &[(&str, &str)]) -> Key {
    Key { values: pairs.iter().map(|(name, data)| (name.to_string(), string(data))).collect(), ..Key::default() }
}

fn registration(category: usize, key: Key) -> bool {
    let fix = Fix::DeleteKey { root: Root::Hklm, path: r"Software\Example".into() };
    diagnose(category, &fix, &Evidence::Key(key), &judge(), &|_| false).is_some()
}

#[test]
fn keep_critical_extensions_and_uncertain_associations() {
    let entry = Evidence::Value(string("Vendor.ProgId"));
    for (ext, missing, listed) in [
        (".example", true, true),
        (".example", false, false),
        (".exe", true, false),
        (".REG", true, false),
        (".lnk", true, false),
        (".msi", true, false),
        (".", true, false),
    ] {
        let fix = Fix::DeleteValue { root: Root::Hkcu, path: format!(r"Software\Classes\{ext}"), value: String::new() };
        assert_eq!(diagnose(1, &fix, &entry, &judge(), &|_| missing).is_some(), listed, "{ext}");
    }
}

#[test]
fn keep_installation_with_an_alternate_command_folder_or_uncertain_marker() {
    let uninstaller = ("UninstallString", r"C:\Gone\uninstall.exe");
    assert!(registration(8, key(&[uninstaller])));
    for field in [
        ("InstallLocation", r"C:\Live"),
        ("InstallLocation", r"D:\Unknown"),
        ("QuietUninstallString", r#""C:\Live\App.exe" --remove"#),
        ("DisplayIcon", r"C:\Live\App.exe,0"),
        ("ModifyPath", "msiexec /x"),
        ("WindowsInstaller", "unknown"),
        ("SystemComponent", "1"),
    ] {
        assert!(!registration(8, key(&[uninstaller, field])), "{field:?}");
    }
}

#[test]
fn an_alternate_server_or_an_unreadable_registration_keeps_the_whole_class() {
    let mut class = Key::default();
    class.children.insert("InprocServer32".into(), key(&[("", r"C:\Gone\app.dll")]));
    assert!(registration(2, class.clone()));
    for (name, server) in [
        ("LocalServer32", key(&[("", r"C:\Live\App.exe")])),
        ("LocalServer32", Key::default()),
        ("TreatAs", Key::default()),
        ("InprocHandler32", Key::default()),
    ] {
        let mut other = class.clone();
        other.children.insert(name.into(), server);
        assert!(!registration(2, other), "{name}");
    }
    class.values.insert("AppID".into(), string("{app}"));
    assert!(!registration(2, class));
}

#[test]
fn recheck_covers_both_the_original_bytes_and_the_disk() {
    let fix = Fix::DeleteValue { root: Root::Hkcu, path: r"Software\Example\Run".into(), value: "Tool".into() };
    let raw = Evidence::Value(string(r"C:\Gone\app.exe -one"));
    let issue = Issue {
        category: 9,
        problem: String::new(),
        data: r"Tool: C:\Gone\app.exe".into(),
        fix,
        selected: true,
        evidence: Some(raw.clone()),
    };
    assert!(still_broken(&issue, &raw, &judge(), &|_| false));
    // The displayed program is identical but the actual command line has changed.
    let edited = Evidence::Value(string(r"C:\Gone\app.exe -two"));
    assert!(!still_broken(&issue, &edited, &judge(), &|_| false));
    let live = Evidence::Value(string(r"C:\Live\App.exe"));
    let restored = Issue { data: r"Tool: C:\Live\App.exe".into(), evidence: Some(live.clone()), ..issue };
    assert!(!still_broken(&restored, &live, &judge(), &|_| false));
    for raw in [
        string("C:\\Gone\\app.exe\0hidden"),
        RegValue { bytes: vec![1].into(), vtype: REG_SZ }.into(),
        RegValue { bytes: vec![0, 0xd8].into(), vtype: REG_SZ }.into(),
    ] {
        assert!(raw.text().is_none());
    }
}

#[test]
fn a_new_child_or_changed_value_prevents_removing_a_whole_key() {
    let mut branch = key(&[("", r"C:\Gone\App.exe")]);
    let issue = Issue {
        category: 5,
        problem: String::new(),
        data: r"C:\Gone\App.exe".into(),
        fix: Fix::DeleteKey { root: Root::Hkcu, path: r"Software\Example".into() },
        selected: true,
        evidence: Some(Evidence::Key(branch.clone())),
    };
    let valid = |branch: &Key| still_broken(&issue, &Evidence::Key(branch.clone()), &judge(), &|_| false);
    assert!(valid(&branch));
    branch.values.insert("Path".into(), string(r"C:\New"));
    assert!(!valid(&branch));
    branch.values.remove("Path");
    branch.children.insert("New".into(), Key::default());
    assert!(!valid(&branch));
}

#[test]
fn a_requested_backup_with_no_file_never_starts_repairs() {
    let issue = Issue {
        category: 5,
        problem: String::new(),
        data: String::new(),
        fix: Fix::DeleteKey { root: Root::Hkcu, path: r"Software\Example".into() },
        selected: true,
        evidence: None,
    };
    let outcome = fix_all(&[issue], true, &|_| Ok(None), &mut |_| panic!("no backup"), &mut |_| {});
    assert!(outcome.refused.is_some());
    assert_eq!(outcome.ok, 0);
}

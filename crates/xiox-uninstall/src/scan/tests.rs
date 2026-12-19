//! The scan on a made-up PC: a folder tree under a temporary folder laid out like `C:\`, and a
//! registry made of data.

use super::*;
use crate::places::testing::under;
use crate::program::UNINSTALL;
use crate::program::testing::desktop;
use crate::registry::MemRegistry;
use std::fs;

struct Pc {
    _root: tempfile::TempDir,
    places: Places,
    folder: String,
}

fn write(p: &Path, body: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

/// Zapper, by Acme Software GmbH, in `Program Files\Zapper`, with what such a program usually leaves.
fn pc() -> Pc {
    let root = crate::places::testing::root();
    let places = under(root.path());
    let folder_path = places.program_files[0].join("Zapper");
    let folder = text(&folder_path);
    write(&folder_path.join("zapper.exe"), b"MZ");
    write(&folder_path.join("bin").join("zapperhelper.exe"), b"MZ");
    write(&places.app_data.join("Zapper").join("settings.ini"), b"[x]");
    write(
        &places
            .program_data
            .join("Acme")
            .join("Zapper")
            .join("cache.bin"),
        b"123",
    );
    write(
        &places
            .program_data
            .join("Acme")
            .join("Bar")
            .join("keep.bin"),
        b"1",
    );
    write(
        &places
            .local_app_data
            .join("Acme")
            .join("Zapper")
            .join("log.txt"),
        b"1",
    );
    write(&places.user_profile.join(".zapper").join("state"), b"1");
    write(
        &places.start_menus()[0].join("Zapper").join("Zapper.lnk"),
        format!("....{folder}\\zapper.exe....").as_bytes(),
    );
    let wide: Vec<u8> = format!("{folder}\\zapper.exe")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    write(&places.desktop.join("Zapper.lnk"), &wide);
    write(&places.desktop.join("Other.lnk"), b"C:\\Elsewhere\\x.exe");
    write(&places.prefetch_dir().join("ZAPPER.EXE-1A2B3C4D.pf"), b"x");
    write(
        &places.prefetch_dir().join("ZAPPERBAR.EXE-1A2B3C4D.pf"),
        b"x",
    );
    write(
        &places.tasks_dir().join("Acme").join("Zapper Updater"),
        format!("<Task><Actions><Exec><Command>\"{folder}\\zapper.exe\"</Command></Exec></Actions></Task>").as_bytes(),
    );
    write(
        &places.tasks_dir().join("Other"),
        b"<Task><Command>C:\\Else\\x.exe</Command></Task>",
    );
    // Many entries: found by name, left for the person to check.
    for i in 0..101 {
        write(&places.temp.join("Zapper").join(format!("{i}.tmp")), b"");
    }
    Pc {
        _root: root,
        places,
        folder,
    }
}

fn registry(folder: &str) -> MemRegistry {
    let cv = r"SOFTWARE\Microsoft\Windows\CurrentVersion";
    MemRegistry::new()
        .with_value(Hive::Hkcu, r"Software\Zapper", "Last", "1")
        .with_key(Hive::Hklm, r"SOFTWARE\Acme\Zapper\Settings")
        .with_key(Hive::Hklm, r"SOFTWARE\WOW6432Node\Acme\Zapper")
        .with_key(Hive::Hklm, r"SOFTWARE\WOW6432Node\Acme\Bar")
        .with_key(Hive::Hkcu, r"Software\Microsoft")
        .with_value(Hive::Hkcu, r"Software\Microsoft\Windows\CurrentVersion\Run", "Zapper", &format!("\"{folder}\\zapper.exe\" /tray"))
        .with_value(Hive::Hkcu, r"Software\Microsoft\Windows\CurrentVersion\Run", "Else", r"C:\Else\else.exe")
        .with_value(Hive::Hklm, &format!(r"{cv}\SharedDLLs"), &format!("{folder}\\zapper.dll"), "1")
        .with_value(Hive::Hklm, &format!(r"{cv}\App Paths\zapper.exe"), "", &format!("{folder}\\zapper.exe"))
        .with_value(Hive::Hklm, &format!(r"{cv}\App Paths\else.exe"), "", r"C:\Else\else.exe")
        .with_key(Hive::Hklm, r"SOFTWARE\Microsoft\Tracing\zapperhelper_RASAPI32")
        .with_key(Hive::Hklm, r"SOFTWARE\Microsoft\Tracing\other_RASAPI32")
        .with_value(Hive::Hklm, &format!(r"{SERVICES}\ZapperService"), "ImagePath", &format!("\"{folder}\\bin\\zapperhelper.exe\" -svc"))
        .with_value(Hive::Hklm, &format!(r"{SERVICES}\Spooler"), "ImagePath", r"C:\Windows\System32\spoolsv.exe")
        .with_value(Hive::Hklm, r"SOFTWARE\Classes\CLSID\{F00}\InprocServer32", "", &format!("{folder}\\shell.dll"))
        .with_value(Hive::Hklm, r"SOFTWARE\Classes\CLSID\{E15E}\InprocServer32", "", r"C:\Else\x.dll")
        .with_value(
            Hive::Hkcu,
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache",
            &format!("{folder}\\zapper.exe.FriendlyAppName"),
            "Zapper",
        )
        .with_value(
            Hive::Hklm,
            r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules",
            "{FW1}",
            &format!("v2.30|Action=Allow|Dir=In|App={folder}\\zapper.exe|Name=Zapper|"),
        )
}

fn found(
    pc: &Pc,
    reg: &MemRegistry,
    installed: &[Program],
    logged: &[Leftover],
    forced: bool,
) -> Found {
    let ctx = Context {
        reg,
        places: &pc.places,
    };
    let zapper = desktop("Zapper", "Acme Software GmbH", &pc.folder);
    let fp = fingerprint(ctx, &zapper, installed);
    scan(ctx, &fp, installed, logged, forced, &mut |_, _| {})
}

/// The display of each leftover, with the root of the made-up PC cut away.
fn shown(pc: &Pc, f: &Found) -> Vec<(String, bool)> {
    let root = text(pc._root.path());
    let mut v: Vec<(String, bool)> = f
        .leftovers
        .iter()
        .map(|l| (l.display().replace(&root, "").replace('/', "\\"), l.checked))
        .collect();
    v.sort();
    v
}

#[test]
fn the_fingerprint_names_the_folder_the_publisher_and_the_executables() {
    let pc = pc();
    let reg = registry(&pc.folder);
    let ctx = Context {
        reg: &reg,
        places: &pc.places,
    };
    let zapper = desktop("Zapper", "Acme Software GmbH", &pc.folder);
    let mut fp = fingerprint(ctx, &zapper, std::slice::from_ref(&zapper));
    fp.exes.sort();
    assert_eq!(fp.folder.as_deref(), Some(pc.folder.as_str()));
    assert_eq!(fp.names, ["Zapper"]);
    assert_eq!(fp.publisher.as_deref(), Some("Acme"));
    assert_eq!(fp.exes, ["zapper.exe", "zapperhelper.exe"]);
    assert!(fp.shared_with.is_empty());
}

#[test]
fn the_deep_scan_finds_what_the_program_left_and_nothing_else() {
    let pc = pc();
    let reg = registry(&pc.folder);
    let f = found(&pc, &reg, &[], &[], false);
    assert!(f.notes.is_empty());
    let cv = r"SOFTWARE\Microsoft\Windows\CurrentVersion";
    let expected: Vec<(String, bool)> = vec![
        (r"HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache → \Program Files\Zapper\zapper.exe.FriendlyAppName".into(), true),
        (r"HKCU\Software\Zapper".into(), true),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run → Zapper".into(), true),
        (r"HKLM\SOFTWARE\Acme\Zapper".into(), true),
        (r"HKLM\SOFTWARE\Classes\CLSID\{F00}".into(), true),
        (r"HKLM\SOFTWARE\Microsoft\Tracing\zapperhelper_RASAPI32".into(), true),
        (format!(r"HKLM\{cv}\App Paths\zapper.exe"), true),
        (format!(r"HKLM\{cv}\SharedDLLs → \Program Files\Zapper\zapper.dll"), true),
        (r"HKLM\SOFTWARE\WOW6432Node\Acme\Zapper".into(), true),
        (r"HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules → {FW1}".into(), true),
        (r"Service ZapperService".into(), true),
        (r"Task \Acme\Zapper Updater".into(), true),
        (r"\Program Files\Zapper".into(), true),
        (r"\ProgramData\Acme\Zapper".into(), true),
        (r"\Users\me\.zapper".into(), true),
        (r"\Users\me\AppData\Local\Acme\Zapper".into(), true),
        (r"\Users\me\AppData\Local\Temp\Zapper".into(), false),
        (r"\Users\me\AppData\Roaming\Zapper".into(), true),
        (r"\Users\me\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Zapper".into(), true),
        (r"\Users\me\Desktop\Zapper.lnk".into(), true),
        (r"\Windows\Prefetch\ZAPPER.EXE-1A2B3C4D.pf".into(), true),
    ];
    let mut expected = expected;
    expected.sort();
    assert_eq!(shown(&pc, &f), expected);
}

#[test]
fn a_shared_folder_stops_the_deep_scan() {
    let pc = pc();
    let reg = registry(&pc.folder);
    let tool = desktop(
        "Zapper Tool",
        "Acme Software GmbH",
        &format!("{}\\Tool", pc.folder),
    );
    let f = found(&pc, &reg, &[tool], &[], false);
    assert!(f.leftovers.is_empty());
    assert_eq!(
        f.notes,
        [
            "The program's folder is also used by Zapper Tool: the deep scan stopped, so as not to take their files."
        ]
    );
}

#[test]
fn a_forced_removal_takes_the_uninstall_entry_too() {
    let pc = pc();
    let reg = registry(&pc.folder).with_value(
        Hive::Hklm,
        &format!(r"{UNINSTALL}\Zapper_is1"),
        "DisplayName",
        "Zapper",
    );
    let f = found(&pc, &reg, &[], &[], true);
    assert!(f.leftovers.iter().any(|l| l.note == "Uninstall entry"));
    let f = found(&pc, &reg, &[], &[], false);
    assert!(!f.leftovers.iter().any(|l| l.note == "Uninstall entry"));
}

#[test]
fn recorded_items_that_remain_are_ticked_only_when_they_are_the_programs() {
    let pc = pc();
    let reg = registry(&pc.folder)
        .with_value(
            Hive::Hkcu,
            r"Software\Classes\Zapper.Document",
            "",
            "Zapper",
        )
        .with_key(Hive::Hkcu, r"Software\Classes\Unrelated.Handler");
    let logged = vec![
        Leftover::key(
            Hive::Hkcu,
            r"Software\Classes\Zapper.Document",
            "Key created",
        ),
        Leftover::key(
            Hive::Hkcu,
            r"Software\Classes\Unrelated.Handler",
            "Key created",
        ),
        Leftover::key(Hive::Hkcu, r"Software\Gone", "Key created"),
        Leftover::key(Hive::Hkcu, r"Software\Zapper", "Key created"),
    ];
    let f = found(&pc, &reg, &[], &logged, false);
    let recorded: Vec<(String, bool)> = f
        .leftovers
        .iter()
        .filter(|l| l.logged)
        .map(|l| (l.display(), l.checked))
        .collect();
    assert_eq!(
        recorded,
        [
            (r"HKCU\Software\Classes\Zapper.Document".to_string(), true),
            (
                r"HKCU\Software\Classes\Unrelated.Handler".to_string(),
                false
            )
        ]
    );
    assert!(
        !f.leftovers.iter().any(|l| l.path == r"Software\Gone"),
        "only what is still there"
    );
}

#[test]
fn app_data_is_selected_but_shared_containers_and_unrelated_lookalikes_stay() {
    let pc = pc();
    let reg = registry(&pc.folder);
    let places = &pc.places;
    for i in 0..110 {
        write(
            &places.app_data.join("Zapper").join(format!("{i}.bin")),
            b"a",
        );
    }
    let cfg = places.user_profile.join(".config").join("Zapper");
    write(&cfg.join("settings.json"), b"cfg");
    let dumps = places.local_app_data.join("CrashDumps");
    let dump = dumps.join("zapper.exe.73.dmp");
    write(&dump, b"dump");
    write(&dumps.join("notzapper.exe.73.dmp"), b"x");
    write(&places.local_app_data.join("Zapper.log"), b"log");
    write(&places.local_app_data.join("Zapper2.log"), b"log");
    let company = places.program_data.join("Acme");
    let other = desktop("Bar", "Acme Software GmbH", &text(&company.join("Bar")));
    let logged = vec![
        Leftover::file(Kind::Folder, &text(&company), "publisher"),
        Leftover::file(Kind::Folder, &text(&company.join("Bar")), "different app"),
    ];
    let without_sibling = found(&pc, &reg, &[], &logged[..1], false);
    assert!(
        !without_sibling
            .leftovers
            .iter()
            .any(|l| l.path == text(&company))
    );
    let f = found(&pc, &reg, &[other], &logged, false);
    let picked = |p: &Path| f.leftovers.iter().any(|l| l.path == text(p) && l.checked);
    assert!(picked(&cfg));
    assert!(picked(&places.app_data.join("Zapper")));
    assert!(picked(&company.join("Zapper")));
    assert!(
        !f.leftovers
            .iter()
            .any(|l| l.path == text(&company) || l.path == text(&company.join("Bar")))
    );
    assert!(
        !f.leftovers
            .iter()
            .any(|l| l.path.contains("notzapper") || l.path.contains("Zapper2"))
    );
    for file in [dump, places.local_app_data.join("Zapper.log")] {
        assert!(
            f.leftovers
                .iter()
                .any(|l| l.path == text(&file) && !l.checked && l.manual),
            "expected an unchecked manual item for {}",
            file.display()
        );
    }
}

#[test]
fn a_monitor_record_never_overrides_an_installation_shared_by_two_programs() {
    let pc = pc();
    let other = desktop("Second tool", "Acme", &pc.folder);
    let recorded = Leftover::file(Kind::Folder, &pc.folder, "recorded");
    let f = found(&pc, &registry(&pc.folder), &[other], &[recorded], false);
    assert!(f.leftovers.is_empty());
    assert!(!f.notes.is_empty());
}

#[test]
fn recorded_sizes_are_refreshed_and_changed_types_are_ignored() {
    let pc = pc();
    let reg = registry(&pc.folder);
    let ctx = Context {
        reg: &reg,
        places: &pc.places,
    };
    let shared = Shared::new(&[], None);
    let path = pc.places.local_app_data.join("Zapper").join("local.bin");
    write(&path, b"new data");
    let file = Leftover::file(Kind::File, &text(&path), "Recorded");
    let current = recorded(ctx, &shared, &file, |_| true).unwrap();
    assert_eq!(current.size, 8);
    assert!(current.checked && current.logged);
    let old = Leftover {
        kind: Kind::Folder,
        ..file
    };
    assert!(recorded(ctx, &shared, &old, |_| true).is_none());
}

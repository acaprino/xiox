use super::*;
use crate::view::testing::{action, button, err, notifier, row, wait};
use xiox_uninstall::monitor::Installed;
use xiox_uninstall::Hive;

fn desktop(name: &str, publisher: &str, size: u64) -> Program {
    Program {
        name: name.into(),
        publisher: publisher.into(),
        version: "1.0".into(),
        install_date: "20261201".into(),
        size,
        location: format!(r"C:\Program Files\{name}"),
        system: false,
        source: Source::Desktop {
            hive: Hive::Hklm,
            key_path: format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{name}"),
            key_name: name.into(),
            uninstall: format!(r#""C:\Program Files\{name}\uninst.exe""#),
            quiet_uninstall: String::new(),
            display_icon: String::new(),
            msi: false,
        },
    }
}

fn store(name: &str) -> Program {
    Program {
        name: name.into(),
        publisher: "Contoso".into(),
        version: "2.0.0.0".into(),
        install_date: String::new(),
        size: 0,
        location: String::new(),
        system: false,
        source: Source::Store {
            full_name: format!("Contoso.{name}_2.0.0.0_x64__8wekyb3d8bbwe"),
            family_name: format!("Contoso.{name}_8wekyb3d8bbwe"),
        },
    }
}

fn log(id: &str, program: &str) -> InstallLog {
    InstallLog {
        id: id.into(),
        label: "setup.exe".into(),
        took_s: 40,
        programs: vec![Installed {
            id: format!(r"HKLM\Uninstall\{program}"),
            name: program.into(),
        }],
        items: vec![Leftover::file(
            Kind::Folder,
            &format!(r"C:\ProgramData\{program}"),
            "created at install",
        )],
    }
}

fn listed() -> Listed {
    Listed {
        icons: HashMap::new(),
        log_directory: None,
        desktop: vec![
            desktop("Zapper", "Acme Software", 4096),
            desktop("Paintbox", "Colours Ltd", 0),
        ],
        store: Ok(vec![store("Notes")]),
        logs: vec![log("20261201-101500", "Zapper")],
    }
}

fn leftovers() -> Vec<Leftover> {
    let mut folder = Leftover::file(Kind::Folder, r"C:\ProgramData\Zapper", "the program's data");
    folder.size = 2048;
    vec![
        folder,
        Leftover::key(
            Hive::Hkcu,
            r"SOFTWARE\Acme\Zapper",
            "the program's settings",
        ),
        Leftover::key(
            Hive::Hkcu,
            r"SOFTWARE\Classes\Zapper.Document",
            "a file type",
        )
        .unchecked(),
    ]
}

fn review() -> Review {
    Review {
        title: "What Zapper left behind".into(),
        program: Some(desktop("Zapper", "Acme Software", 4096)),
        items: leftovers(),
        notes: Vec::new(),
        log: None,
    }
}

// Fake workers: they answer at once, and say in what they send what job they were given.

fn list_ok(system: bool, out: Outbox<ProgMsg>) {
    let mut l = listed();
    if system {
        let mut s = desktop("Visual C++ Runtime", "Microsoft", 0);
        s.system = true;
        l.desktop.push(s);
    }
    out.send(ProgMsg::Listed(l));
}

fn list_no_store(_: bool, out: Outbox<ProgMsg>) {
    out.send(ProgMsg::Listed(Listed {
        store: Err("PowerShell is not available".into()),
        ..listed()
    }));
}

fn list_dies(_: bool, _: Outbox<ProgMsg>) {}

fn uninstall_review(job: UninstallJob, out: Outbox<ProgMsg>) {
    let title = format!(
        "{} force={} quiet={}",
        job.program.name, job.force, job.quiet
    );
    out.send(ProgMsg::Review(Review {
        title,
        program: Some(job.program),
        items: leftovers(),
        notes: vec!["a note".into()],
        log: None,
    }));
}

fn uninstall_kept(job: UninstallJob, out: Outbox<ProgMsg>) {
    out.send(ProgMsg::Kept(format!(
        "{} is still installed",
        job.program.name
    )));
}

fn review_of_log(log: InstallLog, out: Outbox<ProgMsg>) {
    let title = format!("What {} created", log.title());
    out.send(ProgMsg::Review(Review {
        title,
        program: None,
        items: log.items,
        notes: Vec::new(),
        log: Some(log.id),
    }));
}

fn clean_echo(job: CleanJob, out: Outbox<ProgMsg>) {
    let title = format!(
        "{} backup={} recycle={} log={:?}",
        job.title, job.backup, job.recycle, job.log
    );
    let cleaned = Cleaned {
        removed: job.items,
        at_restart: Vec::new(),
        failed: Vec::new(),
        skipped: Vec::new(),
    };
    out.send(ProgMsg::Cleaned(Finished {
        title,
        cleaned,
        recycle: job.recycle,
        ..Finished::default()
    }));
}

fn clean_dies(_: CleanJob, _: Outbox<ProgMsg>) {}

fn forget_ok(_: &str) -> Result<(), String> {
    Ok(())
}

fn forget_fails(_: &str) -> Result<(), String> {
    Err("the log is in use".into())
}

const FAKE: ProgramsWorkers = ProgramsWorkers {
    list: list_ok,
    uninstall: uninstall_review,
    review_log: review_of_log,
    clean: clean_echo,
    forget: forget_ok,
};

fn state() -> ProgramsState {
    ProgramsState::new()
        .with_workers(FAKE)
        .with_listed(listed())
}

fn settle(s: &mut ProgramsState) {
    wait(|| {
        s.poll();
        !s.busy()
    });
}

fn zapper_row() -> String {
    format!("p:{}", desktop("Zapper", "Acme Software", 4096).id())
}

#[test]
fn the_first_show_lists_once() {
    let mut s = ProgramsState::new().with_workers(FAKE);
    let v = s.view();
    assert_eq!(v.status.text, "Not read yet");
    assert!(v.empty.is_some());
    s.refresh_if_needed(notifier());
    assert!(s.busy());
    settle(&mut s);
    assert_eq!(s.view().rows.len(), 2);
    s.refresh_if_needed(notifier());
    assert!(!s.busy(), "a second show does not read the lists again");
    s.log_directory = Some((PathBuf::from(env!("CARGO_MANIFEST_DIR")), None));
    s.refresh_if_needed(notifier());
    assert!(s.busy(), "a new recording triggers a refresh");
    settle(&mut s);
}

#[test]
fn the_three_categories_show_their_lists_and_actions() {
    let cases: &[(ProgramsCategory, &str, usize, &[&str])] = &[
        (
            ProgramsCategory::Desktop,
            "Installed programs",
            2,
            &["analyze", "uninstall", "force"],
        ),
        (
            ProgramsCategory::Store,
            "Store apps",
            1,
            &["analyze", "uninstall"],
        ),
        (
            ProgramsCategory::Installs,
            "Recorded installs",
            1,
            &["analyze", "review", "deleteLog"],
        ),
    ];
    for (category, title, rows, actions) in cases {
        let mut s = state();
        s.select(*category).unwrap();
        let v = s.view();
        assert_eq!(v.title, *title);
        assert_eq!(v.rows.len(), *rows, "{title}");
        let ids: Vec<&str> = v.actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, *actions, "{title}");
        assert_eq!(
            v.search.is_some(),
            *category != ProgramsCategory::Installs,
            "{title}"
        );
        assert_eq!(v.nav.iter().filter(|n| n.active).count(), 1);
    }
}

#[test]
fn the_nav_counts_each_list() {
    let v = state().view();
    let notes: Vec<Option<String>> = v.nav.iter().map(|n| n.note.clone()).collect();
    assert_eq!(
        notes,
        vec![
            Some("2 programs".into()),
            Some("1 app".into()),
            Some("1 install".into())
        ]
    );
    assert_eq!(
        v.status.text,
        "2 programs · 1 Store app · 1 recorded install"
    );
}

#[test]
fn the_search_filters_by_name_and_publisher() {
    let cases = [("zap", 1), ("colours", 1), ("  ", 2), ("nothing", 0)];
    for (text, rows) in cases {
        let mut s = state();
        s.set_search(text).unwrap();
        let v = s.view();
        assert_eq!(v.rows.len(), rows, "{text:?}");
        assert_eq!(v.empty.is_some(), rows == 0, "{text:?}");
    }
}

#[test]
fn a_store_listing_that_failed_says_so_on_the_store_list() {
    let mut s = ProgramsState::new().with_workers(ProgramsWorkers {
        list: list_no_store,
        ..FAKE
    });
    s.analyze(notifier()).unwrap();
    settle(&mut s);
    s.select(ProgramsCategory::Store).unwrap();
    let v = s.view();
    assert!(v
        .notices
        .iter()
        .any(|n| n.tone == Tone::Warn && n.text.contains("PowerShell is not available")));
    s.select(ProgramsCategory::Desktop).unwrap();
    assert!(s.view().notices.is_empty());
}

#[test]
fn showing_system_components_reads_the_lists_again() {
    let mut s = state();
    s.set_show_system(true, notifier()).unwrap();
    settle(&mut s);
    let v = s.view();
    assert_eq!(v.rows.len(), 3);
    let runtime = v
        .rows
        .iter()
        .find(|r| r.name == "Visual C++ Runtime")
        .unwrap();
    assert!(runtime.muted && runtime.why.is_some());
}

#[test]
fn a_listing_worker_that_dies_ends_with_a_message() {
    let mut s = ProgramsState::new().with_workers(ProgramsWorkers {
        list: list_dies,
        ..FAKE
    });
    s.analyze(notifier()).unwrap();
    settle(&mut s);
    assert_eq!(s.view().notices[0].text, JOB_DIED);
}

#[test]
fn the_uninstall_question_names_the_program_and_freezes_the_list() {
    let mut s = state();
    s.open_confirm(&zapper_row(), false).unwrap();
    let v = s.view();
    let d = v.dialog.as_ref().unwrap();
    assert_eq!(d.id, "uninstall");
    assert_eq!(d.title, "Uninstall Zapper?");
    assert_eq!(button(d, "uninstall").label, "Uninstall Zapper");
    assert!(d
        .rows
        .iter()
        .any(|(k, v)| k == "folder" && v == r"C:\Program Files\Zapper"));
    assert!(!action(&v, "uninstall").enabled);
    assert_eq!(err(s.select(ProgramsCategory::Store)), DIALOG_OPEN);
    assert_eq!(err(s.open_confirm(&zapper_row(), false)), DIALOG_OPEN);
    s.close(notifier()).unwrap();
    assert!(s.view().dialog.is_none());
}

#[test]
fn the_question_says_how_each_kind_of_removal_goes() {
    let mut s = state();
    s.open_confirm(&zapper_row(), true).unwrap();
    assert_eq!(
        s.view().dialog.unwrap().title,
        "Remove Zapper without its uninstaller?"
    );
    s.close(notifier()).unwrap();
    s.select(ProgramsCategory::Store).unwrap();
    let notes = format!("p:{}", store("Notes").id());
    s.open_confirm(&notes, false).unwrap();
    assert!(s.view().dialog.unwrap().text[0].contains("Windows removes the app"));
}

#[test]
fn removals_that_cannot_be_asked_are_refused() {
    let notes = format!("p:{}", store("Notes").id());
    let mut s = state();
    assert_eq!(err(s.open_confirm("p:nothing", false)), UNKNOWN_ROW);
    assert_eq!(
        err(s.open_confirm(&notes, false)),
        UNKNOWN_ROW,
        "a Store app is not in the desktop list"
    );
    s.select(ProgramsCategory::Store).unwrap();
    assert_eq!(err(s.open_confirm(&notes, true)), NO_FORCE_FOR_STORE);
    let mut never = ProgramsState::new().with_workers(FAKE);
    assert_eq!(err(never.open_confirm(&zapper_row(), false)), NOT_LISTED);
    assert_eq!(err(never.confirm(notifier())), NO_DIALOG);
}

#[test]
fn an_uninstall_leads_to_the_review_of_what_it_left() {
    let mut s = state();
    s.set_quiet(true).unwrap();
    s.open_confirm(&zapper_row(), true).unwrap();
    s.confirm(notifier()).unwrap();
    assert!(s.busy());
    assert_eq!(err(s.select(ProgramsCategory::Store)), BUSY);
    settle(&mut s);
    let v = s.view();
    assert_eq!(v.title, "Zapper force=true quiet=true");
    assert_eq!(v.status.badge, "Review");
    assert_eq!(v.notices[0].text, "a note");
    // Groups: Files (1), Registry (2), with their boxes.
    let headers: Vec<&str> = v
        .rows
        .iter()
        .filter(|r| r.kind == RowKind::Header)
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(headers.len(), 2);
    assert_eq!(action(&v, "remove").label, "Remove 2 items");
    assert_eq!(action(&v, "close").label, "Keep them");
    assert_eq!(err(s.select(ProgramsCategory::Store)), IN_REVIEW);
}

#[test]
fn an_uninstaller_that_was_cancelled_leaves_a_warning_and_the_list() {
    let mut s = ProgramsState::new()
        .with_workers(ProgramsWorkers {
            uninstall: uninstall_kept,
            ..FAKE
        })
        .with_listed(listed());
    s.open_confirm(&zapper_row(), false).unwrap();
    s.confirm(notifier()).unwrap();
    settle(&mut s);
    let v = s.view();
    assert_eq!(v.title, "Installed programs");
    assert!(v
        .notices
        .iter()
        .any(|n| n.tone == Tone::Warn && n.text == "Zapper is still installed"));
}

#[test]
fn ticking_follows_the_items_and_the_group_boxes() {
    let mut s = state().with_review(review());
    s.toggle("x:2").unwrap();
    assert_eq!(s.ticked().len(), 3);
    s.toggle("x:0").unwrap();
    assert_eq!(s.ticked().len(), 2);
    let files = s
        .view()
        .rows
        .iter()
        .find(|r| r.kind == RowKind::Header && r.name.starts_with("Files"))
        .unwrap()
        .id
        .clone();
    s.toggle(&files).unwrap();
    assert_eq!(
        s.ticked().len(),
        3,
        "the box of a group with nothing ticked ticks it all"
    );
    s.select_all(false).unwrap();
    assert!(s.ticked().is_empty());
    assert!(!action(&s.view(), "remove").enabled);
    assert_eq!(err(s.open_remove()), NOTHING_SELECTED);
    assert_eq!(err(s.toggle("x:9")), UNKNOWN_ROW);
    assert_eq!(err(s.toggle("p:zapper")), UNKNOWN_ROW);
}

#[test]
fn uncertain_items_are_individual_choices_and_confirmation_lists_every_target() {
    let mut s = state().with_review(review());
    s.select_all(false).unwrap();
    s.toggle("g:1").unwrap();
    assert_eq!(s.ticked().len(), 1);
    s.select_all(true).unwrap();
    assert_eq!(s.ticked().len(), 2);
    assert_eq!(row(&s.view(), "x:2").check, Check::Off);
    s.toggle("x:2").unwrap();
    assert_eq!(row(&s.view(), "x:2").level, Some(LevelView::Caution));
    s.open_remove().unwrap();
    let d = s.view().dialog.unwrap();
    assert_eq!(d.rows.len(), 3);
    for (l, (label, _)) in s.ticked().iter().zip(d.rows) {
        assert!(label.starts_with(&l.display()));
    }
}

#[test]
fn an_icon_follows_its_program_through_filtering() {
    let mut snapshot = listed();
    let id = zapper_row();
    snapshot
        .icons
        .insert(id[2..].into(), "data:image/png;base64,abc".into());
    let mut s = state().with_listed(snapshot);
    s.set_search("Zapper").unwrap();
    assert_eq!(
        row(&s.view(), &id).icon.as_deref(),
        Some("data:image/png;base64,abc")
    );
}

#[test]
fn review_intents_are_refused_outside_a_review() {
    let mut s = state();
    assert_eq!(err(s.toggle("x:0")), NOT_IN_REVIEW);
    assert_eq!(err(s.select_all(true)), NOT_IN_REVIEW);
    assert_eq!(err(s.open_remove()), NOT_IN_REVIEW);
}

#[test]
fn the_remove_question_follows_the_switches() {
    let cases = [
        (true, true, "Recycle Bin", "A backup is saved", false),
        (false, true, "deleted for good", "A backup is saved", false),
        (true, false, "Recycle Bin", "No backup", false),
        (false, false, "deleted for good", "No backup", true),
    ];
    for (recycle, backup, first, second, permanent) in cases {
        let mut s = state().with_review(review());
        s.set_recycle(recycle).unwrap();
        s.set_backup(backup).unwrap();
        s.open_remove().unwrap();
        let d = s.view().dialog.unwrap();
        assert_eq!(d.id, "remove");
        assert_eq!(d.title, "Remove 2 items?");
        assert!(d.text[0].contains(first), "{recycle} {backup}");
        assert!(d.text[1].starts_with(second), "{recycle} {backup}");
        assert_eq!(d.permanent, permanent, "{recycle} {backup}");
        assert_eq!(d.summary, vec!["2 items · ".to_string() + &fmt_size(2048)]);
    }
}

#[test]
fn what_was_recorded_at_install_is_named_in_the_question() {
    let mut r = review();
    r.items[0].logged = true;
    let mut s = state().with_review(r);
    s.open_remove().unwrap();
    let d = s.view().dialog.unwrap();
    assert_eq!(d.caution_title.as_deref(), Some("Recorded at install"));
    assert_eq!(d.cautions.len(), 1);
}

#[test]
fn removing_the_leftovers_ends_on_the_report_and_closing_reads_the_lists_again() {
    let mut s = state().with_review(review());
    s.set_recycle(false).unwrap();
    s.open_remove().unwrap();
    s.confirm(notifier()).unwrap();
    settle(&mut s);
    let v = s.view();
    assert_eq!(
        v.title,
        "What Zapper left behind backup=true recycle=false log=None"
    );
    let report = v.report.as_ref().unwrap();
    assert_eq!(report.freed_bytes, 2048);
    assert_eq!(report.recycled_bytes, 0);
    assert_eq!(report.dirs, 1);
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(report.skipped[0].why, "Kept by choice");
    let names: Vec<&str> = report.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, vec![Group::Files.name(), Group::Registry.name()]);
    assert_eq!(v.status.badge, "Done");
    s.close(notifier()).unwrap();
    assert!(s.busy(), "the lists are read again");
    settle(&mut s);
    assert_eq!(s.view().title, "Installed programs");
}

#[test]
fn a_report_says_what_waits_for_a_restart_failed_or_was_refused() {
    let lo = leftovers();
    let f = Finished {
        title: "Zapper · Leftover cleanup".into(),
        cleaned: Cleaned {
            removed: vec![lo[0].clone()],
            at_restart: vec![lo[1].clone()],
            failed: vec![(lo[2].clone(), "access denied".into())],
            skipped: Vec::new(),
        },
        backup: Some(r"C:\Users\me\AppData\Local\Xiox\uninstall\backups\1".into()),
        recycle: true,
        ..Finished::default()
    };
    let v = state().with_report(f).view();
    let r = v.report.unwrap();
    let tones: Vec<Tone> = r.notes.iter().map(|n| n.tone).collect();
    assert_eq!(tones, vec![Tone::Info, Tone::Ok, Tone::Warn]);
    assert_eq!(r.failed.len(), 1);
    assert_eq!(r.failed[0].why, "access denied");
    assert_eq!(r.recycled_bytes, 2048);
    assert_eq!((r.freed_bytes, r.files, r.dirs), (0, 0, 0));
    assert_eq!(r.items.iter().map(|i| i.removed).sum::<u64>(), 1);
    assert_eq!(r.items.iter().map(|i| i.left).sum::<u64>(), 1);
    let refused = Finished {
        title: "x".into(),
        refused: Some("disk full".into()),
        recycle: true,
        ..Finished::default()
    };
    let r = state().with_report(refused).view().report.unwrap();
    assert_eq!(r.notes[0].tone, Tone::Error);
    assert_eq!(r.recycled_bytes, 0);
}

#[test]
fn a_removal_that_dies_says_some_may_be_gone() {
    let mut s = ProgramsState::new()
        .with_workers(ProgramsWorkers {
            clean: clean_dies,
            ..FAKE
        })
        .with_listed(listed())
        .with_review(review());
    s.open_remove().unwrap();
    s.confirm(notifier()).unwrap();
    settle(&mut s);
    assert!(s
        .view()
        .notices
        .iter()
        .any(|n| n.text.starts_with("The removal stopped")));
}

#[test]
fn a_recorded_install_is_reviewed_and_its_log_goes_with_the_removal() {
    let mut s = state();
    assert_eq!(
        err(s.review_log("l:20261201-101500", notifier())),
        NOT_A_LOG,
        "only from its own list"
    );
    s.select(ProgramsCategory::Installs).unwrap();
    let r = row(&s.view(), "l:20261201-101500").clone();
    assert_eq!(r.sub.as_deref(), Some("setup.exe"));
    assert_eq!(r.lines.len(), 1);
    s.review_log("l:20261201-101500", notifier()).unwrap();
    settle(&mut s);
    let v = s.view();
    assert_eq!(v.title, "What Zapper created");
    s.open_remove().unwrap();
    s.confirm(notifier()).unwrap();
    settle(&mut s);
    assert!(s.view().title.ends_with(r#"log=Some("20261201-101500")"#));
}

#[test]
fn forgetting_an_install_takes_it_off_the_list_unless_it_fails() {
    let mut s = state();
    s.select(ProgramsCategory::Installs).unwrap();
    assert_eq!(err(s.delete_log("l:other")), NOT_A_LOG);
    s.delete_log("l:20261201-101500").unwrap();
    let v = s.view();
    assert!(v.rows.is_empty());
    assert_eq!(v.empty.unwrap().title, "No installs recorded");
    let mut s = ProgramsState::new()
        .with_workers(ProgramsWorkers {
            forget: forget_fails,
            ..FAKE
        })
        .with_listed(listed());
    s.select(ProgramsCategory::Installs).unwrap();
    assert_eq!(err(s.delete_log("l:20261201-101500")), "the log is in use");
    assert_eq!(s.view().rows.len(), 1);
}

#[test]
fn the_switches_are_frozen_by_a_job_and_by_a_review() {
    let mut s = state().with_review(review());
    let enabled = |s: &ProgramsState| -> Vec<bool> {
        s.view()
            .options
            .iter()
            .map(|o| match o {
                OptionView::Toggle { enabled, .. } => *enabled,
                _ => panic!("only toggles"),
            })
            .collect()
    };
    assert_eq!(
        enabled(&s),
        vec![false, false, true, true],
        "in a review only backup and recycle change"
    );
    assert_eq!(err(s.set_quiet(true)), IN_REVIEW);
    s.open_remove().unwrap();
    assert_eq!(enabled(&s), vec![false, false, false, false]);
    assert_eq!(err(s.set_backup(false)), DIALOG_OPEN);
}

#[test]
fn closing_a_review_keeps_the_leftovers_and_reads_the_lists_again() {
    let mut s = state().with_review(review());
    s.close(notifier()).unwrap();
    settle(&mut s);
    assert_eq!(s.view().title, "Installed programs");
    assert_eq!(err(s.close(notifier())), NO_DIALOG);
}

// ---------- the fixture of the window (apps/desktop/fixtures/views.json, `programs`) ----------

fn hangs_list(_: bool, _out: Outbox<ProgMsg>) {
    std::thread::sleep(std::time::Duration::from_secs(3600));
}

fn hangs_uninstall(_: UninstallJob, _out: Outbox<ProgMsg>) {
    std::thread::sleep(std::time::Duration::from_secs(3600));
}

fn hangs_review(_: InstallLog, _out: Outbox<ProgMsg>) {
    std::thread::sleep(std::time::Duration::from_secs(3600));
}

fn hangs_clean(_: CleanJob, _out: Outbox<ProgMsg>) {
    std::thread::sleep(std::time::Duration::from_secs(3600));
}

/// Workers that never answer: the busy states stay busy.
const HANGS: ProgramsWorkers = ProgramsWorkers {
    list: hangs_list,
    uninstall: hangs_uninstall,
    review_log: hangs_review,
    clean: hangs_clean,
    forget: forget_ok,
};

/// What the window on fixtures lists: a PC with a few programs, apps and recorded installs.
fn showcase() -> Listed {
    let mut msi = desktop("Photo Archive", "Northwind Imaging", 312_475_648);
    if let Source::Desktop { msi: on, .. } = &mut msi.source {
        *on = true;
    }
    let mut runtime = desktop("Visual C++ 2015-2022 Redistributable (x64)", "Microsoft Corporation", 20_971_520);
    runtime.system = true;
    Listed {
        icons: HashMap::new(),
        log_directory: None,
        desktop: vec![
            desktop("Zapper", "Acme Software", 187_695_104),
            msi,
            desktop("Paintbox", "Colours Ltd", 96_468_992),
            desktop("Tidy Notes", "Fabrikam", 41_943_040),
            runtime,
        ],
        store: Ok(vec![store("Notes"), store("Weather"), store("Podcasts")]),
        logs: vec![
            log("20261201-101500", "Zapper"),
            InstallLog {
                id: "20261128-183000".into(),
                label: "PaintboxSetup.exe".into(),
                took_s: 95,
                programs: vec![Installed { id: r"HKLM\Uninstall\Paintbox".into(), name: "Paintbox".into() }],
                items: vec![
                    Leftover::file(Kind::Folder, r"C:\Program Files\Paintbox", "created at install"),
                    Leftover::key(Hive::Hklm, r"SOFTWARE\Colours Ltd\Paintbox", "created at install"),
                ],
            },
        ],
    }
}

fn showcase_review() -> Review {
    let mut items = leftovers();
    items.push({
        let mut f = Leftover::file(Kind::File, r"C:\Users\Public\Desktop\Zapper.lnk", "a shortcut to it");
        f.size = 1_350;
        f
    });
    items.push(Leftover::file(Kind::Service, "ZapperUpdate", "a service that runs it"));
    items.push(Leftover::file(Kind::Task, r"\Acme\Zapper Update", "a task that runs it"));
    Review {
        title: "What Zapper left behind".into(),
        program: Some(desktop("Zapper", "Acme Software", 187_695_104)),
        items,
        notes: Vec::new(),
        log: None,
    }
}

/// The showcase lists a system component: the switch that shows them is on.
fn showcase_state() -> ProgramsState {
    let mut s = ProgramsState::new().with_workers(HANGS).with_listed(showcase());
    s.switches.show_system = true;
    s
}

/// Every state of the fixture, built by the section itself.
fn fixture_states() -> Vec<(&'static str, SectionView)> {
    let zapper = zapper_row();
    let n = notifier;
    let mut out = vec![("idle", ProgramsState::new().view())];
    let mut s = ProgramsState::new().with_workers(HANGS);
    s.analyze(n()).unwrap();
    out.push(("listing", s.view()));
    let s = showcase_state();
    out.push(("desktop", s.view()));
    let mut s = showcase_state();
    s.select(ProgramsCategory::Store).unwrap();
    out.push(("store", s.view()));
    let mut s = showcase_state();
    s.select(ProgramsCategory::Installs).unwrap();
    out.push(("installs", s.view()));
    s.review_log("l:20261201-101500", n()).unwrap();
    out.push(("checking", s.view()));
    let mut s = showcase_state();
    s.open_confirm(&zapper, false).unwrap();
    out.push(("confirm", s.view()));
    s.confirm(n()).unwrap();
    out.push(("uninstalling", s.view()));
    let mut s = showcase_state().with_review(showcase_review());
    out.push(("review", s.view()));
    s.open_remove().unwrap();
    out.push(("remove", s.view()));
    s.confirm(n()).unwrap();
    out.push(("removing", s.view()));
    let r = showcase_review();
    let ticked: Vec<Leftover> = r.items.iter().filter(|l| l.checked).cloned().collect();
    let (waiting, removed) = ticked.split_at(1);
    let report = Finished {
        title: "Zapper · Leftover cleanup".into(),
        cleaned: Cleaned {
            removed: removed.to_vec(),
            at_restart: waiting.to_vec(),
            failed: Vec::new(),
            skipped: Vec::new(),
        },
        backup: Some(r"C:\Users\Ada\AppData\Local\Xiox\uninstall\backups\20261210-143000".into()),
        refused: None,
        unsaved: Vec::new(),
        recycle: true,
        elapsed_ms: 1_840,
    };
    out.push(("report", showcase_state().with_report(report).view()));
    out
}

/// The window on fixtures draws what the section builds: the static strings of every state agree.
#[test]
fn the_fixture_is_what_the_section_builds() {
    let doc = crate::drift::document();
    let mut drift = Vec::new();
    for (name, view) in fixture_states() {
        let fixture = crate::drift::fixture_view(&doc, "programs", name);
        assert!(!fixture.is_null(), "programs:{name} is in the fixture");
        drift.extend(crate::drift::diff(&format!("programs:{name}"), &view, &fixture, crate::drift::Opts::all()));
        drift.extend(crate::drift::view_problems(&format!("real programs:{name}"), &serde_json::to_value(&view).unwrap()));
    }
    assert!(drift.is_empty(), "the views the section builds differ from the fixture:\n{}", drift.join("\n"));
}

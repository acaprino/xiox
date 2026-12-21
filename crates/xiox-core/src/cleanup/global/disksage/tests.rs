use super::*;
use super::runner::{parse, Check};

fn sample(bytes: u64, days: u64) -> Sample {
    Sample {
        bytes,
        newest: Some(SystemTime::now() - Duration::from_secs(days * 86400)),
        matches: BTreeMap::from([("compiler output suffix", 1)]),
        examples: vec![r"C:\Private\untrusted.obj".into()],
        ..Sample::default()
    }
}

fn verdict(decision: Decision) -> Verdict {
    Verdict { decision, checks: Vec::new() }
}

#[test]
fn the_answer_is_bound_to_the_observations_and_has_no_free_text_sink() {
    let reply = |decision: &str, id: &str, checks: &[&str]| {
        json!({"decision":decision, "reason":"delete D:/invented", "evidence":[id], "checks":checks}).to_string()
    };
    for choice in ["keep", "candidate", "unused"] {
        let text = reply(choice, "e1", &[]);
        let result = parse(&format!("\n{text} [end of text]\r\n")).unwrap();
        assert!(!serde_json::to_string(&result).unwrap().contains("invented"));
    }
    let ask = parse(&reply("investigate", "e2", &["vcs", "usage"])).unwrap();
    assert_eq!(ask.checks, [Check::Vcs, Check::Usage]);
    for bad in [
        reply("candidate", "e4", &[]),
        reply("unused", "e1", &["owner"]),
        reply("investigate", "e2", &[]),
        reply("investigate", "e3", &["run command"]),
        reply("delete", "e1", &[]),
        format!("{} extra", reply("keep", "e1", &[])),
        "{".into(),
    ] {
        assert!(parse(&bad).is_err(), "{bad}");
    }
}

#[test]
fn the_largest_old_groups_survive_but_late_sensitive_siblings_veto_a_whole_sample() {
    let mut list = Shortlist::default();
    for marker in [".ssh", "id_ed25519", ".git", "wallet.dat", ".env.local", "db.edb", "server.pem"] {
        let mut group = sample(10_000, 30);
        group.observe_name(marker);
        list.consider(PathBuf::from("private"), group);
    }
    list.consider("fresh".into(), sample(10_000, 1));
    list.consider("empty".into(), sample(0, 100));
    assert_eq!(list.eligible, 0);
    for bytes in 1..=140 {
        list.consider(format!("folder{bytes}").into(), sample(bytes, MIN_AGE_DAYS));
    }
    assert_eq!(list.eligible, 140);
    assert_eq!(list.items.len(), MAX_GROUPS);
    assert_eq!(list.items[0].sample.bytes, 140);
    assert_eq!(list.items.last().unwrap().sample.bytes, 13);
}

#[test]
fn cache_hits_dont_spend_the_budget_and_changed_evidence_is_reviewed_again() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::at(temp.path().join("cache.json"));
    let cancel = AtomicBool::new(false);
    let mut calls = Vec::new();
    for expected in [5, 7, 7] {
        let mut scan = Scan::default();
        for bytes in 1..=7 {
            scan.candidates.consider(format!("private{bytes}").into(), sample(bytes, 14));
        }
        scan.review_candidates(&store, &cancel, |_, _| {}, |packet| {
            assert!(!packet.contains("Private") && !packet.contains("untrusted"));
            calls.push(packet.to_string());
            Ok(verdict(Decision::Candidate))
        }).unwrap();
        assert_eq!(calls.len(), expected);
        assert_eq!(scan.groups.len(), expected);
        assert!(scan.groups.iter().all(|g| g.visible(false) && !g.selectable() && g.files.is_empty()));
    }
    let mut changed = Scan::default();
    changed.candidates.consider("private1".into(), sample(500, 14));
    changed.review_candidates(&store, &cancel, |_, _| {}, |_| {
        calls.push("changed".into());
        Ok(verdict(Decision::Keep))
    }).unwrap();
    assert_eq!(calls.len(), 8);
    assert!(changed.groups.is_empty());
    assert!(!std::fs::read_to_string(store.path()).unwrap().contains("private"));
}

#[test]
fn discovery_precedes_the_type_filter_but_respects_coverage_and_never_admits_a_file() {
    use super::super::scan::{scan_filtered, CoveredPaths, DriveScanPrefs, Limits};
    use std::fs;
    use xiox_rules::{Env, Guard};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut covered = CoveredPaths::default();
    for (name, days) in [
        ("VendorStaging/archive.cab", 20),
        ("vendor/old.cache", 21),
        ("vendor/recent.log", 1),
        ("auth/old.cache", 30),
        ("auth/id_ed25519", 30),
        ("claimed/old.cache", 30),
        ("current/recent.cache", 1),
        ("work/document.txt", 60),
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, [1u8; 8192]).unwrap();
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(days * 86400)).unwrap();
    }
    covered.insert_dir(&root.join("claimed"));
    let store = Store::at(root.join("reviews.json"));
    let cancel = AtomicBool::new(false);
    for enabled in [false, true] {
        let mut scan = scan_filtered(
            &[root.to_owned()], &Guard::new(&Env::default()), &cancel, Limits::DEFAULT,
            DriveScanPrefs { disk_sage: enabled, ..DriveScanPrefs::default() }, &covered, |_, _| {},
        );
        assert_eq!(scan.candidates.eligible, if enabled { 2 } else { 0 });
        scan.review_candidates(&store, &cancel, |_, _| {}, |_| Ok(verdict(Decision::Unused))).unwrap();
        let files: Vec<_> = scan.groups.iter().flat_map(|g| &g.files).collect();
        assert_eq!(files.len(), 1);
        assert!(files[0].path.ends_with("recent.log"));
    }
}

#[test]
fn cancelled_and_failed_reviews_never_turn_into_suggestions() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::at(temp.path().join("cache.json"));
    for cancelled in [false, true] {
        let mut scan = Scan::default();
        scan.candidates.consider("a".into(), sample(100, 30));
        let running = AtomicBool::new(cancelled);
        assert!(scan.review_candidates(&store, &running, |_, _| {}, |_| {
            assert!(!cancelled);
            Err("invalid output".into())
        }).is_err());
        assert!(scan.groups.is_empty());
        assert!(!store.path().exists());
    }
}

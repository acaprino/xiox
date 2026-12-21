use super::*;

fn signature<'a>(path: &'a str, words: &str) -> Signature<'a> {
    Signature::new(Path::new(path), words.split_whitespace().map(str::to_string).collect()).unwrap()
}

fn axis(i: usize) -> Vec<f32> {
    let mut v = vec![0.0; DIM];
    v[i] = 1.0;
    v
}

#[test]
fn shared_names_gate_inference_and_vectors_decide_which_pair_to_show() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::at(temp.path().join("cache.json"));
    let projects = [signature(r"D:\primary", "billing ledger payment"), signature(r"D:\other", "billing ledger forecast")];
    let folders = [
        signature(r"E:\temp\renamed", "billing ledger invoice"),
        signature(r"E:\temp\unrelated", "billing dashboard pictures"),
        signature(r"D:\primary\nested", "payment billing nested"),
    ];
    let mut review = Review::default();
    compare(&projects, &folders, &HashMap::new(), &store, &mut review, |texts| {
        assert_eq!(texts.len(), 3);
        assert!(texts.iter().all(|t| !t.contains('\\') && !t.contains("pictures") && !t.contains("nested")));
        Ok(texts.iter().map(|t| axis(usize::from(t.contains("forecast")))).collect())
    }).unwrap();
    assert_eq!(review.matches.len(), 1);
    assert_eq!(review.matches[0].folder, folders[0].path);
    assert_eq!(review.matches[0].project, projects[0].path);
    assert_eq!(review.compared, 2);
    assert!(review.cache_saved);
    assert!(!std::fs::read_to_string(store.path()).unwrap().contains("billing"));
    let mut cached = Review::default();
    compare(&projects, &folders, &HashMap::new(), &store, &mut cached, |_| panic!("cache miss")).unwrap();
    assert_eq!(cached.cached, 3);
    assert_eq!(cached.matches.len(), 1);
}

#[test]
fn bad_cache_entries_are_replaced_and_repeated_signatures_run_once() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::at(temp.path().join("cache.json"));
    let project = signature(r"D:\project", "stock inventory location");
    store.write("vectors", &Cache::from([(fingerprint(&project.text), vec![0.0; DIM])])).unwrap();
    let folders = [signature(r"E:\one", "stock inventory location"), signature(r"E:\two", "stock inventory location")];
    let mut review = Review::default();
    compare(&[project], &folders, &HashMap::new(), &store, &mut review, |texts| {
        assert_eq!(texts.len(), 1);
        Ok(vec![axis(1)])
    }).unwrap();
    assert_eq!(review.matches.len(), 2);
    assert_eq!(review.cached, 0);
}

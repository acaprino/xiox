//! Copies without git, told by what they hold.

use super::fixtures::*;
use crate::content::{MIN_FILES, blob_ids};
use crate::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use xiox_model::LEAST_COPY_SHARE;

const LIMIT: Duration = Duration::from_secs(60);

/// `count` text files in `dir`, each with a content of its own made from `seed`.
fn texts(dir: &Path, seed: &str, count: usize) {
    fs::create_dir_all(dir).unwrap();
    for n in 0..count {
        fs::write(dir.join(format!("{n}.txt")), format!("{seed} number {n}\n").repeat(8)).unwrap();
    }
}

/// A repository whose history holds the `count` files of `seed`, and nothing of them in its folder any more.
fn repo_that_had(dir: &Path, seed: &str, count: usize) -> PathBuf {
    let root = repo(dir);
    texts(&root.join("src"), seed, count);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "before"]);
    fs::remove_dir_all(root.join("src")).unwrap();
    texts(&root.join("now"), &format!("{seed} rewritten"), count);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "after"]);
    root
}

#[test]
fn a_blob_is_named_as_git_names_it() {
    let (_t, base) = tmp();
    let root = repo(&base.join("proj"));
    fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    let id = git(&root, &["hash-object", "a.txt"]);
    assert_eq!(blob_ids(b"one\ntwo\n"), [id.clone()]);
    assert_eq!(blob_ids(b"one\r\ntwo\r\n").last(), Some(&id), "Windows line ends are the same text");
    assert_eq!(blob_ids(b"\0one\r\ntwo\r\n").len(), 1, "a binary file is only itself");
}

#[test]
fn an_old_version_with_other_names_and_line_ends_is_found() {
    let (_t, base) = tmp();
    let proj = repo_that_had(&base.join("proj"), "proj", 12);
    let old = base.join("zzz");
    fs::create_dir_all(old.join("deep")).unwrap();
    for n in 0..12 {
        fs::write(old.join("deep").join(format!("renamed-{n}")), format!("proj number {n}\r\n").repeat(8)).unwrap();
    }
    let folders = plain_folders_beside(std::slice::from_ref(&proj));
    assert_eq!(folders, [canon(&old)]);
    let expected = ContentCopy { folder: canon(&old), repo: proj.clone(), sampled: 12, found: 12 };
    assert_eq!(content_copies(&folders, &[proj], LIMIT), (vec![expected], true));
}

#[test]
fn the_name_is_no_evidence_and_a_few_files_say_nothing() {
    let (_t, base) = tmp();
    let proj = repo_that_had(&base.join("proj"), "proj", 12);
    texts(&base.join("proj-ads"), "campaigns", 20);
    texts(&base.join("proj-few"), "proj", MIN_FILES - 1);
    let folders = plain_folders_beside(std::slice::from_ref(&proj));
    assert_eq!(folders.len(), 2);
    assert_eq!(content_copies(&folders, &[proj], LIMIT), (vec![], true));
}

#[test]
fn the_share_is_of_the_folder_and_the_project_with_most_files_has_it() {
    let (_t, base) = tmp();
    let a = repo_that_had(&base.join("aaa"), "aaa", 12);
    let b = repo_that_had(&base.join("bbb"), "bbb", 12);
    let mixed = base.join("mixed");
    texts(&mixed.join("a"), "aaa", 4);
    texts(&mixed.join("b"), "bbb", 10);
    texts(&mixed.join("own"), "own work", 6);
    let (copies, complete) = content_copies(&[canon(&mixed)], &[a, b.clone()], LIMIT);
    assert_eq!(copies, [ContentCopy { folder: canon(&mixed), repo: b, sampled: 20, found: 10 }]);
    assert!(complete);
}

#[test]
fn under_the_least_share_nothing_is_kept() {
    let (_t, base) = tmp();
    let proj = repo_that_had(&base.join("proj"), "proj", 12);
    let other = base.join("other");
    texts(&other.join("a"), "proj", 5);
    texts(&other.join("own"), "own work", 15);
    assert_eq!(content_copies(&[canon(&other)], &[proj], LIMIT), (vec![], true), "25 % is under {LEAST_COPY_SHARE} %");
}

#[test]
fn installed_files_and_nested_repositories_are_not_read() {
    let (_t, base) = tmp();
    let proj = repo_that_had(&base.join("proj"), "proj", 12);
    let old = base.join("old");
    texts(&old.join("src"), "proj", 12);
    texts(&old.join("node_modules").join("x"), "installed", 30);
    texts(&old.join("vendored"), "another repository", 30);
    fs::create_dir_all(old.join("vendored").join(".git")).unwrap();
    let (copies, _) = content_copies(&[canon(&old)], &[proj], LIMIT);
    assert_eq!(copies.iter().map(|c| (c.sampled, c.found)).collect::<Vec<_>>(), [(12, 12)]);
}

#[test]
fn only_plain_folders_beside_the_projects_are_compared() {
    let (_t, base) = tmp();
    let proj = repo(&base.join("proj"));
    repo(&base.join("other-repository"));
    let inner = repo(&base.join("holder").join("inner"));
    texts(&base.join("plain"), "x", 1);
    let linked = link_dir(&base.join("linked"), &base.join("plain"));
    let folders = plain_folders_beside(&[proj, inner]);
    assert_eq!(folders, [canon(&base.join("plain"))], "a link was made: {linked}");
}

#[test]
fn what_was_not_compared_in_time_is_said() {
    let (_t, base) = tmp();
    let proj = repo_that_had(&base.join("proj"), "proj", 12);
    texts(&base.join("old"), "proj", 12);
    assert_eq!(content_copies(&[canon(&base.join("old"))], &[proj], Duration::ZERO), (vec![], false));
}

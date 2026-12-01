//! Copies without git, told by what they hold: how many files of a folder are in a project's history, whatever their
//! names and places there. Git's object database remembers every version, and a blob's name is the hash of its content,
//! so one `git cat-file` per project answers for all the folders, old versions included. The name of a folder is no
//! evidence of anything.

use crate::GIT_AT_ONCE;
use crate::gitref::git_home;
use crate::search::{inside_other_repo, is_git_repo, is_link};
use sha1::{Digest, Sha1};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use xiox_model::{LEAST_COPY_SHARE, is_system_dir, normalize_path, path_key};
use xiox_scanner::{is_broad_dir, is_cloud_dir, is_online_only};

/// How many files of a folder are compared: the share is then known to about 8 points.
const SAMPLE: usize = 128;
/// Fewer files than this say nothing.
pub(crate) const MIN_FILES: usize = 8;
/// Smaller files are the same everywhere, larger ones are not worth reading.
const FILE_SIZES: RangeInclusive<u64> = 64..=1_000_000;
/// Where the walk of one folder stops: what it met until then is what is sampled.
const MAX_FILES: usize = 20_000;
const WALK_LIMIT: Duration = Duration::from_secs(5);
/// Folders that hold what is installed or built, never in a history.
const MADE: [&str; 8] = ["node_modules", "target", "dist", "build", ".venv", "venv", "__pycache__", ".next"];

/// A folder without git that holds files of `repo`'s history: `found` of the `sampled` that were compared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentCopy {
    pub folder: PathBuf,
    pub repo: PathBuf,
    pub sampled: u32,
    pub found: u32,
}

/// The folders beside the projects that are no repository, whatever their name: where a copy without git would be. Never
/// one that holds a project, a system or cloud folder, a standard folder of the profile or a link.
pub fn plain_folders_beside(projects: &[PathBuf]) -> Vec<PathBuf> {
    let home = git_home();
    let home_key = home.as_deref().map(path_key);
    let keys: Vec<String> = projects.iter().map(|p| path_key(p)).collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for parent in projects.iter().filter_map(|p| p.parent()) {
        if !seen.insert(path_key(parent)) || is_git_repo(parent) || inside_other_repo(parent) {
            continue;
        }
        let Ok(read) = fs::read_dir(parent) else { continue };
        for entry in read.flatten() {
            // `DirEntry::metadata` does not follow links: a link is never a directory here.
            let Ok(meta) = entry.metadata() else { continue };
            let path = entry.path();
            let key = path_key(&path);
            // The profile and what is right inside it; elsewhere only its name makes a folder a broad one.
            let profile = home.as_deref().filter(|_| home_key.as_ref().is_some_and(|h| *h == key || *h == path_key(parent)));
            if meta.is_dir()
                && !is_link(&meta)
                && !is_system_dir(&entry.file_name().to_string_lossy(), parent.parent().is_none())
                && !is_broad_dir(&path, profile)
                && !is_cloud_dir(&path)
                && !is_git_repo(&path)
                && !keys.iter().any(|k| crate::key_within(k, &key))
            {
                out.push(normalize_path(&path));
            }
        }
    }
    out.sort();
    out
}

/// Each of `folders` that holds at least [`LEAST_COPY_SHARE`] per cent of files that are in the history of one of
/// `repos`, under the one that has most of them (the first, when two have as many). Reading the folders takes about
/// `limit` at most, asking the repositories as much again; the second value is whether everything was looked at. The
/// caller has checked that git may read `repos`.
pub fn content_copies(folders: &[PathBuf], repos: &[PathBuf], limit: Duration) -> (Vec<ContentCopy>, bool) {
    let samples = each(folders, limit, |folder| sample(folder));
    let read_all = samples.iter().all(Option::is_some);
    let samples: Vec<(&PathBuf, Vec<Vec<String>>)> = folders
        .iter()
        .zip(samples)
        .filter_map(|(folder, files)| files.map(|files| (folder, files)))
        .filter(|(_, files)| files.len() >= MIN_FILES)
        .collect();
    if samples.is_empty() {
        return (Vec::new(), read_all);
    }
    let ids: HashSet<&String> = samples.iter().flat_map(|(_, files)| files.iter().flatten()).collect();
    let ids: Vec<String> = ids.into_iter().cloned().collect();
    let held = each(repos, limit, |repo| xiox_git::blobs_held(repo, &ids).unwrap_or_default());
    let asked_all = held.iter().all(Option::is_some);
    let mut copies = Vec::new();
    for (folder, files) in samples {
        let mut best: Option<(u32, &PathBuf)> = None;
        for (repo, held) in repos.iter().zip(&held) {
            let Some(held) = held else { continue };
            let found = files.iter().filter(|ids| ids.iter().any(|id| held.contains(id))).count() as u32;
            if best.is_none_or(|(most, _)| found > most) {
                best = Some((found, repo));
            }
        }
        let sampled = files.len() as u32;
        if let Some((found, repo)) = best.filter(|(found, _)| found * 100 >= LEAST_COPY_SHARE * sampled) {
            copies.push(ContentCopy { folder: folder.clone(), repo: repo.clone(), sampled, found });
        }
    }
    (copies, read_all && asked_all)
}

/// `work` on each item, [`GIT_AT_ONCE`] at a time and in order; `None` for those not begun within `limit`.
fn each<T: Sync, R: Send>(items: &[T], limit: Duration, work: impl Fn(&T) -> R + Sync) -> Vec<Option<R>> {
    let deadline = Instant::now() + limit;
    let next = AtomicUsize::new(0);
    let done: Mutex<HashMap<usize, R>> = Mutex::default();
    std::thread::scope(|s| {
        for _ in 0..GIT_AT_ONCE.min(items.len()) {
            s.spawn(|| {
                while Instant::now() < deadline {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(at) else { break };
                    let result = work(item);
                    done.lock().unwrap_or_else(|e| e.into_inner()).insert(at, result);
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    (0..items.len()).map(|at| done.remove(&at)).collect()
}

/// The names git would give to the files of `dir` that are compared: those with the smallest hash of their path, a uniform
/// sample that is the same at every analysis. Nested repositories, links and what is kept online are not read.
fn sample(dir: &Path) -> Vec<Vec<String>> {
    let started = Instant::now();
    let mut files: Vec<(u64, PathBuf)> = Vec::new();
    let mut left = vec![dir.to_path_buf()];
    while let Some(d) = left.pop() {
        if files.len() >= MAX_FILES || started.elapsed() >= WALK_LIMIT {
            break;
        }
        let Ok(read) = fs::read_dir(&d) else { continue };
        for entry in read.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if is_link(&meta) || is_online_only(&meta) {
                continue;
            }
            let path = entry.path();
            if meta.is_dir() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if !MADE.contains(&name.as_str()) && !is_git_repo(&path) {
                    left.push(path);
                }
            } else if FILE_SIZES.contains(&meta.len()) {
                files.push((order(path.strip_prefix(dir).unwrap_or(&path)), path));
            }
        }
    }
    files.sort_unstable();
    files.iter().filter_map(|(_, path)| fs::read(path).ok()).take(SAMPLE).map(|data| blob_ids(&data)).collect()
}

fn order(relative: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    relative.to_string_lossy().to_lowercase().hash(&mut hasher);
    hasher.finish()
}

/// The names git may know this content by: as it is, and with Unix line ends, as git stores a text it checked out with
/// Windows ones.
pub(crate) fn blob_ids(data: &[u8]) -> Vec<String> {
    let mut ids = vec![blob_id(data)];
    let text = !data[..data.len().min(8000)].contains(&0);
    if text && data.windows(2).any(|pair| pair == b"\r\n") {
        let dropped = |at: usize| data[at] == b'\r' && data.get(at + 1) == Some(&b'\n');
        let unix: Vec<u8> = (0..data.len()).filter(|&at| !dropped(at)).map(|at| data[at]).collect();
        ids.push(blob_id(&unix));
    }
    ids
}

/// `git hash-object`.
fn blob_id(data: &[u8]) -> String {
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", data.len()));
    hash.update(data);
    format!("{:x}", hash.finalize())
}

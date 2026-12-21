//! Copies without git, told by what they hold: how many files of a folder are in a project's history, whatever their
//! names and places there. Git's object database remembers every version, and a blob's name is the hash of its content,
//! so one `git cat-file` per project answers for all the folders, old versions included. The name of a folder is no
//! evidence of anything.

use crate::GIT_AT_ONCE;
use crate::search::{is_git_repo, is_link};
use crate::signature::{add_declarations, add_module, skip, source};
use sha1::{Digest, Sha1};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use xiox_app::Cancel;
use xiox_model::{LEAST_COPY_SHARE, is_system_dir};
use xiox_scanner::{is_cloud_dir, is_online_only};

const SAMPLE: usize = 128;
pub(crate) const MIN_FILES: usize = 8;
const FILE_SIZES: RangeInclusive<u64> = 64..=1_000_000;
const MAX_FILES: usize = 20_000;
const WALK_LIMIT: Duration = Duration::from_secs(5);

/// A folder without git that holds files of the repository's history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentCopy {
    pub folder: PathBuf,
    pub repo: PathBuf,
    pub sampled: u32,
    pub found: u32,
}

#[derive(Default)]
pub struct FolderEvidence {
    pub copies: Vec<ContentCopy>,
    pub signatures: Vec<(PathBuf, BTreeSet<String>)>,
    pub complete: bool,
}

#[derive(Default)]
struct Sample {
    blobs: Vec<Vec<String>>,
    names: BTreeSet<String>,
}

/// Take one sample of each folder. Git and the local model use the same files, including
/// small projects that have too few blobs to establish an exact match.
pub fn folder_evidence(folders: &[PathBuf], repos: &[PathBuf], limit: Duration, cancel: &Cancel) -> FolderEvidence {
    let samples = each(folders, limit, cancel, |folder| sample(folder, true, &|| cancel.is_cancelled()));
    let mut evidence = FolderEvidence { complete: samples.iter().all(Option::is_some), ..Default::default() };
    let mut comparable = Vec::new();
    for (folder, sample) in folders.iter().zip(samples) {
        let Some(sample) = sample else { continue };
        if !sample.names.is_empty() {
            evidence.signatures.push((folder.clone(), sample.names));
        }
        if sample.blobs.len() >= MIN_FILES {
            comparable.push((folder, sample.blobs));
        }
    }
    if comparable.is_empty() || cancel.is_cancelled() { return evidence; }
    let ids: HashSet<&String> = comparable.iter().flat_map(|(_, files)| files.iter().flatten()).collect();
    let ids: Vec<String> = ids.into_iter().cloned().collect();
    let held = each(repos, limit, cancel, |repo| xiox_git::blobs_held(repo, &ids).unwrap_or_default());
    evidence.complete &= held.iter().all(Option::is_some);
    for (folder, files) in comparable {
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
            evidence.copies.push(ContentCopy { folder: folder.clone(), repo: repo.clone(), sampled, found });
        }
    }
    evidence
}

/// `work` on each item, [`GIT_AT_ONCE`] at a time and in order; `None` for those not begun within `limit`.
fn each<T: Sync, R: Send>(items: &[T], limit: Duration, cancel: &Cancel, work: impl Fn(&T) -> R + Sync) -> Vec<Option<R>> {
    let deadline = Instant::now() + limit;
    let next = AtomicUsize::new(0);
    let done: Mutex<HashMap<usize, R>> = Mutex::default();
    std::thread::scope(|s| {
        for _ in 0..GIT_AT_ONCE.min(items.len()) {
            s.spawn(|| {
                while !cancel.is_cancelled() && Instant::now() < deadline {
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

/// A verified reference needs the same signature, but its history already lives in Git.
pub fn project_signature(root: &Path, stop: &dyn Fn() -> bool) -> BTreeSet<String> {
    sample(root, false, stop).names
}

/// A stable sample across the tree. Each file is read at most once, even when both
/// a Git blob and declarations are needed. Skip nested repositories and online files.
fn sample(dir: &Path, history: bool, stop: &dyn Fn() -> bool) -> Sample {
    let mut out = Sample::default();
    if stop() || !crate::signature::local(dir, &Default::default()) || (history && is_git_repo(dir)) {
        return out;
    }
    let started = Instant::now();
    let mut files = Vec::new();
    let mut left = vec![dir.to_path_buf()];
    let mut visited = 0;
    'walk: while let Some(d) = left.pop() {
        if stop() { return Sample::default(); }
        let Ok(read) = fs::read_dir(&d) else { continue };
        for entry in read.flatten() {
            visited += 1;
            if visited > MAX_FILES || started.elapsed() >= WALK_LIMIT { break 'walk; }
            let Ok(meta) = entry.metadata() else { continue };
            if is_link(&meta) || is_online_only(&meta) { continue; }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if meta.is_dir() {
                if !skip(&name) && !is_system_dir(&name, false) && !is_git_repo(&path) && !is_cloud_dir(&path) {
                    left.push(path);
                }
            } else if meta.is_file() {
                let code = source(&path) && !name.ends_with(".min.js") && !name.starts_with('.');
                let blob = history && FILE_SIZES.contains(&meta.len());
                if code || blob {
                    files.push((order(path.strip_prefix(dir).unwrap_or(&path)), path, code, blob));
                }
            }
        }
    }
    files.sort_unstable();
    let mut declarations = 0;
    for (_, path, code, blob) in files {
        if stop() { return Sample::default(); }
        if code { add_module(&mut out.names, &path); }
        let need_blob = blob && out.blobs.len() < SAMPLE;
        let need_code = code && declarations < 24;
        if !need_blob && !need_code { continue; }
        let Ok(file) = fs::File::open(path) else { continue };
        let mut bytes = Vec::new();
        let limit = if need_blob { *FILE_SIZES.end() + 1 } else { 8192 };
        if file.take(limit).read_to_end(&mut bytes).is_err() { continue; }
        if need_blob && FILE_SIZES.contains(&(bytes.len() as u64)) {
            out.blobs.push(blob_ids(&bytes));
        }
        if need_code {
            add_declarations(&mut out.names, &bytes);
            declarations += 1;
        }
    }
    out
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

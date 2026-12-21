//! Similarity is a review aid. A suggestion has neither a cleanup key nor a removal method.
mod runtime;
#[cfg(test)]
mod tests;

use runtime::{Model, DIM, STOPPED};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use xiox_app::{prefs::Store, Cancel, DevScan};
use xiox_model::{path_key, Settings};
use xiox_project::{key_within, plain_projects_under, project_signature, ContentCopy};

pub(super) const FAILED: &str = "The optional EmbeddingGemma search failed. Git results are still available.";
pub(super) const LIMIT: &str = "EmbeddingGemma reached its search limit. Some working folders may be missing.";
const MAX_PROJECTS: usize = 96;
const MAX_FOLDERS: usize = 160;
// A shortlist threshold for review, never a confidence or deletion threshold.
const MIN_COSINE: f32 = 0.80;

#[derive(Clone, Debug)]
pub(super) struct Similar {
    pub folder: PathBuf,
    pub project: PathBuf,
    pub cosine: f32,
    pub common: Vec<String>,
    pub history: Option<(u32, u32)>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Review {
    pub matches: Vec<Similar>,
    pub compared: usize,
    pub cached: usize,
    pub limited: bool,
    pub cache_saved: bool,
}

pub(super) fn discover(scan: &DevScan, settings: &Settings, cancel: &Cancel)
    -> Result<(Model, Vec<PathBuf>, bool), &'static str>
{
    let model = Model::open()?;
    let mut roots = Vec::new();
    if let Some(only) = &settings.only_root {
        roots.push((only.clone(), 4));
    } else {
        if settings.scan_roots {
            roots.extend(settings.roots.iter().cloned().map(|p| (p, 4)));
        }
        if settings.all_drives {
            roots.push((std::env::temp_dir(), 3));
            if let Some(home) = std::env::var_os("USERPROFILE") {
                roots.push((PathBuf::from(home), 3));
            }
            roots.extend(scan.drives.iter().map(|d| (d.root(), 3)));
        }
        roots.extend(scan.projects.iter().filter(|p| !p.git.is_repo).map(|p| (p.root.clone(), 0)));
        if settings.session_projects {
            roots.extend(scan.session_roots.iter().cloned().map(|p| (p, 0)));
        }
    }
    let deadline = Instant::now() + Duration::from_secs(6);
    let (folders, complete) = plain_projects_under(&roots, &|| cancel.is_cancelled() || Instant::now() >= deadline);
    Ok((model, folders, complete))
}

struct Signature<'a> {
    path: &'a Path,
    names: BTreeSet<String>,
    text: String,
}

impl<'a> Signature<'a> {
    fn new(path: &'a Path, names: BTreeSet<String>) -> Option<Self> {
        if names.len() < 3 { return None; }
        let mut text = String::from("task: sentence similarity | query: Software modules and declarations:");
        for name in &names {
            if text.len() + name.len() + 1 > 512 { break; }
            text.push(' ');
            text.push_str(&name.replace(['_', '-'], " "));
        }
        Some(Self { path, names, text })
    }
}

fn fingerprint(text: &str) -> String {
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    format!("{:016x}", hash.finish())
}

type Cache = BTreeMap<String, Vec<f32>>;

fn vectors(
    texts: &BTreeSet<&str>, store: &Store, review: &mut Review,
    mut embed: impl FnMut(&[&str]) -> Result<Vec<Vec<f32>>, &'static str>,
) -> Result<Cache, &'static str> {
    let mut saved: Cache = store.read("vectors").unwrap_or_default();
    let mut current = Cache::new();
    let mut missing = Vec::new();
    for &text in texts {
        let key = fingerprint(text);
        if let Some(v) = saved.remove(&key).filter(|v| {
            v.len() == DIM && (v.iter().map(|x| x*x).sum::<f32>() - 1.0).abs() < 0.001
        }) {
            current.insert(key, v);
        } else {
            missing.push(text);
        }
    }
    review.cached = current.len();
    for batch in missing.chunks(8) {
        let values = embed(batch)?;
        if values.len() != batch.len() { return Err(FAILED); }
        current.extend(batch.iter().zip(values).map(|(text, v)| (fingerprint(text), v)));
    }
    review.cache_saved = missing.is_empty() || store.write("vectors", &current).is_ok();
    Ok(current)
}

pub(super) fn review(model: &Model, projects: &[PathBuf], folders: &[PathBuf], content: &[ContentCopy], cancel: &Cancel)
    -> Result<Review, &'static str>
{
    let deadline = Instant::now() + Duration::from_secs(30);
    let stop = || cancel.is_cancelled() || Instant::now() >= deadline;
    let mut server = None;
    let mut review = Review { cache_saved: true, ..Review::default() };
    let history: HashMap<_, _> = content.iter().map(|item| (path_key(&item.folder), item)).collect();
    let mut remaining = folders.iter().filter(|p| history.get(&path_key(p)).is_none_or(|c| c.found != c.sampled));
    let candidates: Vec<_> = remaining.by_ref().take(MAX_FOLDERS).collect();
    if candidates.is_empty() || projects.is_empty() { return Ok(review); }
    review.limited = remaining.next().is_some() || projects.len() > MAX_PROJECTS;
    let refs: Vec<_> = projects.iter().take(MAX_PROJECTS)
        .filter_map(|path| Signature::new(path, project_signature(path, &stop))).collect();
    let others: Vec<_> = candidates.into_iter()
        .filter_map(|path| Signature::new(path, project_signature(path, &stop))).collect();
    if stop() { return Err(STOPPED); }
    compare(&refs, &others, &history, &model.cache(), &mut review, |texts| {
        if stop() { return Err(STOPPED); }
        if server.is_none() { server = Some(model.start(cancel, deadline)?); }
        server.as_mut().ok_or(FAILED)?.embed(texts, cancel, deadline)
    })?;
    Ok(review)
}

fn compare(
    projects: &[Signature<'_>], folders: &[Signature<'_>], history: &HashMap<String, &ContentCopy>,
    store: &Store, review: &mut Review, embed: impl FnMut(&[&str]) -> Result<Vec<Vec<f32>>, &'static str>,
) -> Result<(), &'static str> {
    let mut pairs = Vec::new();
    let mut texts = BTreeSet::new();
    for folder in folders {
        let key = path_key(folder.path);
        let evidence = history.get(&key);
        for project in projects {
            let repo = path_key(project.path);
            if key_within(&key, &repo) || key_within(&repo, &key)
                || evidence.is_some_and(|c| path_key(&c.repo) != repo)
            {
                continue;
            }
            // Two independent names guard against unrelated projects with the same framework.
            let common: Vec<_> = folder.names.intersection(&project.names).take(4).cloned().collect();
            if common.len() < 2 { continue; }
            texts.extend([folder.text.as_str(), project.text.as_str()]);
            pairs.push((folder, project, common, evidence.map(|c| (c.found, c.sampled))));
        }
    }
    if pairs.is_empty() { return Ok(()); }
    let vectors = vectors(&texts, store, review, embed)?;
    let mut ranked = Vec::new();
    for (folder, project, common, history) in pairs {
        let a = vectors.get(&fingerprint(&folder.text)).ok_or(FAILED)?;
        let b = vectors.get(&fingerprint(&project.text)).ok_or(FAILED)?;
        let cosine = a.iter().zip(b).map(|(x, y)| x*y).sum::<f32>().clamp(-1.0, 1.0);
        review.compared += 1;
        if cosine >= MIN_COSINE {
            ranked.push(Similar { folder: folder.path.into(), project: project.path.into(), cosine, common, history });
        }
    }
    ranked.sort_by(|a, b| b.cosine.total_cmp(&a.cosine).then_with(|| b.common.len().cmp(&a.common.len())));
    let mut seen = HashSet::new();
    ranked.retain(|m| seen.insert(path_key(&m.folder)));
    review.matches = ranked;
    Ok(())
}

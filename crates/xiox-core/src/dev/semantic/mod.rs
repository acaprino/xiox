//! Similarity is a review aid. A suggestion has neither a cleanup key nor a removal method.
mod runtime;
#[cfg(test)]
mod tests;

use runtime::{Model, DIM, STOPPED};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use xiox_app::{prefs::Store, Cancel};
use xiox_model::path_key;
use xiox_project::{key_within, project_signature, ContentCopy};

pub(super) const FAILED: &str = "EmbeddingGemma could not compare the folders. Git results are still available.";
pub(super) const LIMIT: &str = "EmbeddingGemma reached its search limit. Some working folders may be missing.";
const MAX_PROJECTS: usize = 96;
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

struct Signature {
    path: PathBuf,
    names: BTreeSet<String>,
    text: String,
}

impl Signature {
    fn new(path: &Path, names: BTreeSet<String>) -> Option<Self> {
        if names.len() < 3 { return None; }
        let mut text = String::from("task: sentence similarity | query: Software modules and declarations:");
        for name in &names {
            if text.len() + name.len() + 1 > 512 { break; }
            text.push(' ');
            text.push_str(&name.replace(['_', '-'], " "));
        }
        Some(Self { path: path.into(), names, text })
    }
}

fn fingerprint(text: &str) -> String {
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    format!("{:016x}", hash.finish())
}

type Cache = BTreeMap<String, Vec<f32>>;

fn vectors(
    texts: &BTreeSet<&str>, store: Option<&Store>, review: &mut Review,
    mut embed: impl FnMut(&[&str]) -> Result<Vec<Vec<f32>>, &'static str>,
) -> Result<Cache, &'static str> {
    let mut saved: Cache = store.and_then(|s| s.read("vectors")).unwrap_or_default();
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
    review.cache_saved = missing.is_empty() || store.is_none_or(|s| s.write("vectors", &current).is_ok());
    Ok(current)
}

pub(super) fn review(
    projects: &[PathBuf], signatures: Vec<(PathBuf, BTreeSet<String>)>, content: &[ContentCopy], cancel: &Cancel,
    persist_cache: bool,
) -> Result<Review, &'static str> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let stop = || cancel.is_cancelled() || Instant::now() >= deadline;
    let mut review = Review { cache_saved: true, ..Review::default() };
    let history: HashMap<_, _> = content.iter().map(|item| (path_key(&item.folder), item)).collect();
    let others: Vec<_> = signatures.into_iter()
        .filter(|(p, _)| history.get(&path_key(p)).is_none_or(|c| c.found != c.sampled))
        .filter_map(|(path, names)| Signature::new(&path, names)).collect();
    if others.is_empty() || projects.is_empty() { return Ok(review); }
    let model = Model::open()?;
    review.limited = projects.len() > MAX_PROJECTS;
    let refs: Vec<_> = projects.iter().take(MAX_PROJECTS)
        .filter_map(|path| Signature::new(path, project_signature(path, &stop))).collect();
    if stop() { return Err(STOPPED); }
    if refs.is_empty() { return Ok(review); }
    let mut server = None;
    let cache = persist_cache.then(|| model.cache());
    compare(&refs, &others, &history, cache.as_ref(), &mut review, |texts| {
        if stop() { return Err(STOPPED); }
        if server.is_none() { server = Some(model.start(cancel, deadline)?); }
        server.as_mut().ok_or(FAILED)?.embed(texts, cancel, deadline)
    })?;
    Ok(review)
}

fn compare(
    projects: &[Signature], folders: &[Signature], history: &HashMap<String, &ContentCopy>,
    store: Option<&Store>, review: &mut Review, embed: impl FnMut(&[&str]) -> Result<Vec<Vec<f32>>, &'static str>,
) -> Result<(), &'static str> {
    let mut pairs = Vec::new();
    let mut texts = BTreeSet::new();
    for folder in folders {
        let key = path_key(&folder.path);
        let evidence = history.get(&key);
        for project in projects {
            let repo = path_key(&project.path);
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
            ranked.push(Similar { folder: folder.path.clone(), project: project.path.clone(), cosine, common, history });
        }
    }
    ranked.sort_by(|a, b| b.cosine.total_cmp(&a.cosine).then_with(|| b.common.len().cmp(&a.common.len())));
    let mut seen = HashSet::new();
    ranked.retain(|m| seen.insert(path_key(&m.folder)));
    review.matches = ranked;
    Ok(())
}

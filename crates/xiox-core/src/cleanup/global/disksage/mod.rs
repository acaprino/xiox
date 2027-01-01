//! Only unclassified local files enter the sample. The model sees aggregate observations,
//! while paths and examples stay in the scanner. No suggestion carries a deletion identity.
mod runner;
#[cfg(test)]
mod tests;

use super::names::{database_marker, skip_directory, Kind};
use super::scan::{Group, Scan};
use runner::{Decision, Model, Verdict};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs::Metadata;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use xiox_app::prefs::Store;

const MAX_GROUPS: usize = 128;
const MAX_CALLS: usize = 5;
const BUDGET: Duration = Duration::from_secs(45);
const MIN_AGE_DAYS: u64 = 14;

pub(super) fn folder_hint(leaf: &str) -> Option<&'static str> {
    ["cache", "temp", "tmp", "staging", "scratch", "unpack", "extract", "installer", "intermediate", "artifact"]
        .into_iter()
        .find(|word| leaf.contains(*word))
}

pub(super) fn file_hint(leaf: &str) -> Option<&'static str> {
    match leaf.rsplit_once('.')?.1 {
        "cache" | "cachedata" | "cached" | "cachefile" => Some("cache suffix"),
        "download" | "filepart" | "aria2" | "crswap" => Some("partial transfer suffix"),
        "obj" | "ilk" | "pch" | "ipch" | "tlog" => Some("compiler output suffix"),
        "tempfile" | "tmpfile" | "tempdata" => Some("temporary suffix"),
        _ => None,
    }
}

#[derive(Default, Debug)]
pub(super) struct Sample {
    pub folder: Option<&'static str>,
    excluded: bool,
    matches: BTreeMap<&'static str, u64>,
    bytes: u64,
    newest: Option<SystemTime>,
    examples: Vec<String>,
}

impl Sample {
    pub fn exclude(&mut self) {
        self.excluded = true;
    }

    pub fn observe_name(&mut self, leaf: &str) {
        if skip_directory(leaf) || database_marker(leaf)
            || leaf.starts_with(".env") || leaf.starts_with("id_")
            || ["credential", "secret", "password", "private_key", "wallet", "token"].iter().any(|s| leaf.contains(*s))
            || leaf.ends_with(".pem") || leaf.ends_with(".key") || leaf.ends_with(".pfx")
        {
            self.exclude();
        }
    }

    pub fn match_file(&self, leaf: &str) -> Option<&'static str> {
        if self.excluded {
            return None;
        }
        file_hint(leaf).or_else(|| {
            self.folder?;
            if leaf.len() >= 24 && leaf.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Some("hexadecimal name");
            }
            match leaf.rsplit_once('.')?.1 {
                "bin" | "chunk" | "blob" | "pack" | "dat" => Some("binary payload"),
                "cab" | "msi" | "msp" => Some("installer package"),
                _ => None,
            }
        })
    }

    pub fn observe_file(&mut self, hint: &'static str, path: &Path, metadata: &Metadata) {
        let Ok(at) = metadata.modified() else {
            return self.exclude();
        };
        let Some(bytes) = xiox_cleaner::file_allocation(path, metadata.file_attributes()).unique_bytes() else {
            return;
        };
        self.newest = self.newest.max(Some(at));
        self.bytes = self.bytes.saturating_add(bytes);
        *self.matches.entry(hint).or_default() += 1;
        if self.examples.len() < 5 {
            self.examples.push(path.display().to_string());
        }
    }

    fn description(&self) -> String {
        self.matches.iter().map(|(hint, n)| format!("{n} × {hint}")).collect::<Vec<_>>().join(", ")
    }
}

#[derive(Debug)]
struct Candidate {
    folder: PathBuf,
    sample: Sample,
    days: u64,
}

impl Candidate {
    fn packet(&self) -> String {
        let folder = self.sample.folder.unwrap_or("none");
        // Keep the cache useful across days. The row still shows the exact age from this scan.
        let age = match self.days {
            0..30 => "14 to 29 days",
            30..90 => "30 to 89 days",
            90..365 => "90 to 364 days",
            _ => "at least one year",
        };
        json!({
            "item": "Matched Windows files in one directory",
            "allocated_bytes": self.sample.bytes,
            "observations": [
                {"id":"e1", "text":format!("Filename-based hints among matched files: {}. Directory name hint: {folder}.", self.sample.description())},
                {"id":"e2", "text":format!("Newest modification among the matches: {age} ago. Age alone does not establish disposability.")},
                {"id":"e3", "text":"Only file metadata was examined. Usage, contents, version history, references and other copies are unknown."}
            ]
        }).to_string()
    }

    fn suggestion(self, verdict: &Verdict) -> Option<Group> {
        let advice = match verdict.decision {
            Decision::Keep => return None,
            Decision::Investigate => {
                let checks = verdict.checks.iter().map(|check| check.label()).collect::<Vec<_>>();
                format!("Check {}", checks.join(", "))
            }
            Decision::Unused => "Possibly unused. Verify other copies".into(),
            Decision::Candidate => "Possible leftovers. Check whether they can be recreated".into(),
        };
        let summary = format!(
            "{advice}. Matches only · {} · last modified {} days ago.",
            self.sample.description(), self.days
        );
        Some(Group {
            folder: self.folder,
            kind: Kind::Potential,
            count: self.sample.matches.values().sum(),
            bytes: self.sample.bytes,
            files: Vec::new(),
            review: Some(Review { summary, examples: self.sample.examples }),
            system_area: false,
            unverified: 0,
            limited_bytes: None,
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Review {
    pub summary: String,
    pub examples: Vec<String>,
}

#[derive(Default, Debug)]
pub(super) struct Shortlist {
    items: Vec<Candidate>,
    eligible: usize,
}

impl Shortlist {
    pub fn consider(&mut self, folder: PathBuf, sample: Sample) {
        if sample.excluded || sample.bytes == 0 {
            return;
        }
        let Some(age) = sample.newest.and_then(|t| t.elapsed().ok()) else { return };
        let days = age.as_secs() / 86_400;
        if days < MIN_AGE_DAYS {
            return;
        }
        self.eligible += 1;
        let pos = self.items.partition_point(|other| other.sample.bytes > sample.bytes
            || (other.sample.bytes == sample.bytes && other.folder < folder));
        if pos < MAX_GROUPS {
            self.items.insert(pos, Candidate { folder, sample, days });
            self.items.truncate(MAX_GROUPS);
        }
    }
}

type Cache = BTreeMap<String, Verdict>;

impl Scan {
    pub(crate) fn review_with_disk_sage(&mut self, cancel: &AtomicBool, progress: impl Fn(usize, usize)) {
        let started = Instant::now();
        let status = Model::open().and_then(|model| {
            let store = Store::at(model.cache_path());
            self.review_candidates(&store, cancel, progress, |packet| {
                model.infer(packet, cancel, started + BUDGET)
            })
        });
        self.effort.walk += started.elapsed();
        self.cancelled |= cancel.load(Ordering::Relaxed);
        self.disk_sage = Some(status);
    }

    fn review_candidates(
        &mut self,
        store: &Store,
        cancel: &AtomicBool,
        progress: impl Fn(usize, usize),
        mut infer: impl FnMut(&str) -> Result<Verdict, String>,
    ) -> Result<String, String> {
        let shortlist = std::mem::take(&mut self.candidates);
        if shortlist.eligible == 0 {
            return Ok("DiskSage found no additional matching files at least 14 days old.".into());
        }
        let saved: Cache = store.read("reviews").unwrap_or_default();
        let mut current = Cache::new();
        let mut fresh = 0;
        let mut reviewed = 0;
        let mut suggestions = Vec::new();
        let mut failure = None;
        let total = shortlist.items.len();
        for (i, candidate) in shortlist.items.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err("DiskSage review cancelled.".into());
            }
            let packet = candidate.packet();
            let verdict = if let Some(answer) = current.get(&packet).or_else(|| saved.get(&packet)) {
                answer.clone()
            } else if fresh < MAX_CALLS && failure.is_none() {
                progress(i, total);
                fresh += 1;
                match infer(&packet) {
                    Ok(answer) => answer,
                    Err(error) => {
                        failure = Some(error);
                        continue;
                    }
                }
            } else {
                continue;
            };
            reviewed += 1;
            suggestions.extend(candidate.suggestion(&verdict));
            current.insert(packet, verdict);
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("DiskSage review cancelled.".into());
        }
        let summary = format!("DiskSage reviewed {reviewed} of {} groups. {} flagged for inspection only.", shortlist.eligible, suggestions.len());
        self.groups.splice(0..0, suggestions);
        if current != saved && store.write("reviews", &current).is_err() {
            return Err(format!("{summary} Could not save the local review cache."));
        }
        match failure {
            Some(error) => Err(format!("{summary} {error}")),
            None => Ok(summary),
        }
    }
}

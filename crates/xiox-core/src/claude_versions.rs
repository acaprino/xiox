//! Superseded Claude Code native versions (`%USERPROFILE%\.local\share\claude\versions`).
//!
//! The native Windows installer of Claude Code keeps earlier binaries under
//! `.local\share\claude\versions\<semver>`. Deleting the folder blindly would
//! remove the active version; this native item always keeps the highest semver,
//! the most recently modified entry, and any version referenced by
//! `.local\bin\claude.exe` or `.local\share\claude\current`.

use std::cmp::Ordering as CmpOrdering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use xiox_rules::{Env, Guard};

use crate::native::{NativeCleaned, NativeCtx, NativeFound, NativeItem};

/// Selection key: `native:claude_old_versions`.
pub const ID: &str = "claude_old_versions";
pub const LABEL: &str = "Old Claude Code versions";
pub const DESCRIPTION: &str =
    "Removes superseded Claude Code binaries in .local\\share\\claude\\versions, keeping the active and newest installed version.";
pub const WARNING: &str = "Close Claude Code first. Keeps the active and newest installed version; older versions cannot be rolled back to without re-downloading.";

/// Parsed `major.minor.patch[-pre]` version number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: String,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, false) => CmpOrdering::Greater,
                (false, true) => CmpOrdering::Less,
                _ => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

/// Parses a version entry name such as `2.1.34`, `2.1.34.exe`, or `2.1.34-beta.1`.
pub fn parse_semver(name: &str) -> Option<SemVer> {
    let trimmed = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .unwrap_or(name);
    let (core, pre) = match trimmed.split_once('-') {
        Some((c, p)) => (c, p.to_string()),
        None => (trimmed, String::new()),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer { major, minor, patch, pre })
}

/// One candidate entry inside `.local\share\claude\versions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub reparse: bool,
    pub bytes: u64,
    pub files: u64,
    pub modified_secs: u64,
}

/// Filesystem seam for inspecting and removing superseded Claude Code versions.
pub trait ClaudeFs {
    fn versions_dir(&self, env: &Env) -> Option<PathBuf>;
    fn active_targets(&self, env: &Env) -> Vec<PathBuf>;
    fn list_entries(&self, dir: &Path, cancel: &AtomicBool) -> Vec<VersionEntry>;
    fn remove_entry(&self, entry: &VersionEntry, guard: &Guard, cancel: &AtomicBool) -> Result<u64, String>;
}

fn norm_key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_ascii_lowercase()
}

/// Selects only superseded version entries, always preserving:
/// 1. the highest semver,
/// 2. the most recently modified entry,
/// 3. any entry targeted by `.local\bin\claude.exe` or `.local\share\claude\current`.
pub fn removable_entries<'a>(entries: &'a [VersionEntry], active_targets: &[PathBuf]) -> Vec<&'a VersionEntry> {
    let parsed: Vec<(&VersionEntry, SemVer)> = entries
        .iter()
        .filter(|e| !e.reparse)
        .filter_map(|e| parse_semver(&e.name).map(|v| (e, v)))
        .collect();
    if parsed.len() < 2 {
        return Vec::new();
    }
    let mut keep: HashSet<String> = active_targets.iter().map(|p| norm_key(p)).collect();
    if let Some((newest_ver, _)) = parsed.iter().max_by(|(_, a), (_, b)| a.cmp(b)) {
        keep.insert(norm_key(&newest_ver.path));
    }
    if let Some((newest_mtime, _)) = parsed
        .iter()
        .filter(|(e, _)| e.modified_secs > 0)
        .max_by_key(|(e, _)| e.modified_secs)
    {
        keep.insert(norm_key(&newest_mtime.path));
    }
    let mut out: Vec<&VersionEntry> = parsed
        .into_iter()
        .map(|(e, _)| e)
        .filter(|e| !keep.contains(&norm_key(&e.path)))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn analyze(fs: &dyn ClaudeFs, env: &Env, cancel: &AtomicBool) -> NativeFound {
    let mut out = NativeFound::default();
    let Some(dir) = fs.versions_dir(env) else {
        return out;
    };
    let entries = fs.list_entries(&dir, cancel);
    if cancel.load(Ordering::Relaxed) {
        return out;
    }
    let active = fs.active_targets(env);
    for entry in removable_entries(&entries, &active) {
        out.detail.push(format!(
            "{} — {} ({})",
            entry.name,
            entry.path.display(),
            crate::sys::fmt_size(entry.bytes)
        ));
        out.count += 1;
        out.files = out.files.saturating_add(entry.files);
        out.bytes = out.bytes.saturating_add(entry.bytes);
        out.items.push(entry.name.clone());
        out.candidates.push(crate::native::NativeCandidate {
            path: entry.path.clone(),
            bytes: entry.bytes,
            files: entry.files,
        });
    }
    out
}

pub fn clean(
    fs: &dyn ClaudeFs,
    env: &Env,
    guard: &Guard,
    found: &NativeFound,
    cancel: &AtomicBool,
) -> NativeCleaned {
    let mut out = NativeCleaned::default();
    if found.items.is_empty() || cancel.load(Ordering::Relaxed) {
        return out;
    }
    let Some(dir) = fs.versions_dir(env) else {
        return out;
    };
    let entries = fs.list_entries(&dir, cancel);
    if cancel.load(Ordering::Relaxed) {
        return out;
    }
    let active = fs.active_targets(env);
    let fresh = removable_entries(&entries, &active);
    for name in &found.items {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Some(entry) = fresh.iter().copied().find(|e| e.name.eq_ignore_ascii_case(name)) else {
            out.note(format!("{name}: active or already gone, left alone."));
            continue;
        };
        match fs.remove_entry(entry, guard, cancel) {
            Ok(freed) => {
                out.freed = out.freed.saturating_add(freed);
                out.removed += 1;
                out.done.push(format!("{} ({})", entry.name, crate::sys::fmt_size(freed)));
            }
            Err(e) => {
                out.failed += 1;
                out.note(format!("{}: {e}", entry.name));
            }
        }
    }
    out
}

fn run_analyze(ctx: &NativeCtx) -> NativeFound {
    analyze(&win::RealClaudeFs, ctx.env, ctx.cancel)
}

fn run_clean(ctx: &NativeCtx, found: &NativeFound) -> NativeCleaned {
    clean(&win::RealClaudeFs, ctx.env, ctx.guard, found, ctx.cancel)
}

pub fn items() -> Vec<NativeItem> {
    vec![NativeItem {
        id: ID,
        group: crate::rules::EMBEDDED_GROUP,
        label: LABEL,
        description: DESCRIPTION,
        warning: Some(WARNING),
        warning_extra: None,
        default_on: false,
        needs_admin: false,
        running: &["claude.exe"],
        needs_preview: true,
        analyze: run_analyze,
        clean: run_clean,
    }]
}

mod win {
    use std::os::windows::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::UNIX_EPOCH;

    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    use xiox_rules::{Env, Guard};

    use super::{ClaudeFs, VersionEntry};

    pub struct RealClaudeFs;

    fn is_reparse(md: &std::fs::Metadata) -> bool {
        md.file_type().is_symlink() || md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    fn mtime_secs(md: &std::fs::Metadata) -> u64 {
        md.modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs())
    }

    fn dir_measure(dir: &Path, cancel: &AtomicBool) -> (u64, u64) {
        let mut bytes = 0u64;
        let mut files = 0u64;
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let Ok(rd) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in rd.flatten() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(md) = e.metadata() else {
                    continue;
                };
                if is_reparse(&md) {
                    continue;
                }
                if md.is_dir() {
                    stack.push(e.path());
                } else if md.is_file() {
                    bytes = bytes.saturating_add(md.len());
                    files += 1;
                }
            }
        }
        (bytes, files)
    }

    fn delete_dir_checked(dir: &Path, guard: &Guard, cancel: &AtomicBool) -> Result<u64, String> {
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cleanup interrupted".into());
            }
            dirs.push(d.clone());
            let rd = std::fs::read_dir(&d).map_err(|e| e.to_string())?;
            for e in rd.flatten() {
                let path = e.path();
                let md = std::fs::symlink_metadata(&path).map_err(|err| err.to_string())?;
                if is_reparse(&md) {
                    return Err(format!("link left alone: {}", path.display()));
                }
                if md.is_dir() {
                    stack.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        let mut freed = 0u64;
        for f in files {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cleanup interrupted".into());
            }
            freed = freed.saturating_add(xiox_rules::delete_checked_with(&f, guard)?);
        }
        for d in dirs.into_iter().rev() {
            let _ = xiox_rules::delete_checked_with(&d, guard);
        }
        Ok(freed)
    }

    impl ClaudeFs for RealClaudeFs {
        fn versions_dir(&self, env: &Env) -> Option<PathBuf> {
            let profile = env.get("userprofile")?;
            let dir = Path::new(profile).join(".local").join("share").join("claude").join("versions");
            std::fs::symlink_metadata(&dir)
                .ok()
                .filter(|md| md.is_dir() && !is_reparse(md))
                .map(|_| dir)
        }

        fn active_targets(&self, env: &Env) -> Vec<PathBuf> {
            let Some(profile) = env.get("userprofile") else {
                return Vec::new();
            };
            let base = Path::new(profile).join(".local");
            let links = [
                base.join("bin").join("claude.exe"),
                base.join("share").join("claude").join("current"),
            ];
            let mut targets = Vec::new();
            for link in links {
                if let Ok(t) = std::fs::read_link(&link) {
                    let resolved = if t.is_absolute() {
                        t
                    } else if let Some(parent) = link.parent() {
                        parent.join(t)
                    } else {
                        t
                    };
                    targets.push(resolved);
                }
            }
            targets
        }

        fn list_entries(&self, dir: &Path, cancel: &AtomicBool) -> Vec<VersionEntry> {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for e in rd.flatten() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let path = e.path();
                let Ok(md) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                let Some(name) = e.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                let reparse = is_reparse(&md);
                let is_dir = md.is_dir() && !reparse;
                let (bytes, files) = if reparse {
                    (0, 0)
                } else if is_dir {
                    dir_measure(&path, cancel)
                } else {
                    (md.len(), 1)
                };
                out.push(VersionEntry {
                    name,
                    path,
                    is_dir,
                    reparse,
                    bytes,
                    files,
                    modified_secs: mtime_secs(&md),
                });
            }
            out
        }

        fn remove_entry(&self, entry: &VersionEntry, guard: &Guard, cancel: &AtomicBool) -> Result<u64, String> {
            if entry.is_dir {
                delete_dir_checked(&entry.path, guard, cancel)
            } else {
                xiox_rules::delete_checked_with(&entry.path, guard)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct FakeClaudeFs {
        dir: Option<PathBuf>,
        active: Vec<PathBuf>,
        entries: Vec<VersionEntry>,
        removed: RefCell<Vec<String>>,
    }

    impl ClaudeFs for FakeClaudeFs {
        fn versions_dir(&self, _env: &Env) -> Option<PathBuf> {
            self.dir.clone()
        }
        fn active_targets(&self, _env: &Env) -> Vec<PathBuf> {
            self.active.clone()
        }
        fn list_entries(&self, _dir: &Path, _cancel: &AtomicBool) -> Vec<VersionEntry> {
            self.entries.clone()
        }
        fn remove_entry(&self, entry: &VersionEntry, _guard: &Guard, _cancel: &AtomicBool) -> Result<u64, String> {
            self.removed.borrow_mut().push(entry.name.clone());
            Ok(entry.bytes)
        }
    }

    fn ver(name: &str, bytes: u64, mtime: u64, reparse: bool) -> VersionEntry {
        VersionEntry {
            name: name.into(),
            path: PathBuf::from(format!(r"C:\Users\u\.local\share\claude\versions\{name}")),
            is_dir: false,
            reparse,
            bytes,
            files: 1,
            modified_secs: mtime,
        }
    }

    #[test]
    fn parse_semver_handles_exe_and_prerelease_ordering() {
        let a = parse_semver("2.1.30.exe").unwrap();
        let b = parse_semver("2.1.34-beta.1").unwrap();
        let c = parse_semver("2.1.34").unwrap();
        assert!(a < b && b < c);
        assert!(parse_semver("current").is_none());
        assert!(parse_semver("1.2").is_none());
        assert!(parse_semver("1.2.3.4").is_none());
    }

    #[test]
    fn removable_entries_keeps_highest_newest_mtime_and_active_symlink() {
        let entries = vec![
            ver("2.0.1.exe", 200, 100, false),
            ver("2.0.5.exe", 250, 200, false),
            ver("2.0.9.exe", 300, 500, false), // newest mtime
            ver("2.1.0.exe", 350, 300, false), // highest semver
            ver("2.0.2.exe", 210, 150, false), // active symlink target
            ver("2.0.0.exe", 180, 50, true),   // reparse ignored
            ver("notes.txt", 10, 10, false),   // non-semver ignored
        ];
        let active = vec![PathBuf::from(r"\\?\C:\Users\u\.local\share\claude\versions\2.0.2.exe")];
        let rem: Vec<&str> = removable_entries(&entries, &active).into_iter().map(|e| e.name.as_str()).collect();
        assert_eq!(rem, vec!["2.0.1.exe", "2.0.5.exe"]);
    }

    #[test]
    fn analyze_and_clean_remove_only_superseded_versions() {
        let fs = FakeClaudeFs {
            dir: Some(PathBuf::from(r"C:\Users\u\.local\share\claude\versions")),
            active: vec![],
            entries: vec![
                ver("2.0.1.exe", 400, 100, false),
                ver("2.0.2.exe", 500, 200, false),
                ver("2.1.0.exe", 600, 300, false),
            ],
            removed: RefCell::new(Vec::new()),
        };
        let env = Env::default();
        let guard = Guard::new(&env);
        let cancel = AtomicBool::new(false);
        let found = analyze(&fs, &env, &cancel);
        assert_eq!(found.count, 2);
        assert_eq!(found.bytes, 900);
        assert_eq!(found.items, vec!["2.0.1.exe", "2.0.2.exe"]);

        let cleaned = clean(&fs, &env, &guard, &found, &cancel);
        assert_eq!(fs.removed.borrow().as_slice(), ["2.0.1.exe", "2.0.2.exe"]);
        assert_eq!((cleaned.removed, cleaned.failed, cleaned.freed), (2, 0, 900));
    }
}

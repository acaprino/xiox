//! Single directory search for both Git checkouts and working folders without Git.
use crate::history::scope::{FixedDrives, local_dir, unlinked_chain};
use crate::search::{inside_other_repo, is_git_repo, is_link};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use xiox_model::{is_system_dir, normalize_path, path_key};
use xiox_scanner::{has_project_marker, is_broad_dir, is_cloud_dir, is_online_only};

pub(crate) fn local(path: &Path, drives: &FixedDrives) -> bool {
    local_dir(&path.to_string_lossy()).is_ok() && drives.holds(path)
        && unlinked_chain(path).is_ok() && !is_cloud_dir(path)
}

pub(crate) fn skip(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "target" | "node_modules" | "dist" | "build" | "vendor" | "venv"
        | "__pycache__" | "out" | "coverage" | "obj" | "packages-cache")
}

pub(crate) fn source(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase().as_str(),
        "rs" | "ts" | "tsx" | "js" | "jsx" | "vue" | "svelte" | "go" | "py" | "java" | "kt"
        | "cs" | "php" | "rb" | "swift" | "c" | "cpp" | "h" | "hpp" | "dart" | "scala" | "ps1")
}

#[derive(Default)]
pub struct CopyCandidates {
    pub repositories: Vec<PathBuf>,
    pub folders: Vec<PathBuf>,
    pub complete: bool,
}

/// Search each directory once, even when session, project and drive roots overlap. Deepest
/// remaining budget first, so visiting a nested root cannot shorten the wider search.
pub fn copy_candidates(projects: &[PathBuf], roots: &[(PathBuf, usize)], stop: &dyn Fn() -> bool) -> CopyCandidates {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let temp = path_key(&std::env::temp_dir());
    let drives = FixedDrives::default();
    let mut pending = BTreeMap::<usize, Vec<(PathBuf, bool)>>::new();
    let mut seen = HashSet::new();
    let mut selected = HashSet::new();
    let mut found = CopyCandidates::default();
    let parents: HashSet<_> = projects.iter().filter_map(|p| p.parent().map(path_key)).collect();
    let containers: HashSet<_> = projects.iter().flat_map(|p| p.ancestors().map(path_key)).collect();
    for (path, depth) in roots {
        pending.entry(*depth).or_default().push((normalize_path(path), true));
    }
    let mut complete = true;
    while let Some((depth, dirs)) = pending.pop_last() {
        for (dir, root) in dirs {
            if stop() || seen.len() >= 24_000 { return found; }
            let key = path_key(&dir);
            if !seen.insert(key.clone()) { continue; }
            // Descendants came from a checked parent and an ordinary directory entry.
            if root {
                if !local(&dir, &drives) || inside_other_repo(&dir) { continue; }
            } else if is_cloud_dir(&dir) {
                continue;
            }
            if is_git_repo(&dir) {
                // A linked worktree has a .git file. Never descend into it or treat it as a plain folder.
                if dir.join(".git").symlink_metadata().is_ok_and(|m| m.is_dir() && !is_link(&m)) {
                    found.repositories.push(dir);
                }
                continue;
            }
            let sibling = dir.parent().is_some_and(|p| parents.contains(&path_key(p)));
            let profile = home.as_deref().filter(|_| !crate::key_within(&key, &temp));
            let eligible = !containers.contains(&key) && key != temp && !is_broad_dir(&dir, profile)
                && !dir.ancestors().skip(1).any(|p| selected.contains(&path_key(p)));
            if depth == 0 && !eligible { continue; }
            let mut files = Vec::new();
            let mut children = Vec::new();
            let mut sources = 0;
            // A sibling may be an old version with no surviving project marker.
            if depth != 0 || !sibling {
                let Ok(entries) = fs::read_dir(&dir) else { continue };
                for (i, entry) in entries.flatten().enumerate() {
                    if stop() { return found; }
                    if i == 4096 {
                        complete = false;
                        break;
                    }
                    let Ok(meta) = entry.metadata() else { continue };
                    if is_link(&meta) || is_online_only(&meta) { continue; }
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if meta.is_dir() {
                        if !skip(&name) && !is_system_dir(&name, dir.parent().is_none()) {
                            children.push((name, entry.path()));
                        }
                    } else if eligible && meta.is_file() {
                        sources += usize::from(source(&entry.path()));
                        files.push(name);
                    }
                }
            }
            if eligible && (sibling || sources >= 3 || has_project_marker(
                &dir, &files.iter().map(String::as_str).collect::<Vec<_>>(),
                &children.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
            )) {
                if found.folders.len() < 160 {
                    selected.insert(key);
                    found.folders.push(dir);
                } else {
                    complete = false;
                }
            }
            if depth > 0 {
                let next = pending.entry(depth - 1).or_default();
                let room = 24_000usize.saturating_sub(next.len());
                if children.len() > room { complete = false; }
                next.extend(children.into_iter().take(room).map(|(_, p)| (p, false)));
            }
        }
    }
    found.complete = complete;
    found
}

/// Source module and declaration names only. No absolute paths, string literals, file bodies or session text.
pub(crate) fn add_module(names: &mut BTreeSet<String>, path: &Path) {
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()).filter(|s| distinctive(s)) {
        names.insert(stem.to_ascii_lowercase());
    }
}

pub(crate) fn add_declarations(names: &mut BTreeSet<String>, data: &[u8]) {
    let bytes = &data[..data.len().min(8192)];
    if !bytes.contains(&0) {
        names.extend(String::from_utf8_lossy(bytes).lines().filter_map(declaration).take(4).map(str::to_ascii_lowercase));
    }
}

fn distinctive(name: &str) -> bool {
    (5..=48).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && !matches!(name.to_ascii_lowercase().as_str(), "index" | "types" | "utils" | "config" | "tests" | "setup"
            | "build" | "helpers" | "common" | "constants" | "default" | "server" | "client" | "models" | "routes")
}

fn declaration(line: &str) -> Option<&str> {
    let mut words = line.split_whitespace();
    let mut word = words.next()?;
    while matches!(word, "pub" | "pub(crate)" | "export" | "async" | "public" | "private" | "static" | "default") {
        word = words.next()?;
    }
    if !matches!(word, "fn" | "func" | "def" | "function" | "class" | "struct" | "enum" | "interface" | "trait") {
        return None;
    }
    let name = words.next()?.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next()?;
    distinctive(name).then_some(name)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn finds_distant_checkout_without_git_and_ignores_nested_repos_and_generated_code() {
        let temp = tempfile::tempdir().unwrap();
        let root = normalize_path(temp.path());
        let copy = root.join("archive").join("renamed");
        for path in [&copy, &root.join("worktree"), &root.join("node_modules").join("package")] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("Cargo.toml"), "").unwrap();
        }
        fs::write(root.join("worktree").join(".git"), "gitdir: elsewhere").unwrap();
        fs::create_dir_all(copy.join("target")).unwrap();
        fs::write(copy.join("target").join("generated.rs"), "fn generated() {}").unwrap();
        fs::write(copy.join("accounts.rs"), "pub fn reconcile() {}\nstruct Payment;\nconst KEY: &str = \"secret\";").unwrap();
        let repo = root.join("original");
        fs::create_dir_all(repo.join(".git")).unwrap();
        let roots = [(root.clone(), 3), (copy.clone(), 0), (root, 1)];
        let result = copy_candidates(&[], &roots, &|| false);
        assert!(result.complete);
        assert_eq!(result.repositories, [repo]);
        assert_eq!(result.folders, [copy.clone()]);
        let evidence = crate::folder_evidence(&result.folders, &[], std::time::Duration::from_secs(5), &Default::default());
        assert_eq!(evidence.signatures.len(), 1);
        assert_eq!(evidence.signatures[0].1, crate::project_signature(&copy, &|| false));
        assert_eq!(evidence.signatures[0].1,
            ["accounts", "payment", "reconcile"].map(str::to_string).into_iter().collect());
        assert!(!copy_candidates(&[], &roots, &|| true).complete);
    }
}

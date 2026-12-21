//! Read-only project discovery for the desktop's optional similarity search.
use crate::history::scope::{FixedDrives, local_dir, unlinked_chain};
use crate::search::{inside_other_repo, is_git_repo, is_link};
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use xiox_model::{is_system_dir, normalize_path, path_key};
use xiox_scanner::{has_project_marker, is_broad_dir, is_cloud_dir, is_online_only};

fn local(path: &Path, drives: &FixedDrives) -> bool {
    local_dir(&path.to_string_lossy()).is_ok() && drives.holds(path)
        && unlinked_chain(path).is_ok() && !is_cloud_dir(path)
}

fn skip(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "target" | "node_modules" | "dist" | "build" | "vendor" | "venv"
        | "__pycache__" | "out" | "coverage" | "obj" | "packages-cache")
}

fn source(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase().as_str(),
        "rs" | "ts" | "tsx" | "js" | "jsx" | "vue" | "svelte" | "go" | "py" | "java" | "kt"
        | "cs" | "php" | "rb" | "swift" | "c" | "cpp" | "h" | "hpp" | "dart" | "scala" | "ps1")
}

/// Walk shallowly, including projects with no artifacts. Stop at any checkout, even a .git file.
/// The caller supplies the bounded search roots in priority order, already limited to the requested scope.
pub fn plain_projects_under(roots: &[(PathBuf, usize)], stop: &dyn Fn() -> bool) -> (Vec<PathBuf>, bool) {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let temp = path_key(&std::env::temp_dir());
    let drives = FixedDrives::default();
    let mut pending = VecDeque::new();
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for (path, depth) in roots {
        if stop() { return (found, false); }
        let dir = normalize_path(path);
        if local(&dir, &drives) && !inside_other_repo(&dir) {
            pending.push_back((dir, *depth));
        }
    }
    let mut complete = true;
    while let Some((dir, depth)) = pending.pop_front() {
        if stop() || found.len() >= 96 || seen.len() + pending.len() > 24_000 {
            return (found, false);
        }
        let key = path_key(&dir);
        if !seen.insert(key.clone()) || is_git_repo(&dir) || is_cloud_dir(&dir) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        let mut files = Vec::new();
        let mut children = Vec::new();
        let mut sources = 0;
        for (i, entry) in entries.flatten().enumerate() {
            if stop() { return (found, false); }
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
            } else if meta.is_file() {
                sources += usize::from(source(&entry.path()));
                files.push(name);
            }
        }
        // Temp itself is a container. Its children can be working copies even under AppData.
        let profile = home.as_deref().filter(|_| !crate::key_within(&key, &temp));
        if key != temp && !is_broad_dir(&dir, profile) && (sources >= 3 || has_project_marker(
            &dir, &files.iter().map(String::as_str).collect::<Vec<_>>(),
            &children.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
        )) {
            found.push(dir);
        } else if depth > 0 {
            pending.extend(children.into_iter().map(|(_, p)| (p, depth - 1)));
        }
    }
    (found, complete)
}

/// Source module and declaration names only. No absolute paths, string literals, file bodies or session text.
pub fn project_signature(root: &Path, stop: &dyn Fn() -> bool) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    if !local(root, &FixedDrives::default()) { return names; }
    let mut pending = VecDeque::from([root.to_path_buf()]);
    let mut files = Vec::new();
    let mut remaining = 4000usize;
    'walk: while let Some(dir) = pending.pop_front() {
        if stop() { return BTreeSet::new(); }
        if dir != root && (is_git_repo(&dir) || is_cloud_dir(&dir)) { continue; }
        let Ok(read) = fs::read_dir(&dir) else { continue };
        for entry in read.flatten() {
            if remaining == 0 { break 'walk; }
            remaining -= 1;
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if skip(&name) || is_system_dir(&name, false) { continue; }
            let Ok(meta) = entry.metadata() else { continue };
            if is_link(&meta) || is_online_only(&meta) { continue; }
            let path = entry.path();
            if meta.is_dir() {
                pending.push_back(path);
            } else if meta.is_file() && source(&path) && !name.ends_with(".min.js") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()).filter(|s| distinctive(s)) {
                    names.insert(stem.to_ascii_lowercase());
                }
                files.push(path);
            }
        }
    }
    // Sample across the tree instead of taking just the first package of a monorepo.
    files.sort();
    for path in files.iter().step_by(files.len().div_ceil(24).max(1)) {
        if stop() { return BTreeSet::new(); }
        let Ok(file) = fs::File::open(path) else { continue };
        let mut bytes = Vec::new();
        if file.take(8192).read_to_end(&mut bytes).is_err() || bytes.contains(&0) { continue; }
        let text = String::from_utf8_lossy(&bytes);
        names.extend(text.lines().filter_map(declaration).take(4).map(str::to_ascii_lowercase));
    }
    names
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
        let roots = [(root, 3)];
        assert_eq!(plain_projects_under(&roots, &|| false), (vec![copy.clone()], true));
        assert_eq!(project_signature(&copy, &|| false),
            ["accounts", "payment", "reconcile"].map(str::to_string).into_iter().collect());
        assert_eq!(plain_projects_under(&roots, &|| true), (Vec::new(), false));
    }
}

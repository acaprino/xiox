//! Bytecode caches of known local Python installations and tools.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use xiox_rules::Env;

use super::cache_files::{file, local_metadata, ordinary};
use crate::native::{NativeCleaned, NativeCtx, NativeFound, NativeItem};

fn roots(env: &Env) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(local) = env.get("localappdata").map(Path::new) {
        for (installs, prefix) in [
            (local.join(r"Programs\Python"), "Python"),
            (local.join("Python"), "pythoncore-"),
        ] {
            if !local_metadata(&installs).is_some_and(|md| md.is_dir()) {
                continue;
            }
            for entry in fs::read_dir(installs).into_iter().flatten().flatten() {
                let path = entry.path();
                if entry.file_name().to_string_lossy().starts_with(prefix)
                    && entry.metadata().is_ok_and(|md| ordinary(&md) && md.is_dir())
                    && file(&path.join("python.exe"))
                {
                    roots.push(path.join("Lib"));
                }
            }
        }
        let venv = local.join(r"camoufox\Codex\venv");
        if local_metadata(&venv.join("pyvenv.cfg")).is_some_and(|md| md.is_file()) {
            roots.push(venv.join("Lib"));
        }
        roots.push(local.join("hermes"));
    }
    if let Some(home) = env.get("userprofile").map(Path::new) {
        roots.extend([
            home.join(r".antigravity-ide\extensions"),
            home.join(r".gemini\antigravity"),
            home.join(r".gemini\antigravity-cli"),
        ]);
    }
    roots
}

fn bytecode_with_source(path: &Path) -> bool {
    let Some(cache) = path.parent() else {
        return false;
    };
    if !cache
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("__pycache__"))
    {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
        return false;
    };
    if !path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pyc"))
    {
        return false;
    }
    let Some((module, tag)) = stem.rsplit_once(".cpython-") else {
        return false;
    };
    let version = tag.split_once(".opt-").map_or(tag, |(version, _)| version);
    if module.is_empty()
        || version.len() < 2
        || !version.bytes().all(|c| c.is_ascii_digit())
        || !matches!(&tag[version.len()..], "" | ".opt-1" | ".opt-2")
    {
        return false;
    }
    cache
        .parent()
        .is_some_and(|parent| file(&parent.join(format!("{module}.py"))))
}

fn analyze(ctx: &NativeCtx) -> NativeFound {
    let mut found = NativeFound::default();
    let mut pending = roots(ctx.env);
    pending.retain(|root| local_metadata(root).is_some_and(|md| md.is_dir()));
    while let Some(dir) = pending.pop() {
        if ctx.cancel.load(Ordering::Relaxed) {
            return NativeFound::default();
        }
        if ctx.guard.protected(&dir).is_some() || !local_metadata(&dir).is_some_and(|md| md.is_dir()) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            found.skipped += 1;
            continue;
        };
        for entry in entries {
            if ctx.cancel.load(Ordering::Relaxed) {
                return NativeFound::default();
            }
            let Ok(entry) = entry else {
                found.skipped += 1;
                continue;
            };
            let Ok(md) = entry.metadata() else {
                found.skipped += 1;
                continue;
            };
            if !ordinary(&md) {
                continue;
            }
            let path = entry.path();
            if md.is_dir() {
                pending.push(path);
            } else if md.is_file() && bytecode_with_source(&path) {
                let Ok((key, bytes)) = xiox_rules::preview_regular_file(&path, ctx.guard) else {
                    found.skipped += 1;
                    continue;
                };
                let Ok(preview) = serde_json::to_string(&(&path, key)) else {
                    continue;
                };
                found.items.push(preview);
                found.candidates.push(crate::native::NativeCandidate {
                    path,
                    bytes,
                    files: 1,
                });
                found.count += 1;
                found.files += 1;
                found.bytes = found.bytes.saturating_add(bytes);
            }
        }
    }
    found.items.sort();
    found
}

fn clean(ctx: &NativeCtx, found: &NativeFound) -> NativeCleaned {
    let mut done = NativeCleaned::default();
    let roots = roots(ctx.env);
    let mut changed = 0;
    for item in &found.items {
        if ctx.cancel.load(Ordering::Relaxed) {
            done.note("Cleanup interrupted".into());
            break;
        }
        let Ok((path, key)) = serde_json::from_str::<(PathBuf, String)>(item) else {
            continue;
        };
        if !roots.iter().any(|root| path.starts_with(root))
            || ctx.guard.protected(&path).is_some()
            || !local_metadata(&path).is_some_and(|md| md.is_file())
            || !bytecode_with_source(&path)
        {
            changed += 1;
            continue;
        }
        match xiox_rules::delete_previewed_file(&path, ctx.guard, &key) {
            Ok(bytes) => {
                done.freed = done.freed.saturating_add(bytes);
                done.removed += 1;
                done.files += 1;
            }
            Err(error) => {
                done.failed += 1;
                done.note(format!("{}: {error}", path.display()));
            }
        }
    }
    if changed > 0 {
        done.note(format!("{changed} cache entries changed or disappeared since Analyze."));
    }
    done
}

pub(crate) fn item() -> NativeItem {
    NativeItem {
        id: "python_bytecode",
        group: crate::rules::EMBEDDED_GROUP,
        label: "Python bytecode caches",
        description:
            "Removes regenerable bytecode from local Python, Camoufox's virtual environment, Hermes and Antigravity.",
        warning: None,
        warning_extra: None,
        default_on: false,
        needs_admin: false,
        running: &["python.exe", "pythonw.exe", "python3.exe", "python3w.exe"],
        needs_preview: true,
        analyze,
        clean,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::AtomicBool;
    use xiox_model::normalize_path;
    use xiox_rules::Guard;

    #[test]
    fn removes_only_previewed_regenerable_bytecode_from_known_roots() {
        let temp = tempfile::tempdir().unwrap();
        let home = normalize_path(&temp.path().canonicalize().unwrap());
        let local = home.join(r"AppData\Local");
        let env = Env(HashMap::from([
            ("localappdata".to_owned(), local.display().to_string()),
            ("userprofile".to_owned(), home.display().to_string()),
        ]));
        let guard = Guard::new(&env);
        let cancel = AtomicBool::new(false);
        let ctx = NativeCtx {
            projects: None,
            env: &env,
            guard: &guard,
            cancel: &cancel,
        };
        let paths = [
            (local.join(r"Programs\Python\Python313"), "python.exe"),
            (local.join(r"Python\pythoncore-3.14-64"), "python.exe"),
            (local.join(r"camoufox\Codex\venv"), "pyvenv.cfg"),
        ];
        let mut caches = Vec::new();
        for (root, marker) in paths {
            let lib = root.join("Lib");
            let cache = lib.join("__pycache__");
            fs::create_dir_all(&cache).unwrap();
            fs::write(root.join(marker), b"").unwrap();
            fs::write(lib.join("example.py"), b"x = 1").unwrap();
            fs::write(lib.join("sourceless.pyc"), b"keep").unwrap();
            fs::write(cache.join("sourceless.cpython-313.pyc"), b"keep").unwrap();
            fs::write(cache.join("example.cpython-3-backup.pyc"), b"keep").unwrap();
            fs::write(cache.join("example.cpython-313.opt-1.pyc"), b"cache").unwrap();
            caches.push(cache);
        }
        let found = analyze(&ctx);
        assert_eq!((found.files, found.bytes), (3, 15), "{found:?}");
        let new_cache = caches[0].join("example.cpython-313.opt-2.pyc");
        fs::write(&new_cache, b"new").unwrap();
        let replaced = caches[1].join("example.cpython-313.opt-1.pyc");
        fs::rename(&replaced, caches[1].join("old-entry")).unwrap();
        fs::write(&replaced, b"other").unwrap();
        let cleaned = clean(&ctx, &found);
        assert_eq!(
            (cleaned.files, cleaned.freed, cleaned.failed),
            (2, 10, 1),
            "{cleaned:?}"
        );
        assert!(new_cache.is_file() && replaced.is_file());
        for cache in caches {
            assert!(cache.join("sourceless.cpython-313.pyc").is_file());
            assert!(cache.join("example.cpython-3-backup.pyc").is_file());
            assert!(cache.parent().unwrap().join("example.py").is_file());
        }
    }
}

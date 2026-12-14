//! Unused Rust toolchains managed by rustup (`%RUSTUP_HOME%\toolchains`).
//!
//! Static XML rules cannot tell which installed toolchains are active, default,
//! or pinned by directory overrides. This native item reads `settings.toml` and
//! `RUSTUP_TOOLCHAIN`, keeps every referenced toolchain, and uninstalls only the
//! remaining unused toolchains through `rustup.exe toolchain uninstall`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use xiox_rules::Env;

use crate::native::{NativeCleaned, NativeCtx, NativeFound, NativeItem};

mod pins;
pub use pins::KnownProjects;

/// Selection key: `native:rustup_old_toolchains`.
pub const ID: &str = "rustup_old_toolchains";
pub(crate) const KEY: &str = "native:rustup_old_toolchains";
pub const LABEL: &str = "Unused Rust toolchains";
pub const DESCRIPTION: &str =
    "Removes installed rustup toolchains that are neither the default toolchain nor referenced by rustup directory overrides or RUSTUP_TOOLCHAIN.";
pub const WARNING: &str = "Keeps the default, overrides, RUSTUP_TOOLCHAIN and pins in known projects. Projects outside the configured folders and the last Developers scan may need to download their toolchain again.";

/// Subset of `settings.toml` needed to protect active toolchains.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RustupSettings {
    pub default_toolchain: Option<String>,
    pub overrides: Vec<String>,
}

/// One entry inside `<rustup_home>\toolchains`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainEntry {
    pub name: String,
    pub path: PathBuf,
    pub reparse: bool,
}

/// Read-only filesystem & environment view for rustup inspection.
pub trait RustupFs {
    fn rustup_home(&self, env: &Env) -> Option<PathBuf>;
    fn read_settings(&self, home: &Path) -> Result<String, String>;
    fn env_toolchain(&self) -> Option<String>;
    fn project_pins(&self, cancel: &AtomicBool) -> Result<Vec<String>, String>;
    fn list_toolchains(&self, home: &Path) -> Vec<ToolchainEntry>;
    fn dir_size(&self, dir: &Path, cancel: &AtomicBool) -> (u64, u64);
}

/// Invokes `rustup.exe toolchain uninstall <name>`.
pub trait RustupRunner {
    fn uninstall(&self, name: &str) -> Result<(), String>;
}

/// Parses `default_toolchain` and `[overrides]` values from rustup's `settings.toml`.
pub fn parse_settings_toml(text: &str) -> RustupSettings {
    let mut out = RustupSettings::default();
    let mut in_overrides = false;
    for raw in text.lines() {
        let line = strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            in_overrides = section == "overrides";
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let Some(parsed) = parse_toml_string(val.trim()) else {
            continue;
        };
        if parsed.is_empty() {
            continue;
        }
        if !in_overrides && key == "default_toolchain" {
            out.default_toolchain = Some(parsed);
        } else if in_overrides {
            out.overrides.push(parsed);
        }
    }
    out
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (i, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &line[..i],
            _ => {}
        }
    }
    line
}

fn parse_toml_string(raw: &str) -> Option<String> {
    if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
        let inner = &raw[1..raw.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next()? {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else {
                out.push(c);
            }
        }
        return Some(out);
    }
    if raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2 {
        return Some(raw[1..raw.len() - 1].to_string());
    }
    None
}

/// Rejects path separators, traversal, NUL, control characters, and leading `-` (CLI flag safety).
pub fn is_safe_toolchain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains(['\\', '/', '\0', '\r', '\n'])
        && !name.contains("..")
        && !name.chars().any(char::is_control)
}

/// True when `dir_name` matches a protected spec (exact match or `<spec>-<triple>` prefix).
pub fn is_protected_toolchain(dir_name: &str, protected: &[String]) -> bool {
    let low = dir_name.to_ascii_lowercase();
    protected.iter().any(|spec| {
        let s = spec.trim().to_ascii_lowercase();
        !s.is_empty() && (low == s || low.starts_with(&format!("{s}-"))
            || (s.bytes().all(|c| c.is_ascii_digit() || c == b'.') && low.starts_with(&format!("{s}."))))
    })
}

fn protected_specs(settings: &RustupSettings, env_tc: Option<String>) -> Vec<String> {
    let mut specs = Vec::new();
    if let Some(def) = &settings.default_toolchain {
        specs.push(def.clone());
    }
    specs.extend(settings.overrides.iter().cloned());
    if let Some(tc) = env_tc.filter(|s| !s.trim().is_empty()) {
        specs.push(tc);
    }
    specs
}

/// Returns unused toolchain entries (fail-closed if `settings.toml` has no default or <=1 toolchain).
fn find_unused(fs: &dyn RustupFs, home: &Path, cancel: &AtomicBool) -> Result<Vec<ToolchainEntry>, String> {
    let raw = fs.read_settings(home)?;
    let settings = parse_settings_toml(&raw);
    if settings.default_toolchain.is_none() {
        return Err("rustup settings.toml has no default_toolchain; leaving toolchains untouched.".into());
    }
    let entries = fs.list_toolchains(home);
    if entries.len() <= 1 {
        return Ok(Vec::new());
    }
    let mut protected = protected_specs(&settings, fs.env_toolchain());
    protected.extend(fs.project_pins(cancel)?);
    let mut seen = HashSet::new();
    let mut unused = Vec::new();
    for entry in entries {
        if entry.reparse || !is_safe_toolchain_name(&entry.name) {
            continue;
        }
        if is_protected_toolchain(&entry.name, &protected) {
            continue;
        }
        if seen.insert(entry.name.to_ascii_lowercase()) {
            unused.push(entry);
        }
    }
    unused.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(unused)
}

pub fn analyze(fs: &dyn RustupFs, env: &Env, cancel: &AtomicBool) -> NativeFound {
    let mut out = NativeFound::default();
    let Some(home) = fs.rustup_home(env) else {
        return out;
    };
    let unused = match find_unused(fs, &home, cancel) {
        Ok(list) => list,
        Err(why) => {
            out.skipped += 1;
            out.detail.push(why);
            return out;
        }
    };
    for entry in unused {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let (bytes, files) = fs.dir_size(&entry.path, cancel);
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        out.detail.push(format!(
            "{} — {} ({})",
            entry.name,
            entry.path.display(),
            crate::sys::fmt_size(bytes)
        ));
        out.count += 1;
        out.files = out.files.saturating_add(files);
        out.bytes = out.bytes.saturating_add(bytes);
        out.items.push(entry.name);
        out.candidates.push(crate::native::NativeCandidate {
            path: entry.path,
            bytes,
            files,
        });
    }
    out
}

/// Keep the names, locations and byte totals aligned for the rows the user chose.
pub(crate) fn selection(found: &NativeFound, indices: impl Iterator<Item = usize>) -> NativeFound {
    let mut out = NativeFound::default();
    for i in indices {
        let Some((name, candidate)) = found.items.get(i).zip(found.candidates.get(i)) else {
            continue;
        };
        out.items.push(name.clone());
        out.candidates.push(candidate.clone());
        out.files += candidate.files;
        out.bytes = out.bytes.saturating_add(candidate.bytes);
        out.count += 1;
        out.detail.extend(found.detail.get(i).cloned());
    }
    out
}

pub fn clean(
    fs: &dyn RustupFs,
    runner: &dyn RustupRunner,
    env: &Env,
    found: &NativeFound,
    cancel: &AtomicBool,
) -> NativeCleaned {
    let mut out = NativeCleaned::default();
    if found.items.is_empty() || cancel.load(Ordering::Relaxed) {
        return out;
    }
    let Some(home) = fs.rustup_home(env) else {
        out.failed += found.items.len() as u64;
        out.note("RUSTUP_HOME not found.".into());
        return out;
    };
    for (i, name) in found.items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if !is_safe_toolchain_name(name) {
            out.failed += 1;
            out.note(format!("Skipped unsafe toolchain name: {name}"));
            continue;
        }
        let Some(shown) = found.candidates.get(i) else {
            out.note(format!("{name}: missing preview, left alone."));
            continue;
        };
        // Re-read pins for each choice: uninstalling another toolchain can take time.
        let fresh = match find_unused(fs, &home, cancel) {
            Ok(list) => list,
            Err(why) => {
                out.failed += (found.items.len() - i) as u64;
                out.note(why);
                break;
            }
        };
        let Some(entry) = fresh.iter().find(|e| e.name == *name && e.path == shown.path) else {
            out.note(format!("{name}: now protected, moved or already removed, left alone."));
            continue;
        };
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        match runner.uninstall(&entry.name) {
            Ok(()) => {
                out.freed = out.freed.saturating_add(shown.bytes);
                out.removed += 1;
                out.done.push(format!("{} ({})", entry.name, crate::sys::fmt_size(shown.bytes)));
            }
            Err(e) => {
                out.failed += 1;
                out.note(format!("{}: rustup uninstall failed ({e})", entry.name));
            }
        }
    }
    out
}

fn run_analyze(ctx: &NativeCtx) -> NativeFound {
    analyze(&win::RealRustupFs(ctx.projects), ctx.env, ctx.cancel)
}

fn run_clean(ctx: &NativeCtx, found: &NativeFound) -> NativeCleaned {
    let runner = win::RealRustupRunner {
        rustup_exe: win::rustup_exe(ctx.env),
        home: win::RealRustupFs(ctx.projects).rustup_home(ctx.env),
    };
    clean(&win::RealRustupFs(ctx.projects), &runner, ctx.env, found, ctx.cancel)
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
        running: &["rustup.exe", "cargo.exe", "rustc.exe"],
        needs_preview: true,
        analyze: run_analyze,
        clean: run_clean,
    }]
}

mod win {
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    use xiox_rules::Env;

    use super::{RustupFs, RustupRunner, ToolchainEntry};

    pub struct RealRustupFs<'a>(pub Option<&'a super::KnownProjects>);

    fn is_reparse(md: &std::fs::Metadata) -> bool {
        md.file_type().is_symlink() || md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    impl RustupFs for RealRustupFs<'_> {
        fn project_pins(&self, cancel: &AtomicBool) -> Result<Vec<String>, String> {
            self.0.ok_or("Project inventory unavailable.")?.pins(cancel)
        }

        fn rustup_home(&self, env: &Env) -> Option<PathBuf> {
            let dir = env
                .get("rustup_home")
                .map(PathBuf::from)
                .or_else(|| env.get("userprofile").map(|p| Path::new(p).join(".rustup")))?;
            crate::cleanup::cache_files::local_metadata(&dir)
                .filter(|md| md.is_dir())
                .map(|_| dir)
        }

        fn read_settings(&self, home: &Path) -> Result<String, String> {
            let path = home.join("settings.toml");
            let md = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if is_reparse(&md) || !md.is_file() {
                return Err("settings.toml is not a regular file".into());
            }
            std::fs::read_to_string(&path).map_err(|e| e.to_string())
        }

        fn env_toolchain(&self) -> Option<String> {
            std::env::var("RUSTUP_TOOLCHAIN").ok()
        }

        fn list_toolchains(&self, home: &Path) -> Vec<ToolchainEntry> {
            let dir = home.join("toolchains");
            let Ok(md) = std::fs::symlink_metadata(&dir) else {
                return Vec::new();
            };
            if !md.is_dir() || is_reparse(&md) {
                return Vec::new();
            }
            let Ok(rd) = std::fs::read_dir(&dir) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for e in rd.flatten() {
                let path = e.path();
                let Ok(emd) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if !emd.is_dir() && !is_reparse(&emd) {
                    continue;
                }
                let Some(name) = e.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                out.push(ToolchainEntry {
                    name,
                    path,
                    reparse: is_reparse(&emd),
                });
            }
            out
        }

        fn dir_size(&self, dir: &Path, cancel: &AtomicBool) -> (u64, u64) {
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
    }

    pub fn rustup_exe(env: &Env) -> Option<PathBuf> {
        let candidates = [
            env.get("cargo_home").map(|p| Path::new(p).join("bin").join("rustup.exe")),
            env.get("userprofile").map(|p| Path::new(p).join(".cargo").join("bin").join("rustup.exe")),
        ];
        candidates.into_iter().flatten().find(|p| {
            std::fs::symlink_metadata(p)
                .ok()
                .is_some_and(|md| md.is_file() && !is_reparse(&md))
        })
    }

    pub struct RealRustupRunner {
        pub rustup_exe: Option<PathBuf>,
        pub home: Option<PathBuf>,
    }

    impl RustupRunner for RealRustupRunner {
        fn uninstall(&self, name: &str) -> Result<(), String> {
            let exe = self
                .rustup_exe
                .as_ref()
                .ok_or_else(|| "rustup.exe not found in Cargo bin folder".to_string())?;
            let home = self.home.as_ref().ok_or("RUSTUP_HOME is unavailable")?;
            let out = std::process::Command::new(exe)
                .env("RUSTUP_HOME", home)
                .args(["toolchain", "uninstall", name])
                .stdin(std::process::Stdio::null())
                .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                .output()
                .map_err(|e| e.to_string())?;
            if out.status.success() {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let msg = if !stderr.is_empty() { stderr } else { stdout };
            Err(if msg.is_empty() {
                format!(
                    "exit code {}",
                    out.status
                        .code()
                        .map_or_else(|| "unknown".into(), |c| c.to_string())
                )
            } else {
                msg
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    struct FakeRustupFs {
        home: Option<PathBuf>,
        settings: Result<String, String>,
        env_tc: Option<String>,
        pins: Vec<String>,
        entries: Vec<ToolchainEntry>,
        sizes: HashMap<PathBuf, (u64, u64)>,
    }

    impl RustupFs for FakeRustupFs {
        fn project_pins(&self, _: &AtomicBool) -> Result<Vec<String>, String> {
            Ok(self.pins.clone())
        }
        fn rustup_home(&self, _env: &Env) -> Option<PathBuf> {
            self.home.clone()
        }
        fn read_settings(&self, _home: &Path) -> Result<String, String> {
            self.settings.clone()
        }
        fn env_toolchain(&self) -> Option<String> {
            self.env_tc.clone()
        }
        fn list_toolchains(&self, _home: &Path) -> Vec<ToolchainEntry> {
            self.entries.clone()
        }
        fn dir_size(&self, dir: &Path, _cancel: &AtomicBool) -> (u64, u64) {
            self.sizes.get(dir).copied().unwrap_or((0, 0))
        }
    }

    struct FakeRunner {
        uninstalled: RefCell<Vec<String>>,
        fail_on: Option<String>,
    }

    impl RustupRunner for FakeRunner {
        fn uninstall(&self, name: &str) -> Result<(), String> {
            if self.fail_on.as_deref() == Some(name) {
                return Err("in use".into());
            }
            self.uninstalled.borrow_mut().push(name.to_string());
            Ok(())
        }
    }

    fn tc(name: &str, reparse: bool) -> ToolchainEntry {
        ToolchainEntry {
            name: name.into(),
            path: PathBuf::from(format!(r"C:\Users\u\.rustup\toolchains\{name}")),
            reparse,
        }
    }

    #[test]
    fn parse_settings_toml_reads_default_and_overrides_ignoring_comments() {
        let toml = r#"
default_host_triple = "x86_64-pc-windows-msvc"
default_toolchain = "stable-x86_64-pc-windows-msvc" # active default
profile = "default"

[overrides]
"D:\\work\\legacy" = "1.82.0-x86_64-pc-windows-msvc"
'D:\work\nightly' = 'nightly' # inline comment
"#;
        let parsed = parse_settings_toml(toml);
        assert_eq!(parsed.default_toolchain.as_deref(), Some("stable-x86_64-pc-windows-msvc"));
        assert_eq!(
            parsed.overrides,
            vec!["1.82.0-x86_64-pc-windows-msvc".to_string(), "nightly".to_string()]
        );
    }

    #[test]
    fn toolchain_name_safety_and_prefix_protection() {
        assert!(is_safe_toolchain_name("1.96.1-x86_64-pc-windows-msvc"));
        for bad in ["", "-v", "--help", r"a\b", "a/b", "../x", "bad\nname"] {
            assert!(!is_safe_toolchain_name(bad), "should reject {bad:?}");
        }
        let protected = vec![
            "stable".to_string(),
            "1.82.0-x86_64-pc-windows-msvc".to_string(),
        ];
        assert!(is_protected_toolchain("stable-x86_64-pc-windows-msvc", &protected));
        assert!(is_protected_toolchain("1.82.0-X86_64-PC-WINDOWS-MSVC", &protected));
        assert!(!is_protected_toolchain("1.96.1-x86_64-pc-windows-msvc", &protected));
    }

    #[test]
    fn analyze_and_clean_keep_default_override_env_and_reparse_toolchains() {
        let old1 = tc("1.96.1-x86_64-pc-windows-msvc", false);
        let old2 = tc("1.98.0-x86_64-pc-windows-msvc", false);
        let fs = FakeRustupFs {
            pins: vec![],
            home: Some(PathBuf::from(r"C:\Users\u\.rustup")),
            settings: Ok(
                "default_toolchain = \"stable-x86_64-pc-windows-msvc\"\n[overrides]\n\"D:\\\\p\" = \"nightly\"\n"
                    .into(),
            ),
            env_tc: Some("1.99.1".into()),
            entries: vec![
                tc("stable-x86_64-pc-windows-msvc", false),
                tc("nightly-x86_64-pc-windows-msvc", false),
                tc("1.99.1-x86_64-pc-windows-msvc", false),
                tc("linked-custom", true),
                old1.clone(),
                old2.clone(),
            ],
            sizes: HashMap::from([(old1.path.clone(), (1_000, 10)), (old2.path.clone(), (2_500, 25))]),
        };
        let cancel = AtomicBool::new(false);
        let found = analyze(&fs, &Env::default(), &cancel);
        assert_eq!(found.count, 2);
        assert_eq!(found.files, 35);
        assert_eq!(found.bytes, 3_500);
        assert_eq!(
            found.items,
            vec!["1.96.1-x86_64-pc-windows-msvc", "1.98.0-x86_64-pc-windows-msvc"]
        );

        let runner = FakeRunner {
            uninstalled: RefCell::new(Vec::new()),
            fail_on: Some("1.98.0-x86_64-pc-windows-msvc".into()),
        };
        let cleaned = clean(&fs, &runner, &Env::default(), &found, &cancel);
        assert_eq!(runner.uninstalled.borrow().as_slice(), ["1.96.1-x86_64-pc-windows-msvc"]);
        assert_eq!(cleaned.removed, 1);
        assert_eq!(cleaned.failed, 1);
        assert_eq!(cleaned.freed, 1_000);

        // A pin added after Analyze must also survive Clean.
        let fs = FakeRustupFs { pins: vec!["1.96".into(), "1.98.0".into()], ..fs };
        assert_eq!(analyze(&fs, &Env::default(), &cancel).count, 0);
        runner.uninstalled.borrow_mut().clear();
        let skipped = clean(&fs, &runner, &Env::default(), &found, &cancel);
        assert!(runner.uninstalled.borrow().is_empty());
        assert_eq!(skipped.failed, 0);
    }

    #[test]
    fn missing_default_toolchain_fails_closed() {
        let fs = FakeRustupFs {
            pins: vec![],
            home: Some(PathBuf::from(r"C:\Users\u\.rustup")),
            settings: Ok("profile = \"default\"\n".into()),
            env_tc: None,
            entries: vec![tc("1.96.1-x86_64-pc-windows-msvc", false), tc("1.98.0-x86_64-pc-windows-msvc", false)],
            sizes: HashMap::new(),
        };
        let found = analyze(&fs, &Env::default(), &AtomicBool::new(false));
        assert_eq!(found.count, 0);
        assert!(found.items.is_empty());
    }
}

use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::cleanup::cache_files::{checked_metadata, ordinary};
use super::{is_safe_toolchain_name, parse_toml_string, strip_toml_comment};

/// Never enumerate an entire drive to guess which projects the user works on.
#[derive(Clone, Default)]
pub struct KnownProjects {
    pub(crate) roots: BTreeSet<PathBuf>,
    pub(crate) dirs: BTreeSet<PathBuf>,
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Project check cancelled.".into());
    }
    Ok(())
}

impl KnownProjects {
    pub(super) fn pins(&self, cancel: &AtomicBool) -> Result<Vec<String>, String> {
        let mut dirs = BTreeSet::new();
        for dir in self.dirs.iter().chain(&self.roots) {
            check_cancel(cancel)?;
            dirs.extend(dir.ancestors().map(Path::to_owned));
        }
        // Also cover direct projects in configured roots before the first Developers scan.
        for root in &self.roots {
            check_cancel(cancel)?;
            let error = || format!("Cannot verify projects in {}", root.display());
            match checked_metadata(root) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Ok(md) if md.is_dir() => {}
                _ => return Err(error()),
            }
            for entry in fs::read_dir(root).map_err(|_| error())? {
                check_cancel(cancel)?;
                let entry = entry.map_err(|_| error())?;
                let md = entry.metadata().map_err(|_| error())?;
                if md.is_dir() && ordinary(&md) {
                    dirs.insert(entry.path());
                }
            }
        }
        let mut pins = BTreeSet::new();
        for dir in dirs {
            check_cancel(cancel)?;
            match checked_metadata(&dir) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Ok(md) if md.is_dir() => {}
                _ => return Err(format!("Cannot verify project folder {}", dir.display())),
            }
            for name in ["rust-toolchain.toml", "rust-toolchain"] {
                let path = dir.join(name);
                let error = || format!("Cannot verify {}. Toolchains left untouched.", path.display());
                match fs::symlink_metadata(&path) {
                    Err(e) if e.kind() == ErrorKind::NotFound => continue,
                    Ok(md) if ordinary(&md) && md.is_file() => {}
                    _ => return Err(error()),
                }
                let mut text = String::new();
                fs::File::open(&path).map_err(|_| error())?.take(65537)
                    .read_to_string(&mut text).map_err(|_| error())?;
                if text.len() > 65536 {
                    return Err(error());
                }
                pins.insert(channel(&text, name == "rust-toolchain").ok_or_else(error)?);
            }
        }
        Ok(pins.into_iter().collect())
    }
}

// Unsupported TOML (including a custom path) cannot prove a toolchain is unused.
fn channel(text: &str, legacy: bool) -> Option<String> {
    let text = text.trim_start_matches('\u{feff}').trim();
    let valid = |s: &str| is_safe_toolchain_name(s)
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c));
    if legacy && valid(text) {
        return Some(text.into());
    }
    let mut in_toolchain = false;
    let mut pin = None;
    for line in text.lines() {
        let line = strip_toml_comment(line).trim();
        if line.starts_with('[') {
            in_toolchain = line == "[toolchain]";
        } else if in_toolchain {
            if let Some(("channel", raw)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                if pin.is_some() {
                    return None;
                }
                pin = Some(parse_toml_string(raw)?);
            }
        }
    }
    pin.filter(|s| valid(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_configured_projects_and_inherited_pins_and_refuses_unknown_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = xiox_model::normalize_path(tmp.path());
        let project = root.join("app");
        let nested = project.join("nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(project.join("rust-toolchain"), "1.96.1\n").unwrap();
        let pin = root.join("rust-toolchain.toml");
        fs::write(&pin, "[toolchain]\nchannel = '1.98.0' # CI").unwrap();
        let mut known = KnownProjects::default();
        known.roots.insert(root);
        let cancel = AtomicBool::new(false);
        assert_eq!(known.pins(&cancel).unwrap(), ["1.96.1", "1.98.0"]);
        known.roots.clear();
        known.dirs.insert(nested);
        assert_eq!(known.pins(&cancel).unwrap(), ["1.96.1", "1.98.0"]);
        fs::write(pin, "[toolchain]\npath = 'custom'").unwrap();
        assert!(known.pins(&cancel).is_err());
    }
}

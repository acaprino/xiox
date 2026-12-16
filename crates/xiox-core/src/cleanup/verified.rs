//! Capture only ordinary entries. Deletion checks the same identities on the deleting handles.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use xiox_rules::{safedelete, Guard};

#[derive(Default, Debug, Clone)]
pub(crate) struct Verified {
    pub(crate) reasons: Vec<String>,
    files: Vec<String>,
    directories: Vec<(u64, [u8; 16])>,
}

impl Verified {
    pub(crate) fn refused(&mut self, path: &Path, reason: impl std::fmt::Display) -> bool {
        if self.reasons.len() < 3 {
            self.reasons.push(format!("{}: {reason}", path.display()));
        }
        false
    }

    pub(crate) fn capture(
        files: &mut Vec<(PathBuf, u64)>,
        directories: &mut Vec<PathBuf>,
        guard: &Guard,
        cancel: &AtomicBool,
    ) -> Self {
        let mut keys = Self::default();
        files.retain(|(path, length)| {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            match safedelete::preview_regular_file(path, guard) {
                Ok((key, bytes)) if bytes == *length => {
                    keys.files.push(key);
                    true
                }
                Ok(_) => keys.refused(path, "size changed during analysis"),
                Err(reason) => keys.refused(path, reason),
            }
        });
        directories.retain(|path| {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            match safedelete::preview_directory(path, guard) {
                Ok(key) => {
                    keys.directories.push(key);
                    true
                }
                Err(reason) => keys.refused(path, reason),
            }
        });
        keys
    }

    pub(crate) fn delete_file(&self, index: usize, path: &Path, guard: &Guard) -> Result<(), String> {
        let key = self.files.get(index).ok_or("Missing file preview")?;
        safedelete::delete_idle_previewed_file(path, guard, key).map(|_| ())
    }

    pub(crate) fn delete_directory(&self, index: usize, path: &Path, guard: &Guard) -> bool {
        self.directories.get(index).is_some_and(|&key| {
            safedelete::delete_previewed_directory(path, guard, key).is_ok()
        })
    }
}

#[test]
fn refused_previews_keep_bounded_reasons_without_shifting_keys() {
    let dir = tempfile::tempdir().unwrap();
    let real = xiox_model::normalize_path(&dir.path().canonicalize().unwrap()).join("candidate.tmp");
    std::fs::write(&real, b"data").unwrap();
    let mut files = vec![(real.clone(), 42); 8];
    files.push((real, 4));
    let guard = Guard::new(&xiox_rules::Env::default());
    let keys = Verified::capture(&mut files, &mut vec![], &guard, &AtomicBool::new(false));
    assert_eq!((files.len(), keys.files.len()), (1, 1));
    assert_eq!(keys.reasons.len(), 3);
    assert!(keys.reasons[0].contains("size changed"));
}

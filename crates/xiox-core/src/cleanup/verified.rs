//! Capture only ordinary entries. Deletion checks the same identities on the deleting handles.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use xiox_rules::{safedelete, Guard};

#[derive(Default, Debug, Clone)]
pub(crate) struct Verified {
    files: Vec<String>,
    directories: Vec<(u64, [u8; 16])>,
}

impl Verified {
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
                _ => false,
            }
        });
        directories.retain(|path| {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            if let Ok(key) = safedelete::preview_directory(path, guard) {
                keys.directories.push(key);
                true
            } else {
                false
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

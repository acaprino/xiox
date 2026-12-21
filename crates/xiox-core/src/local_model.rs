//! Portable models and their CPU runtime travel with the executable, independent of the working directory.
use crate::cleanup::cache_files::checked_local_metadata;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
pub(crate) enum Model {
    EmbeddingGemma,
    DiskSage,
}

impl Model {
    fn name(self) -> &'static str {
        match self {
            Self::EmbeddingGemma => "EmbeddingGemma",
            Self::DiskSage => "DiskSage",
        }
    }
}

pub(crate) struct Files {
    directory: PathBuf,
    pub runtime: PathBuf,
    pub cache: PathBuf,
    removable: bool,
}

impl Files {
    pub fn resolve(model: Model) -> Option<Self> {
        let files = match xiox_app::prefs::installed_profile() {
            Some(profile) => Self::installed(&profile.tray_state, model),
            None => {
                let exe = xiox_model::normalize_path(&std::env::current_exe().ok()?);
                Self::portable(exe.parent()?, model)
            }
        };
        files.cache_is_local().then_some(files)
    }

    fn portable(root: &Path, model: Model) -> Self {
        let cache = match model {
            Model::EmbeddingGemma => "embeddings.json",
            Model::DiskSage => "disksage.json",
        };
        Self {
            directory: root.join("models").join(model.name()),
            runtime: root.join("runtime").join("llama.cpp"),
            cache: root.join("cache").join(cache),
            removable: true,
        }
    }

    fn installed(root: &Path, model: Model) -> Self {
        let directory = root.join(model.name());
        let cache = match model {
            Model::EmbeddingGemma => "q4ks-512-v1.json",
            Model::DiskSage => "reviews-v1.json",
        };
        Self {
            runtime: directory.join("cpu"),
            cache: directory.join(cache),
            directory,
            removable: false,
        }
    }

    // Store also writes a sibling temporary file and backs up unreadable JSON.
    fn cache_is_local(&self) -> bool {
        ["json", "json.tmp", "json.bad"].iter().all(|ext| {
            match checked_local_metadata(&self.cache.with_extension(ext), self.removable) {
                Ok(meta) => meta.is_file(),
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            }
        })
    }

    pub fn executable(&self, name: &str) -> Option<PathBuf> {
        let path = self.runtime.join(name);
        checked_local_metadata(&path, self.removable).ok()?.is_file().then_some(path)
    }

    pub fn asset(&self, name: &str, size: impl FnOnce(u64) -> bool) -> Option<PathBuf> {
        let path = self.directory.join(name);
        let meta = checked_local_metadata(&path, self.removable).ok()?;
        (meta.is_file() && size(meta.len())).then_some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_models_move_with_the_app_and_share_only_the_runtime() {
        for root in [r"D:\Xiox", r"E:\Moved copy\Xiox"] {
            let root = Path::new(root);
            let gemma = Files::portable(root, Model::EmbeddingGemma);
            let sage = Files::portable(root, Model::DiskSage);
            assert_eq!(gemma.runtime, root.join(r"runtime\llama.cpp"));
            assert_eq!(sage.runtime, gemma.runtime);
            assert_eq!(gemma.directory, root.join(r"models\EmbeddingGemma"));
            assert_eq!(sage.directory, root.join(r"models\DiskSage"));
            assert_eq!(gemma.cache, root.join(r"cache\embeddings.json"));
            assert_eq!(sage.cache, root.join(r"cache\disksage.json"));
        }
    }

    #[test]
    fn installed_profiles_keep_their_existing_assets_and_cache() {
        let local = Path::new(r"C:\Users\Test\AppData\Local\Xiox");
        let sage = Files::installed(local, Model::DiskSage);
        assert_eq!(sage.runtime, local.join(r"DiskSage\cpu"));
        assert_eq!(sage.cache, local.join(r"DiskSage\reviews-v1.json"));
        let gemma = Files::installed(local, Model::EmbeddingGemma);
        assert_eq!(gemma.cache, local.join(r"EmbeddingGemma\q4ks-512-v1.json"));
    }

    #[test]
    fn portable_lookup_requires_the_bundled_files_and_checks_the_cache_destination() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Files::portable(&xiox_model::normalize_path(temp.path()), Model::EmbeddingGemma);
        assert!(paths.executable("llama-server.exe").is_none());
        std::fs::create_dir_all(&paths.runtime).unwrap();
        std::fs::create_dir_all(&paths.directory).unwrap();
        let server = paths.runtime.join("llama-server.exe");
        std::fs::write(&server, b"fixture").unwrap();
        std::fs::write(paths.directory.join("fixture.gguf"), b"short").unwrap();
        assert_eq!(paths.executable("llama-server.exe"), Some(server));
        assert!(paths.asset("fixture.gguf", |n| n == 5).is_some());
        assert!(paths.asset("fixture.gguf", |n| n == 6).is_none());
        assert!(paths.cache_is_local());
        std::fs::create_dir_all(paths.cache.with_extension("json.tmp")).unwrap();
        assert!(!paths.cache_is_local());
    }
}

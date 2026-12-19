//! The folders of Windows the scan and the monitor look in, read once from the environment (or
//! made up by a test), and the folders that are never removed as a whole.

use crate::paths::{is_inside, norm, text};
use std::path::{Path, PathBuf};

/// Where things are on this PC. Every folder is optional in practice: an empty path is a folder
/// that does not exist, and nothing is ever found in it.
#[derive(Clone, Debug, Default)]
pub struct Places {
    pub system_root: PathBuf,
    pub program_data: PathBuf,
    pub app_data: PathBuf,
    pub local_app_data: PathBuf,
    pub user_profile: PathBuf,
    pub public: PathBuf,
    pub temp: PathBuf,
    /// `Program Files` (64-bit, 32-bit) and the common files beside them.
    pub program_files: Vec<PathBuf>,
    /// The user's desktop (the shell's own folder when it was moved).
    pub desktop: PathBuf,
    /// The default user's profile (`C:\Users\Default`).
    pub default_profile: PathBuf,
}

fn env(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_default()
}

impl Places {
    /// The folders of the signed-in user, from the environment.
    pub fn from_env() -> Places {
        let user_profile = env("USERPROFILE");
        let system_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let mut program_files: Vec<PathBuf> = [
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
            "CommonProgramFiles",
            "CommonProgramFiles(x86)",
            "CommonProgramW6432",
        ]
        .into_iter()
        .map(env)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
        program_files.sort();
        program_files.dedup();
        let desktop =
            crate::registry::shell_desktop().unwrap_or_else(|| user_profile.join("Desktop"));
        Places {
            system_root: env("SystemRoot"),
            program_data: env("ProgramData"),
            app_data: env("APPDATA"),
            local_app_data: env("LOCALAPPDATA"),
            temp: env("TEMP"),
            public: env("PUBLIC"),
            default_profile: PathBuf::from(format!("{system_drive}\\Users\\Default")),
            program_files,
            desktop,
            user_profile,
        }
    }

    /// `%LOCALAPPDATA%\Xiox\uninstall`: the install logs, the backups and the history.
    pub fn data_dir(&self) -> PathBuf {
        self.local_app_data.join("Xiox").join("uninstall")
    }

    /// The user's and the common Start menu programs.
    pub fn start_menus(&self) -> [PathBuf; 2] {
        let programs = |base: &Path| {
            base.join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
        };
        [programs(&self.app_data), programs(&self.program_data)]
    }

    pub fn tasks_dir(&self) -> PathBuf {
        self.system_root.join("System32").join("Tasks")
    }

    pub fn prefetch_dir(&self) -> PathBuf {
        self.system_root.join("Prefetch")
    }

    pub fn local_low(&self) -> PathBuf {
        self.user_profile.join("AppData").join("LocalLow")
    }

    /// Folders that hold program data by the program's name.
    pub fn data_roots(&self) -> Vec<PathBuf> {
        let mut v = vec![
            self.app_data.clone(),
            self.default_profile.join("AppData").join("Roaming"),
            self.local_app_data.clone(),
            self.local_app_data.join("Programs"),
            self.local_low(),
            self.program_data.clone(),
            self.temp.clone(),
        ];
        v.retain(|p| !p.as_os_str().is_empty());
        v
    }

    /// Folders that must never be removed as a whole: Windows' own folders, the profile and its
    /// main folders, Program Files, the Start menu roots, the installer caches.
    pub fn protected_dirs(&self) -> Vec<String> {
        let up = &self.user_profile;
        let la = &self.local_app_data;
        let ad = &self.app_data;
        let pd = &self.program_data;
        let sr = &self.system_root;
        let [user_menu, common_menu] = self.start_menus();
        let mut v: Vec<PathBuf> = vec![
            sr.clone(),
            pd.clone(),
            up.clone(),
            ad.clone(),
            la.clone(),
            self.public.clone(),
            self.temp.clone(),
            self.desktop.clone(),
            up.join("Desktop"),
            up.join("Documents"),
            up.join("Downloads"),
            up.join("AppData"),
            up.join(".config"),
            up.join(".cache"),
            up.join(".local"),
            up.join(".local").join("share"),
            la.join("CrashDumps"),
            la.join("Xiox"),
            self.data_dir(),
            self.local_low(),
            la.join("Programs"),
            la.join("Temp"),
            la.join("Microsoft"),
            la.join("Packages"),
            ad.join("Microsoft"),
            pd.join("Microsoft"),
            pd.join("Packages"),
            pd.join("Package Cache"),
            sr.join("Installer"),
            self.tasks_dir(),
            self.prefetch_dir(),
            user_menu.join("Startup"),
            common_menu.join("Startup"),
            user_menu,
            common_menu,
            self.default_profile.clone(),
        ];
        v.extend(self.program_files.iter().cloned());
        if let Some(users) = up.parent() {
            v.push(users.to_path_buf());
        }
        v.retain(|p| !p.as_os_str().is_empty());
        v.iter().map(|p| norm(&text(p))).collect()
    }

    /// A folder that is never removed: a drive root, anything in Windows (but the files of
    /// Prefetch and of the scheduled tasks), or one of [`Places::protected_dirs`].
    pub fn is_protected(&self, p: &str) -> bool {
        let n = norm(p);
        if n.len() <= 3 || !n.contains('\\') {
            return true;
        }
        // A single package can create these shared components for many applications.
        // Exclude the entire subtree even when a log contains an individual file there.
        if self.program_files.iter().any(|root| {
            let path = text(root);
            let common = crate::paths::last_name(&path).eq_ignore_ascii_case("Common Files");
            (common && is_inside(&n, &path))
                || is_inside(&n, &text(&root.join("Common Files")))
                || is_inside(&n, &text(&root.join("WindowsApps")))
        }) || [&self.program_data, &self.local_app_data]
            .iter()
            .any(|base| is_inside(&n, &text(&base.join("Package Cache"))))
        {
            return true;
        }
        let in_windows = is_inside(&n, &text(&self.system_root));
        let windows_file = [self.prefetch_dir(), self.tasks_dir()]
            .iter()
            .any(|d| is_inside(&n, &text(d)) && n != norm(&text(d)));
        if in_windows && !windows_file {
            return true;
        }
        self.protected_dirs().contains(&n)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A folder for a made-up PC, under the workspace's `target` (not under the system's temporary
    /// folder, which the install monitor leaves out as noise).
    pub fn root() -> tempfile::TempDir {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("target/test-pcs");
        std::fs::create_dir_all(&base).unwrap();
        tempfile::tempdir_in(base).unwrap()
    }

    /// A PC laid out under `root`, as Windows lays it out under `C:\`.
    pub fn under(root: &Path) -> Places {
        let up = root.join("Users").join("me");
        Places {
            system_root: root.join("Windows"),
            program_data: root.join("ProgramData"),
            app_data: up.join("AppData").join("Roaming"),
            local_app_data: up.join("AppData").join("Local"),
            temp: up.join("AppData").join("Local").join("Temp"),
            public: root.join("Users").join("Public"),
            program_files: vec![root.join("Program Files"), root.join("Program Files (x86)")],
            desktop: up.join("Desktop"),
            default_profile: root.join("Users").join("Default"),
            user_profile: up,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::under;

    #[test]
    fn windows_profile_and_program_files_are_never_removed() {
        // On Windows `C:` joined with `Windows` is `C:Windows`, a path relative to the drive's
        // current folder; elsewhere `C:\` joined is `C:\/Windows`. Each platform needs its own root
        // to lay the PC out under `C:\`.
        let root = if cfg!(windows) { r"C:\" } else { "C:" };
        let p = under(std::path::Path::new(root));
        for (path, protected) in [
            (r"C:\", true),
            (r"C:\Windows", true),
            (r"C:\Windows\System32\drivers\foo.sys", true),
            (r"C:\Windows\Prefetch", true),
            (r"C:\Windows\Prefetch\FOO.EXE-1234.pf", false),
            (r"C:\Windows\System32\Tasks\Foo Updater", false),
            (r"C:\Program Files", true),
            (r"C:\Program Files\Foo", false),
            (r"C:\Program Files\Common Files\Foo\foo.dll", true),
            (r"C:\Program Files (x86)\Common Files\Foo", true),
            (r"C:\Program Files\WindowsApps\Foo", true),
            (r"C:\ProgramData\Package Cache\Foo", true),
            (r"C:\Program Files\Common Files Extra\Foo", false),
            (r"C:\Users\me\AppData\Roaming", true),
            (r"C:\Users\me\AppData\Roaming\Foo", false),
            (r"C:\Users\me\Desktop", true),
            (r"C:\Users", true),
            (
                r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs",
                true,
            ),
            (
                r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Foo",
                false,
            ),
            (r"C:\Users\me\AppData\Local\Packages", true),
            (r"C:\Users\me\AppData\Local\Packages\Foo_abc", false),
        ] {
            assert_eq!(p.is_protected(path), protected, "{path}");
        }
    }
}

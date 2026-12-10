//! The registry as the scan and the monitor read it: keys, their subkeys and their values as
//! text. [`system`] is the real registry on Windows (the 64-bit view) and an empty one elsewhere;
//! [`MemRegistry`] is a registry made of data, for the tests of every rule that reads it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The two hives a program writes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Hive {
    #[serde(rename = "HKLM")]
    Hklm,
    #[serde(rename = "HKCU")]
    Hkcu,
}

impl Hive {
    pub fn name(self) -> &'static str {
        match self {
            Hive::Hklm => "HKLM",
            Hive::Hkcu => "HKCU",
        }
    }
}

/// Read access to the registry.
pub trait Registry: Sync {
    /// The names of the subkeys of a key; `None` when the key does not exist.
    fn subkeys(&self, hive: Hive, path: &str) -> Option<Vec<String>>;
    /// The values of a key, their data as text (numbers in decimal, lists joined by a newline).
    fn values(&self, hive: Hive, path: &str) -> Vec<(String, String)>;

    fn exists(&self, hive: Hive, path: &str) -> bool {
        self.subkeys(hive, path).is_some()
    }

    /// One value's data (`""` names the default value).
    fn value(&self, hive: Hive, path: &str, name: &str) -> Option<String> {
        self.values(hive, path)
            .into_iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, d)| d)
    }
}

/// The registry of this PC (an empty one where there is no Windows).
pub fn system() -> &'static dyn Registry {
    #[cfg(windows)]
    {
        &win::WinRegistry
    }
    #[cfg(not(windows))]
    {
        static EMPTY: MemRegistry = MemRegistry {
            keys: BTreeMap::new(),
        };
        &EMPTY
    }
}

/// The user's desktop folder as the shell knows it (it may have been moved).
pub fn shell_desktop() -> Option<PathBuf> {
    system()
        .value(
            Hive::Hkcu,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders",
            "Desktop",
        )
        .filter(|d| !d.trim().is_empty())
        .map(PathBuf::from)
}

#[derive(Clone, Debug, Default)]
struct MemKey {
    name: String,
    values: Vec<(String, String)>,
}

/// A registry made of data. Paths are case-insensitive, as in the real one; a key brings its
/// parents into being.
#[derive(Clone, Debug, Default)]
pub struct MemRegistry {
    keys: BTreeMap<(Hive, String), MemKey>,
}

impl MemRegistry {
    pub fn new() -> MemRegistry {
        MemRegistry::default()
    }

    /// Adds a key (and its parents).
    pub fn with_key(mut self, hive: Hive, path: &str) -> MemRegistry {
        self.add_key(hive, path);
        self
    }

    /// Adds a value (and its key).
    pub fn with_value(mut self, hive: Hive, path: &str, name: &str, data: &str) -> MemRegistry {
        self.add_key(hive, path);
        let key = self
            .keys
            .get_mut(&(hive, path.to_lowercase()))
            .expect("added");
        key.values.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        key.values.push((name.to_string(), data.to_string()));
        self
    }

    pub fn add_key(&mut self, hive: Hive, path: &str) {
        let mut at = String::new();
        for part in path.split('\\').filter(|p| !p.is_empty()) {
            if !at.is_empty() {
                at.push('\\');
            }
            at.push_str(part);
            self.keys
                .entry((hive, at.to_lowercase()))
                .or_insert_with(|| MemKey {
                    name: part.to_string(),
                    values: Vec::new(),
                });
        }
    }

    /// Removes a key and everything under it.
    pub fn remove_key(&mut self, hive: Hive, path: &str) {
        let p = path.to_lowercase();
        let under = format!("{p}\\");
        self.keys
            .retain(|(h, k), _| !(*h == hive && (*k == p || k.starts_with(&under))));
    }

    /// Removes one value.
    pub fn remove_value(&mut self, hive: Hive, path: &str, name: &str) {
        if let Some(k) = self.keys.get_mut(&(hive, path.to_lowercase())) {
            k.values.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        }
    }
}

impl Registry for MemRegistry {
    fn subkeys(&self, hive: Hive, path: &str) -> Option<Vec<String>> {
        let p = path.to_lowercase();
        self.keys.get(&(hive, p.clone()))?;
        let under = format!("{p}\\");
        Some(
            self.keys
                .iter()
                .filter(|((h, k), _)| {
                    *h == hive && k.starts_with(&under) && !k[under.len()..].contains('\\')
                })
                .map(|(_, key)| key.name.clone())
                .collect(),
        )
    }

    fn values(&self, hive: Hive, path: &str) -> Vec<(String, String)> {
        self.keys
            .get(&(hive, path.to_lowercase()))
            .map(|k| k.values.clone())
            .unwrap_or_default()
    }
}

#[cfg(windows)]
pub mod win {
    //! The real registry, through `winreg`, always in the 64-bit view.

    use super::{Hive, Registry};
    use winreg::enums::*;
    use winreg::{RegKey, RegValue};

    pub struct WinRegistry;

    pub fn root(hive: Hive) -> RegKey {
        RegKey::predef(match hive {
            Hive::Hklm => HKEY_LOCAL_MACHINE,
            Hive::Hkcu => HKEY_CURRENT_USER,
        })
    }

    pub fn open(hive: Hive, path: &str) -> Option<RegKey> {
        root(hive)
            .open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY)
            .ok()
    }

    /// A value's data as text.
    pub fn data_text(v: &RegValue) -> String {
        match v.vtype {
            REG_DWORD | REG_DWORD_BIG_ENDIAN | REG_QWORD | REG_SZ | REG_EXPAND_SZ
            | REG_MULTI_SZ => v.to_string().trim_end_matches('\0').to_string(),
            _ => String::new(),
        }
    }

    impl Registry for WinRegistry {
        fn subkeys(&self, hive: Hive, path: &str) -> Option<Vec<String>> {
            open(hive, path).map(|k| k.enum_keys().flatten().collect())
        }

        fn values(&self, hive: Hive, path: &str) -> Vec<(String, String)> {
            open(hive, path)
                .map(|k| {
                    k.enum_values()
                        .flatten()
                        .map(|(n, v)| (n, data_text(&v)))
                        .collect()
                })
                .unwrap_or_default()
        }

        fn value(&self, hive: Hive, path: &str, name: &str) -> Option<String> {
            open(hive, path)?
                .get_raw_value(name)
                .ok()
                .map(|v| data_text(&v))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_made_of_data_reads_like_the_real_one() {
        let mut r = MemRegistry::new()
            .with_key(Hive::Hkcu, r"Software\Acme\Tool")
            .with_value(Hive::Hkcu, r"Software\Acme", "Path", r"C:\Acme");
        assert_eq!(
            r.subkeys(Hive::Hkcu, r"software\ACME"),
            Some(vec!["Tool".to_string()])
        );
        assert_eq!(
            r.subkeys(Hive::Hkcu, "Software"),
            Some(vec!["Acme".to_string()])
        );
        assert_eq!(
            r.value(Hive::Hkcu, r"Software\Acme", "path").as_deref(),
            Some(r"C:\Acme")
        );
        assert!(!r.exists(Hive::Hklm, "Software"));
        r.remove_key(Hive::Hkcu, r"Software\Acme");
        assert_eq!(r.subkeys(Hive::Hkcu, "Software"), Some(vec![]));
    }
}

//! What a program leaves behind, one item at a time: a registry key or value, a file or folder, a
//! scheduled task, a service, a Store package's own data.

use crate::paths::{is_inside, norm};
use crate::registry::Hive;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Kind {
    Service,
    Task,
    RegValue,
    RegKey,
    File,
    Folder,
}

impl Kind {
    /// The group the review shows it under.
    pub fn group(self) -> Group {
        match self {
            Kind::RegKey | Kind::RegValue => Group::Registry,
            Kind::File | Kind::Folder => Group::Files,
            Kind::Task => Group::Tasks,
            Kind::Service => Group::Services,
        }
    }

    /// The order of removal: services and tasks first (they hold files open), then values, keys,
    /// files and folders.
    pub fn removal_order(self) -> u8 {
        self as u8
    }
}

/// The groups of the review, in the order shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Group {
    Files,
    Registry,
    Services,
    Tasks,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Files, Group::Registry, Group::Services, Group::Tasks];

    pub fn name(self) -> &'static str {
        match self {
            Group::Files => "Files and folders",
            Group::Registry => "Registry",
            Group::Services => "Services",
            Group::Tasks => "Scheduled tasks",
        }
    }
}

/// One leftover. For a key or value `hive` and `path` name it (`value` is the value's name, empty
/// for the default one); for a file or folder `path` is its full path; for a task its path under
/// the Tasks folder (`\Vendor\Updater`); for a service its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Leftover {
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive: Option<Hive>,
    pub path: String,
    #[serde(default)]
    pub value: String,
    /// Why it was found.
    pub note: String,
    /// Bytes on disk (files and folders).
    #[serde(default)]
    pub size: u64,
    /// Ticked in the review: removed unless the person unticks it.
    pub checked: bool,
    /// Evidence is ambiguous. This stays true when the user ticks the item.
    #[serde(default)]
    pub manual: bool,
    /// Recorded by the install monitor (not found by name or path).
    #[serde(default)]
    pub logged: bool,
}

impl Leftover {
    pub fn new(kind: Kind, hive: Option<Hive>, path: &str, value: &str, note: &str) -> Leftover {
        Leftover {
            kind,
            hive,
            path: path.trim_end_matches(['\\', '/']).to_string(),
            value: value.to_string(),
            note: note.to_string(),
            size: 0,
            checked: true,
            manual: false,
            logged: false,
        }
    }

    pub fn file(kind: Kind, path: &str, note: &str) -> Leftover {
        Leftover::new(kind, None, path, "", note)
    }

    pub fn key(hive: Hive, path: &str, note: &str) -> Leftover {
        Leftover::new(Kind::RegKey, Some(hive), path, "", note)
    }

    pub fn reg_value(hive: Hive, path: &str, name: &str, note: &str) -> Leftover {
        Leftover::new(Kind::RegValue, Some(hive), path, name, note)
    }

    pub fn unchecked(mut self) -> Leftover {
        self.checked = false;
        self.manual = true;
        self
    }

    /// How the review names it.
    pub fn display(&self) -> String {
        let hive = self.hive.map(Hive::name).unwrap_or("HKLM");
        match self.kind {
            Kind::RegKey => format!("{hive}\\{}", self.path),
            Kind::RegValue => {
                let name = if self.value.is_empty() {
                    "(default)"
                } else {
                    &self.value
                };
                format!("{hive}\\{} → {name}", self.path)
            }
            Kind::Task => format!("Task {}", self.path),
            Kind::Service => format!("Service {}", self.path),
            Kind::File | Kind::Folder => self.path.clone(),
        }
    }

    /// The same item (the note, size and ticks aside).
    pub fn same(&self, other: &Leftover) -> bool {
        self.kind == other.kind
            && self.hive == other.hive
            && norm(&self.path) == norm(&other.path)
            && self.value.eq_ignore_ascii_case(&other.value)
    }
}

/// Drops the items a parent folder or key in the same list already covers, and repeats.
pub fn collapse(v: &mut Vec<Leftover>) {
    let mut unique: Vec<Leftover> = Vec::with_capacity(v.len());
    for l in v.drain(..) {
        match unique.iter_mut().find(|u| u.same(&l)) {
            // A repeat found by the scan and by the monitor keeps the scan's note and tick.
            Some(u) => u.logged &= l.logged,
            None => unique.push(l),
        }
    }
    let folders: Vec<String> = unique
        .iter()
        .filter(|l| l.kind == Kind::Folder)
        .map(|l| norm(&l.path))
        .collect();
    let keys: Vec<(Option<Hive>, String)> = unique
        .iter()
        .filter(|l| l.kind == Kind::RegKey)
        .map(|l| (l.hive, norm(&l.path)))
        .collect();
    unique.retain(|l| {
        let p = norm(&l.path);
        match l.kind {
            Kind::Folder | Kind::File => !folders.iter().any(|f| *f != p && is_inside(&p, f)),
            Kind::RegKey => !keys
                .iter()
                .any(|(h, k)| *h == l.hive && *k != p && is_inside(&p, k)),
            Kind::RegValue => !keys.iter().any(|(h, k)| *h == l.hive && is_inside(&p, k)),
            Kind::Task | Kind::Service => true,
        }
    });
    *v = unique;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parent_covers_its_children_and_repeats_go() {
        let mut v = vec![
            Leftover::file(Kind::Folder, r"C:\A\Foo", "x"),
            Leftover::file(Kind::File, r"C:\A\Foo\a.txt", "x"),
            Leftover::file(Kind::Folder, r"C:\A\Foo2", "x"),
            Leftover::key(Hive::Hkcu, r"Software\Foo", "x"),
            Leftover::key(Hive::Hkcu, r"Software\Foo\Sub", "x"),
            Leftover::key(Hive::Hklm, r"SOFTWARE\Foo\Sub", "x"),
            Leftover::reg_value(Hive::Hkcu, r"Software\Foo", "v", "x"),
            Leftover::reg_value(Hive::Hkcu, r"Software\Run", "Foo", "x"),
            Leftover {
                logged: true,
                ..Leftover::reg_value(Hive::Hkcu, r"software\run", "foo", "y")
            },
        ];
        collapse(&mut v);
        let shown: Vec<String> = v.iter().map(Leftover::display).collect();
        assert_eq!(
            shown,
            [
                r"C:\A\Foo",
                r"C:\A\Foo2",
                r"HKCU\Software\Foo",
                r"HKLM\SOFTWARE\Foo\Sub",
                r"HKCU\Software\Run → Foo"
            ]
        );
        assert!(!v[4].logged, "found by the scan too");
    }

    #[test]
    fn removal_goes_services_tasks_values_keys_files_folders() {
        let mut kinds = vec![
            Kind::Folder,
            Kind::RegKey,
            Kind::Service,
            Kind::File,
            Kind::RegValue,
            Kind::Task,
        ];
        kinds.sort_by_key(|k| k.removal_order());
        assert_eq!(
            kinds,
            [
                Kind::Service,
                Kind::Task,
                Kind::RegValue,
                Kind::RegKey,
                Kind::File,
                Kind::Folder
            ]
        );
    }
}

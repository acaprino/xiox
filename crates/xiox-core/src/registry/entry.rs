//! Evidence for one repair. A named value stands alone. To remove an entire key we must
//! have read all its values and children, without following registry links.
use super::{Fix, Root};
use std::collections::BTreeMap;
use std::io;
use winreg::enums::*;
use winreg::transaction::Transaction;
use winreg::{RegKey, RegValue};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Value {
    kind: RegType,
    bytes: Vec<u8>,
}

impl From<RegValue<'_>> for Value {
    fn from(raw: RegValue<'_>) -> Self {
        Self { kind: raw.vtype, bytes: raw.bytes.into_owned() }
    }
}

impl Value {
    pub(super) fn text(&self) -> Option<String> {
        if !matches!(self.kind, REG_SZ | REG_EXPAND_SZ) || !self.bytes.len().is_multiple_of(2) {
            return None;
        }
        let words: Vec<_> = self.bytes.as_chunks::<2>().0.iter().map(|w| u16::from_le_bytes(*w)).collect();
        let text = String::from_utf16(&words).ok()?;
        let text = text.trim_end_matches('\0');
        (!text.contains('\0')).then(|| text.to_string())
    }

    pub(super) fn zero_dword(&self) -> bool {
        self.kind == REG_DWORD && self.bytes == [0; 4]
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Key {
    pub values: BTreeMap<String, Value>,
    pub children: BTreeMap<String, Key>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Evidence {
    Value(Value),
    Key(Key),
}

/// Only small, fully readable registrations can be removed as a unit.
struct Budget {
    entries: usize,
    bytes: usize,
}

fn child(parent: &RegKey, name: &str, tx: Option<&Transaction>, access: u32) -> io::Result<RegKey> {
    let access = access | KEY_WOW64_64KEY;
    let key = match tx {
        Some(tx) => parent.open_subkey_transacted_with_options_flags(name, tx, REG_OPTION_OPEN_LINK, access)?,
        None => parent.open_subkey_with_options_flags(name, REG_OPTION_OPEN_LINK, access)?,
    };
    match key.get_raw_value("SymbolicLinkValue") {
        Ok(v) if v.vtype == REG_LINK => Err(io::Error::other("Registry link skipped")),
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(key),
    }
}

impl Key {
    pub(super) fn read(key: &RegKey, tx: Option<&Transaction>) -> io::Result<Self> {
        Self::read_branch(key, tx, &mut Budget { entries: 512, bytes: 1024 * 1024 }, 0)
    }

    fn read_branch(key: &RegKey, tx: Option<&Transaction>, budget: &mut Budget, depth: usize) -> io::Result<Self> {
        let info = key.query_info()?;
        let size = || io::Error::other("Registry entry too large to verify");
        // winreg 0.56 enumerates value names in a fixed buffer of 2,048 UTF-16 units.
        if depth > 12 || info.max_value_name_len >= 2048 || info.max_value_len as usize > budget.bytes {
            return Err(size());
        }
        let mut branch = Self::default();
        for pair in key.enum_values() {
            let (name, value) = pair?;
            budget.entries = budget.entries.checked_sub(1).ok_or_else(size)?;
            budget.bytes = budget.bytes.checked_sub(value.bytes.len()).ok_or_else(size)?;
            branch.values.insert(name, value.into());
        }
        for name in key.enum_keys() {
            let name = name?;
            budget.entries = budget.entries.checked_sub(1).ok_or_else(size)?;
            let sub = child(key, &name, tx, KEY_READ)?;
            branch.children.insert(name, Self::read_branch(&sub, tx, budget, depth + 1)?);
        }
        if branch.values.len() != info.values as usize || branch.children.len() != info.sub_keys as usize {
            return Err(io::Error::other("Registry key changed while reading"));
        }
        Ok(branch)
    }

    pub(super) fn value(&self, name: &str) -> Option<&Value> {
        self.values.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v)
    }

    pub(super) fn text(&self, name: &str) -> Option<String> {
        self.value(name)?.text()
    }

    pub(super) fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, k)| k)
    }

    /// Remove exactly the keys read in this transaction, children first. A new child or
    /// any failed deletion aborts the transaction instead of leaving half a COM class.
    fn remove(&self, parent: &RegKey, name: &str, key: &RegKey, tx: &Transaction) -> io::Result<()> {
        for (sub, branch) in &self.children {
            let handle = child(key, sub, Some(tx), KEY_READ)?;
            branch.remove(key, sub, &handle, tx)?;
        }
        parent.delete_subkey_transacted_with_flags(name, tx, KEY_WOW64_64KEY)
    }
}

pub(super) fn open(root: Root, path: &str) -> Result<Option<RegKey>, String> {
    crate::rules::checked_key(root.rule_root(), path, KEY_READ)
}

pub(super) fn association(parent: &RegKey, name: &str) -> Option<Value> {
    let key = child(parent, name, None, KEY_READ).ok()?;
    if key.query_info().ok()?.sub_keys > 0 {
        return None;
    }
    Some(key.get_raw_value("").ok()?.into())
}

pub(super) fn scan_key(parent: &RegKey, name: &str) -> Option<Key> {
    Key::read(&child(parent, name, None, KEY_READ).ok()?, None).ok()
}

pub(super) fn repair(fix: &Fix, check: impl FnOnce(&Evidence) -> bool) -> Result<(), String> {
    let (root, path) = fix.export_key();
    let (parent, name) = crate::rules::split_parent(&path).ok_or("Invalid registry path")?;
    let parent = open(root, &parent)?.ok_or("Registry key no longer exists")?;
    let repair_one = || -> io::Result<()> {
        let tx = Transaction::new()?;
        let access = if matches!(fix, Fix::DeleteValue { .. }) { KEY_READ | KEY_SET_VALUE } else { KEY_READ };
        let key = child(&parent, &name, Some(&tx), access)?;
        let current = match fix {
            Fix::DeleteValue { value, .. } => {
                if value.is_empty() && key.query_info()?.sub_keys > 0 {
                    return Err(io::Error::other("File association changed. Scan again."));
                }
                Evidence::Value(key.get_raw_value(value)?.into())
            }
            Fix::DeleteKey { .. } => Evidence::Key(Key::read(&key, Some(&tx))?),
        };
        if !check(&current) {
            return Err(io::Error::other("The entry changed or its target is no longer missing. Scan again."));
        }
        match (&current, fix) {
            (Evidence::Value(_), Fix::DeleteValue { value, .. }) => key.delete_value(value)?,
            (Evidence::Key(branch), Fix::DeleteKey { .. }) => branch.remove(&parent, &name, &key, &tx)?,
            _ => unreachable!(),
        }
        drop(key);
        tx.commit()
    };
    repair_one().map_err(|error| error.to_string())
}

/// Exercise Windows transactions only on a fresh test key, never on a scan result.
#[test]
#[ignore = "uses a temporary HKCU registry key on Windows"]
fn transacted_repairs_keep_other_values_and_refuse_changed_subtrees() {
    struct Scratch(RegKey, String);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = self.0.delete_subkey_all(&self.1);
        }
    }

    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("Xiox_Verify_{}_{nonce}", std::process::id());
    let software = winreg::HKCU.open_subkey_with_flags("Software", KEY_ALL_ACCESS | KEY_WOW64_64KEY).unwrap();
    let (base, disposition) = software.create_subkey(&name).unwrap();
    assert!(matches!(disposition, REG_CREATED_NEW_KEY));
    let _scratch = Scratch(software, name.clone());
    let path = format!(r"Software\{name}\Entry");
    let (key, _) = base.create_subkey("Entry").unwrap();
    key.set_value("", &"gone").unwrap();
    key.set_value("Content Type", &"preserved").unwrap();
    let value = Fix::DeleteValue { root: Root::Hkcu, path: path.clone(), value: String::new() };
    let expected = Evidence::Value(association(&base, "Entry").unwrap());
    repair(&value, |current| *current == expected).unwrap();
    assert_eq!(key.get_raw_value("").unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(key.get_value::<String, _>("Content Type").unwrap(), "preserved");

    let (nested, _) = key.create_subkey("Server").unwrap();
    let stale = Evidence::Key(scan_key(&base, "Entry").unwrap());
    nested.set_value("", &"changed").unwrap();
    let tree = Fix::DeleteKey { root: Root::Hkcu, path };
    assert!(repair(&tree, |current| *current == stale).is_err());
    assert_eq!(nested.get_value::<String, _>("").unwrap(), "changed");
    drop(nested);
    drop(key);
    let fresh = Evidence::Key(scan_key(&base, "Entry").unwrap());
    repair(&tree, |current| *current == fresh).unwrap();
    assert_eq!(base.open_subkey("Entry").unwrap_err().kind(), io::ErrorKind::NotFound);
}

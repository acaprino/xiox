//! Remembered cleanup confirmations: the `confirmations` section of `pref.json` ([`xiox_app::prefs`]).
//!
//! When the user ticks "Don't ask again for these items" and confirms a cleanup in Cleanup or
//! Developers, every item key in that run is stored here. On a later run the confirmation dialog
//! is skipped only when EVERY selected item is already in the set; any newly selected item that
//! was never confirmed before opens the dialog again. Settings can restore confirmations by
//! clearing both sets.

use crate::view::ConfirmationsView;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use xiox_app::prefs::{Store, CONFIRMATIONS};

/// Serialized sets of already-confirmed item keys. Missing fields default to empty sets.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedConfirmations {
    /// Confirmed Cleanup item keys (`"cat:<name>"`, `"native:<id>"`, `"<cleaner>/<option>"`).
    pub cleanup: BTreeSet<String>,
    /// Confirmed Developers item keys (`"artifact:<mode>:<path_key>"`, `"worktree:permanent:<path_key>"`, `"session:<mode>:<agent>:<id>"`).
    pub developers: BTreeSet<String>,
}

/// Runtime store of confirmed item keys, optionally backed by `pref.json`.
#[derive(Default)]
pub struct Confirmations {
    saved: SavedConfirmations,
    store: Option<Store>,
}

impl Confirmations {
    /// In-memory store (tests, `--only-root`, profile mismatch): nothing read from or written to disk.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Loads remembered confirmations from `store` (falling back to empty sets on absence or corruption)
    /// and writes later changes back to the `confirmations` section.
    pub fn persisted(store: Store) -> Self {
        let saved = store
            .read::<SavedConfirmations>(CONFIRMATIONS)
            .unwrap_or_default();
        Self {
            saved,
            store: Some(store),
        }
    }

    /// True when `keys` is non-empty and every key was previously confirmed for Cleanup.
    pub fn all_cleanup_confirmed(&self, keys: &[String]) -> bool {
        !keys.is_empty() && keys.iter().all(|k| self.saved.cleanup.contains(k))
    }

    /// True when `keys` is non-empty and every key was previously confirmed for Developers.
    pub fn all_developers_confirmed(&self, keys: &[String]) -> bool {
        !keys.is_empty() && keys.iter().all(|k| self.saved.developers.contains(k))
    }

    /// Records `keys` as confirmed for Cleanup and saves best-effort to disk.
    pub fn remember_cleanup(&mut self, keys: impl IntoIterator<Item = String>) {
        let before = self.saved.cleanup.len();
        self.saved.cleanup.extend(keys);
        if self.saved.cleanup.len() != before {
            let _ = self.save();
        }
    }

    /// Records `keys` as confirmed for Developers and saves best-effort to disk.
    pub fn remember_developers(&mut self, keys: impl IntoIterator<Item = String>) {
        let before = self.saved.developers.len();
        self.saved.developers.extend(keys);
        if self.saved.developers.len() != before {
            let _ = self.save();
        }
    }

    /// Clears every remembered confirmation so future cleanups ask again.
    pub fn reset(&mut self) -> Result<(), String> {
        let previous = self.saved.clone();
        self.saved.cleanup.clear();
        self.saved.developers.clear();
        if let Err(err) = self.save() {
            self.saved = previous;
            return Err(err);
        }
        Ok(())
    }

    /// Total number of remembered item keys across Cleanup and Developers.
    pub fn remembered_count(&self) -> usize {
        self.saved.cleanup.len() + self.saved.developers.len()
    }

    /// View for the Settings screen.
    pub fn view(&self) -> ConfirmationsView {
        ConfirmationsView {
            remembered: self.remembered_count(),
        }
    }

    fn save(&self) -> Result<(), String> {
        match &self.store {
            Some(store) => store.write(CONFIRMATIONS, &self.saved),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiox_app::prefs::CLEANUP;

    #[test]
    fn all_confirmed_requires_non_empty_and_every_key_known() {
        let mut c = Confirmations::in_memory();
        assert_eq!(c.remembered_count(), 0);
        assert!(!c.all_cleanup_confirmed(&[]));
        assert!(!c.all_developers_confirmed(&[]));

        c.remember_cleanup(["cat:Temp".into(), "native:clipboard".into()]);
        assert_eq!(c.remembered_count(), 2);
        assert!(c.all_cleanup_confirmed(&["cat:Temp".into()]));
        assert!(c.all_cleanup_confirmed(&["cat:Temp".into(), "native:clipboard".into()]));
        assert!(
            !c.all_cleanup_confirmed(&["cat:Temp".into(), "firefox/cache".into()]),
            "any newly selected item must ask again"
        );
        assert!(
            !c.all_developers_confirmed(&["cat:Temp".into()]),
            "cleanup and developers namespaces are separate"
        );

        c.remember_developers(["artifact:recycle:d:\\p\\a\\target".into()]);
        assert_eq!(c.remembered_count(), 3);
        assert!(c.all_developers_confirmed(&["artifact:recycle:d:\\p\\a\\target".into()]));
        assert!(!c.all_developers_confirmed(&["artifact:permanent:d:\\p\\a\\target".into()]));
    }

    #[test]
    fn persisted_confirmations_round_trip_without_touching_other_sections(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path().join("pref.json"));
        store.write(CLEANUP, &vec!["keep-me".to_string()])?;

        let mut c = Confirmations::persisted(store.clone());
        assert_eq!(c.view(), ConfirmationsView { remembered: 0 });
        c.remember_cleanup(["cat:Temp".into()]);
        c.remember_developers(["artifact:recycle:c:\\p\\a\\target".into()]);
        assert_eq!(c.view(), ConfirmationsView { remembered: 2 });

        let reloaded = Confirmations::persisted(store.clone());
        assert_eq!(reloaded.view(), ConfirmationsView { remembered: 2 });
        assert!(reloaded.all_cleanup_confirmed(&["cat:Temp".into()]));
        assert!(reloaded.all_developers_confirmed(&["artifact:recycle:c:\\p\\a\\target".into()]));
        assert_eq!(
            store.read::<Vec<String>>(CLEANUP),
            Some(vec!["keep-me".to_string()])
        );

        c.reset()?;
        assert_eq!(c.view(), ConfirmationsView { remembered: 0 });
        let after_reset = Confirmations::persisted(store.clone());
        assert_eq!(after_reset.view(), ConfirmationsView { remembered: 0 });
        assert!(!after_reset.all_cleanup_confirmed(&["cat:Temp".into()]));
        assert!(
            !after_reset.all_developers_confirmed(&["artifact:recycle:c:\\p\\a\\target".into()])
        );
        assert_eq!(
            store.read::<Vec<String>>(CLEANUP),
            Some(vec!["keep-me".to_string()])
        );
        Ok(())
    }
}

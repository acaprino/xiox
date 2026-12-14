//! Where an analysis spent its time, and the sentence that says it. A long analysis names its slow part: the
//! catalog (categories, native entries, rules) or the search of the drives, and for the drives whether their index
//! could be read and how many folders had to be opened all the same.

use super::global::Effort;
use crate::sys::{fmt_count, plural};
use std::time::Duration;
use xiox_model::fmt_duration;

/// A shorter analysis says nothing: nobody waited for it.
const WORTH_TELLING: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    /// Wall time includes waiting for the concurrent NTFS reader.
    pub elapsed: Duration,
    /// The categories, the native entries and the rules.
    pub catalog: Duration,
    /// The search of the drives, when it ran.
    pub drives: Option<Effort>,
}

fn told(time: Duration) -> String {
    fmt_duration(u64::try_from(time.as_millis()).unwrap_or(u64::MAX))
}

impl Timing {
    pub(crate) fn total(&self) -> Duration {
        self.elapsed
    }

    /// The sentence under a long analysis; `None` for a short one.
    pub(crate) fn note(&self) -> Option<String> {
        if self.total() < WORTH_TELLING {
            return None;
        }
        let Some(drives) = self.drives else {
            return Some(format!("The analysis took {}.", told(self.total())));
        };
        let mut note = format!(
            "The analysis took {}: {} for the catalog, {} for the drives.",
            told(self.total()),
            told(self.catalog),
            told(drives.walk),
        );
        let opened = plural(drives.opened, "folder", "folders");
        note.push_str(&if drives.indexed == 0 {
            format!(" No drive had an index to read (it takes administrator rights and NTFS), so every folder was opened: {opened}.")
        } else if drives.indexed < drives.roots {
            format!(" {} of {} drives had an index to read; {opened} were opened.", drives.indexed, drives.roots)
        } else {
            format!(
                " The drives' index, read in {}, left {} of {} to open.",
                told(drives.index),
                fmt_count(drives.opened),
                plural(drives.folders, "folder", "folders"),
            )
        });
        if drives.checked > 0 {
            note.push_str(&format!(" Checking {} took {}.", plural(drives.checked, "file", "files"), told(drives.verify)));
        }
        Some(note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn effort(indexed: usize, roots: usize) -> Effort {
        Effort { index: secs(3), walk: secs(32), verify: secs(8), opened: 12_430, folders: 301_224, checked: 48_112, indexed, roots }
    }

    #[test]
    fn an_index_outlasting_the_catalog_counts_once() {
        let drives = Effort { index: secs(8), walk: secs(2), ..effort(1, 1) };
        let timing = Timing { elapsed: secs(10), catalog: secs(1), drives: Some(drives) };
        assert!(timing.note().unwrap().starts_with("The analysis took 10 s"));
    }

    #[test]
    fn a_long_analysis_says_where_the_time_went() {
        for (timing, expected) in [
            (Timing { elapsed: secs(4), catalog: secs(4), drives: None }, None),
            (Timing { elapsed: secs(4), catalog: secs(2), drives: Some(Effort { walk: secs(2), ..Effort::default() }) }, None),
            (Timing { elapsed: secs(61), catalog: secs(61), drives: None }, Some("The analysis took 1 min 01 s.")),
            (
                Timing { elapsed: secs(41), catalog: secs(9), drives: Some(effort(2, 2)) },
                Some(
                    "The analysis took 41 s: 9 s for the catalog, 32 s for the drives. The drives' index, read in 3 s, left 12,430 of \
                     301,224 folders to open. Checking 48,112 files took 8 s.",
                ),
            ),
            (
                Timing { elapsed: secs(41), catalog: secs(9), drives: Some(effort(0, 2)) },
                Some(
                    "The analysis took 41 s: 9 s for the catalog, 32 s for the drives. No drive had an index to read (it takes \
                     administrator rights and NTFS), so every folder was opened: 12,430 folders. Checking 48,112 files took 8 s.",
                ),
            ),
            (
                Timing { elapsed: secs(41), catalog: secs(9), drives: Some(Effort { checked: 0, ..effort(1, 2) }) },
                Some("The analysis took 41 s: 9 s for the catalog, 32 s for the drives. 1 of 2 drives had an index to read; 12,430 folders were opened."),
            ),
        ] {
            assert_eq!(timing.note().as_deref(), expected, "{timing:?}");
        }
    }
}

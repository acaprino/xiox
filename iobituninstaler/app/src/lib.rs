//! # sgombro — deep uninstaller for Windows, as a library
//!
//! The command-line tool (`sgombro.exe`) is a thin layer over these modules; other programs can
//! use them directly:
//!
//! ```no_run
//! use sgombro::{programs, scan, clean};
//! let all = programs::list_programs(false);
//! let p = all.iter().find(|p| p.name.contains("Esempio")).unwrap();
//! let fp = scan::fingerprint(p, &all);              // before the uninstaller runs
//! // ... run programs::uninstall_command(p, false) ...
//! let (leftovers, notes) = scan::scan_leftovers(&fp, false, |_| {});
//! let chosen: Vec<_> = leftovers.into_iter().filter(|l| l.checked).collect();
//! let backup = clean::make_backup(&p.name, &chosen, |_| {});   // optional
//! let result = clean::clean(&chosen, true, |_| {});
//! # let _ = (notes, backup, result);
//! ```
//!
//! * [`programs`] — installed programs from the Uninstall registry keys.
//! * [`scan`] — leftover scan (files, registry, services, scheduled tasks, shortcuts, Prefetch).
//! * [`clean`] — backup, removal (Recycle Bin or permanent, delete-on-reboot), restore, history.
//! * [`monitor`] — install monitor: before/after snapshots, logs, background daemon.
//! * [`util`] — path rules (never-delete list), process and shell helpers.

pub mod clean;
pub mod monitor;
pub mod programs;
pub mod scan;
pub mod util;

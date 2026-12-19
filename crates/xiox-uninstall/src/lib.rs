//! Deep uninstall for Windows, without a window: the programs installed on the PC (desktop
//! programs from the Uninstall keys and the apps of the Microsoft Store), what each one leaves
//! behind after its own uninstaller ran, the removal of those leftovers with an optional backup,
//! and an install monitor that records what an installation creates so that it can be removed
//! later too.
//!
//! The rules come from `iobituninstaler/app` (the `sgombro` rebuild and its `MECHANICS.md`). The
//! crate is laid out as a small pipeline:
//!
//! * [`paths`], [`names`], [`places`]: pure rules on paths and names, and the never-remove list;
//! * [`registry`]: the registry seen through a trait (the real one on Windows, an in-memory one
//!   in the tests), so every rule that reads the registry is tested on data;
//! * [`program`] and [`store`]: what is installed (desktop programs, Store packages) and how its
//!   own uninstaller is started;
//! * [`scan`]: the program's fingerprint (taken before its uninstaller runs) and the leftover scan;
//! * [`clean`]: backup, removal (Recycle Bin or permanent, delete at restart), restore;
//! * [`monitor`] and [`watch`]: snapshots before and after an install, their difference, the logs,
//!   and the state machine that tells when an installer starts and ends;
//! * [`uninstaller`]: the program's own removal, and the wait for it;
//! * [`system`]: the few Windows calls (processes, the shell, the restart queue), absent elsewhere.

pub mod clean;
pub mod icons;
pub mod leftover;
pub mod monitor;
pub mod names;
pub mod paths;
pub mod places;
pub mod program;
pub mod registry;
pub mod scan;
pub mod store;
pub mod system;
pub mod uninstaller;
pub mod watch;

pub use leftover::{Kind, Leftover};
pub use places::Places;
pub use program::{Program, Source};
pub use registry::{Hive, Registry};

#[cfg(windows)]
pub mod installer_info;

//! Motore di Xiox senza interfaccia: i moduli che pulizia, registro e sviluppatori
//! condividono, indipendenti dall'interfaccia.

pub mod account;
pub mod app;
pub mod autoclean;
pub mod browserdb;
pub mod claude_versions;
pub mod cleaner;
pub mod cleanup;
pub mod confirmations;
pub mod dev;
#[cfg(test)]
mod drift;
pub mod envpath;
pub mod hibernate;
#[cfg(test)]
mod live_checks;
mod local_model;
pub mod native;
pub mod netcreds;
pub mod notify;
mod parallel;
pub mod programs;
pub mod pump;
pub mod regbackup;
pub mod registry;
pub mod regstate;
pub mod rules;
pub mod rustup_clean;
pub mod storage;
pub mod sys;
pub mod sysclean;
pub mod view;
pub mod winold;
pub mod winupdate;
pub mod wipe;
pub mod wsl;

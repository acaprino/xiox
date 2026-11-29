//! The decisions of the tray program (`xiox-sentinel`), apart from Windows so that they can be tested. The program
//! itself is `main.rs` and `win.rs`.

use std::path::Path;
use xiox_model::SentinelSettings;

/// The sentinel never runs raised: it starts programs and lives in a folder its user can write. With UAC switched off
/// there is no unraised program to be (nor a prompt to skip), so it runs.
pub fn may_run(raised: bool, uac_on: bool) -> bool {
    !(raised && uac_on)
}

/// The `Run` entry for `exe`, when the settings ask to start at sign-in.
pub fn run_value(settings: SentinelSettings, exe: &Path) -> Option<String> {
    settings.starts_with_windows().then(|| quoted(exe))
}

/// What to do with the `Run` entry as it is now.
#[derive(Debug, PartialEq, Eq)]
pub enum RunKey {
    Keep,
    Set(String),
    Delete,
}

/// Only this copy's own entry is ever removed: another copy (portable beside installed) keeps its.
pub fn run_key_change(current: Option<&str>, settings: SentinelSettings, exe: &Path) -> RunKey {
    match run_value(settings, exe) {
        Some(wanted) if current != Some(wanted.as_str()) => RunKey::Set(wanted),
        Some(_) => RunKey::Keep,
        None if current == Some(quoted(exe).as_str()) => RunKey::Delete,
        None => RunKey::Keep,
    }
}

fn quoted(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(in_tray: bool, start_with_windows: bool) -> SentinelSettings {
        SentinelSettings { in_tray, start_with_windows, watch: false }
    }

    #[test]
    fn a_raised_sentinel_may_not_run_while_uac_is_on() {
        assert!(!may_run(true, true), "raised through UAC, or the built-in Administrator");
        assert!(may_run(false, true));
        assert!(may_run(false, false));
        assert!(may_run(true, false), "UAC off: everything runs so");
    }

    #[test]
    fn run_value_quotes_the_path_and_follows_the_switches() {
        let exe = Path::new(r"C:\x\xiox-sentinel.exe");
        assert_eq!(run_value(settings(true, true), exe), Some(r#""C:\x\xiox-sentinel.exe""#.to_string()));
        assert_eq!(run_value(settings(false, true), exe), None);
        assert_eq!(run_value(settings(true, false), exe), None);
    }

    #[test]
    fn the_run_entry_is_written_when_it_differs_and_only_its_own_is_removed() {
        let exe = Path::new(r"C:\x\xiox-sentinel.exe");
        let own = r#""C:\x\xiox-sentinel.exe""#;
        let other = r#""D:\portable\xiox-sentinel.exe""#;
        assert_eq!(run_key_change(None, settings(true, true), exe), RunKey::Set(own.to_string()));
        assert_eq!(run_key_change(Some(other), settings(true, true), exe), RunKey::Set(own.to_string()));
        assert_eq!(run_key_change(Some(own), settings(true, true), exe), RunKey::Keep);
        assert_eq!(run_key_change(Some(own), settings(false, true), exe), RunKey::Delete);
        assert_eq!(run_key_change(Some(other), settings(true, false), exe), RunKey::Keep);
        assert_eq!(run_key_change(None, settings(true, false), exe), RunKey::Keep);
    }
}

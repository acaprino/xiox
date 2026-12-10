//! The decisions of the tray program (`xiox-sentinel`), apart from Windows so that they can be tested. The program
//! itself is `main.rs` and `win.rs`.

pub mod check;
pub mod disks;
pub mod installs;
pub mod jobs;
pub mod schedule;
pub mod state;

use std::path::Path;
use xiox_model::{Alert, SentinelSettings};

/// A size as the notices say it.
pub fn size(bytes: u64) -> String {
    let gb = bytes as f64 / f64::from(1u32 << 30);
    if gb >= 1.0 { format!("{gb:.1} GB") } else { format!("{:.0} MB", gb * 1024.0) }
}

/// The title and text of one notification for `alerts` (Windows keeps 63 and 255 characters).
pub fn summary(alerts: &[Alert]) -> (String, String) {
    let clip = |s: &str, max: usize| s.chars().take(max).collect::<String>();
    match alerts {
        [one] => (clip(&one.title, 63), clip(&one.text, 255)),
        many => {
            let texts: Vec<&str> = many.iter().map(|a| a.text.as_str()).collect();
            (format!("{} notices", many.len()), clip(&texts.join("\n"), 255))
        }
    }
}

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
        SentinelSettings { in_tray, start_with_windows, watch: false, record_installs: false }
    }

    #[test]
    fn a_raised_sentinel_may_not_run_while_uac_is_on() {
        assert!(!may_run(true, true), "raised through UAC, or the built-in Administrator");
        assert!(may_run(false, true));
        assert!(may_run(false, false));
        assert!(may_run(true, false), "UAC off: everything runs so");
    }

    #[test]
    fn the_summary_of_many_alerts_fits_a_notification() {
        let alert = |n: usize| Alert { at_ms: 0, title: "t".repeat(80), text: format!("{n}{}", "x".repeat(100)) };
        let (title, text) = summary(&[alert(1)]);
        assert_eq!((title.len(), text.len()), (63, 101));
        let (title, text) = summary(&[alert(1), alert(2), alert(3)]);
        assert_eq!(title, "3 notices");
        assert_eq!(text.len(), 255);
        assert!(text.starts_with("1x"));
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

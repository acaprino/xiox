//! What the tray says when it has recorded an installation. The recording itself is `xiox_uninstall::monitor`'s; its
//! thread is `record.rs` of the program.

use xiox_model::Alert;
use xiox_uninstall::monitor::InstallLog;

/// The notice of a recorded installation: what was installed and where to remove it.
pub fn alert(log: &InstallLog, at_ms: i64) -> Alert {
    let items = match log.items.len() {
        1 => "1 item".to_string(),
        n => format!("{n} items"),
    };
    Alert {
        at_ms,
        title: "Installation recorded".into(),
        text: format!(
            "{} created {items}. To remove all of it later, open Xiox: Programs, Recorded installs.",
            log.title()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiox_uninstall::monitor::Installed;
    use xiox_uninstall::{Kind, Leftover};

    fn log(programs: &[&str], items: usize) -> InstallLog {
        InstallLog {
            id: "20261210-101500".into(),
            label: "setup.exe".into(),
            took_s: 30,
            programs: programs.iter().map(|n| Installed { id: format!("HKLM\\{n}"), name: n.to_string() }).collect(),
            items: (0..items).map(|i| Leftover::file(Kind::File, &format!(r"C:\x\{i}"), "created at install")).collect(),
        }
    }

    #[test]
    fn the_notice_names_the_installation_and_where_to_remove_it() {
        let cases = [
            (log(&["Zapper"], 1), "Zapper created 1 item."),
            (log(&["Zapper", "Zapper Helper"], 12), "Zapper (+1 more) created 12 items."),
            (log(&[], 3), "setup.exe created 3 items."),
        ];
        for (log, start) in cases {
            let a = alert(&log, 7);
            assert_eq!((a.at_ms, a.title.as_str()), (7, "Installation recorded"));
            assert!(a.text.starts_with(start), "{}", a.text);
            assert!(a.text.ends_with("Programs, Recorded installs."), "{}", a.text);
        }
    }
}

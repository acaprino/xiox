//! What a registry value points at on disk, and whether it is certainly gone.
//!
//! The scanner deletes what it reports, so a value is reported only when no way to read it finds
//! anything:
//! - a value is read as a quoted program, as a whole path, and as a path cut before each space or
//!   comma (a command line and its arguments, `file.dll,-100`, `file.dll\2`), each also with
//!   `.exe` added when it has no extension, as Windows does to start a program;
//! - each reading is also looked for where a 32-bit program would find it ([`Disk::twins`]);
//! - one reading that is there, or that cannot be told (a disk that is not fixed, a link on the
//!   way, access denied), keeps the value;
//! - what is in Windows' own folder or belongs to a packaged app is never judged: Windows
//!   registers programs whose file comes later or lives in the app package;
//! - what names no absolute path with a drive letter (`combase.dll`, `@resource`, an unknown
//!   `%VAR%`) is not judged at all.

/// What the disk says about one absolute path.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seen {
    File,
    Folder,
    /// Certainly not there, on a fixed disk that is.
    Gone,
    /// It cannot be told.
    Unknown,
}

/// The disk as the scanner needs it: the real one in production, a list of paths in tests.
pub trait Disk {
    fn look(&self, path: &str) -> Seen;
    /// The same path as a 32-bit program names it, and the other way round (`System32` and
    /// `SysWOW64`, `Program Files` and `Program Files (x86)`).
    fn twins(&self, path: &str) -> Vec<String>;
}

/// The verdict on one value.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// Nothing to judge: the value names no absolute path.
    Unjudged,
    /// Something is there, or it cannot be told.
    Kept,
    /// Every reading is certainly gone: the path to show.
    Gone(String),
}

impl Verdict {
    /// The path to show, when the value is gone.
    pub fn gone(self) -> Option<String> {
        match self {
            Verdict::Gone(path) => Some(path),
            Verdict::Unjudged | Verdict::Kept => None,
        }
    }

    /// The verdict on an entry that names several files (the servers of a COM class, the files of
    /// a type library): the first path to show when there is at least one and all are gone.
    pub fn all_gone(verdicts: impl IntoIterator<Item = Verdict>) -> Option<String> {
        let mut first = None;
        for verdict in verdicts {
            let path = verdict.gone()?;
            first.get_or_insert(path);
        }
        first
    }
}

/// Judges values against a disk; `windir` is Windows' own folder (`C:\Windows`).
pub struct Judge<'a> {
    pub disk: &'a dyn Disk,
    pub windir: &'a str,
}

/// One way to read a value. Only the whole value may name a folder: a cut that lands on a folder
/// (`C:\Program Files\Vendor` of `C:\Program Files\Vendor App\app.exe`) proves nothing.
struct Reading {
    path: String,
    whole: bool,
}

/// Characters no path contains: a reading with one of them is arguments, not a path.
const NOT_IN_A_PATH: &[char] = &['"', '<', '>', '|', '*', '?', '%'];

/// Extensions after which a command line is cut for display.
const SHOWN_EXT: &[&str] =
    &[".exe", ".dll", ".ocx", ".sys", ".cpl", ".scr", ".com", ".chm", ".hlp", ".tlb", ".olb", ".msc", ".bat", ".cmd", ".ax"];

impl Judge<'_> {
    /// The verdict on a value that names a file: a path or a command line, variables expanded.
    pub fn file(&self, text: &str) -> Verdict {
        let text = self.plain(text);
        // A cut at a space may leave a perfectly valid prefix of an undecidable path.
        // Never diagnose that prefix alone (e.g. C:\Program in C:\Program Files\%UNKNOWN%).
        let program = shown(&text);
        if program.contains('%') || (text.starts_with('"') && !text[1..].contains('"')) {
            return Verdict::Unjudged;
        }
        let readings = readings(&text);
        if !readings.first().is_some_and(|r| absolute(&r.path)) {
            return Verdict::Unjudged;
        }
        let paths: Vec<&Reading> = readings.iter().filter(|r| is_path(&r.path)).collect();
        if paths.is_empty() {
            return Verdict::Unjudged;
        }
        if paths.iter().any(|r| self.kept(&r.path, r.whole)) {
            Verdict::Kept
        } else {
            Verdict::Gone(program)
        }
    }

    /// The verdict on a value that names a folder.
    pub fn folder(&self, text: &str) -> Verdict {
        let path = self.plain(text);
        let path = path.trim_end_matches('\\');
        if !is_path(path) {
            Verdict::Unjudged
        } else if self.kept(path, true) {
            Verdict::Kept
        } else {
            Verdict::Gone(path.to_string())
        }
    }

    /// The path, or its twin, is there, cannot be told, or is not ours to judge.
    fn kept(&self, path: &str, whole: bool) -> bool {
        std::iter::once(path.to_string()).chain(self.disk.twins(path)).any(|p| {
            self.not_ours(&p)
                || match self.disk.look(&p) {
                    Seen::File | Seen::Unknown => true,
                    Seen::Folder => whole,
                    Seen::Gone => false,
                }
        })
    }

    /// Windows' own folder, and the packaged apps (`WindowsApps` is not readable).
    fn not_ours(&self, path: &str) -> bool {
        let path = path.to_lowercase();
        let windir = self.windir.trim_end_matches('\\').to_lowercase();
        path.contains("\\windowsapps\\")
            || path.strip_prefix(&windir).is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
    }

    /// The value without the kernel's spellings of a path (`\??\C:\…`, `\SystemRoot\…`).
    fn plain(&self, text: &str) -> String {
        let s = text.trim();
        let s = s.strip_prefix("\\??\\").unwrap_or(s);
        match s.get(..12) {
            Some(head) if head.eq_ignore_ascii_case("\\SystemRoot\\") => {
                format!("{}\\{}", self.windir.trim_end_matches('\\'), &s[12..])
            }
            _ => s.to_string(),
        }
    }
}

/// Every way to read `text`, the whole value first.
fn readings(text: &str) -> Vec<Reading> {
    let mut out = Vec::new();
    if let Some(rest) = text.strip_prefix('"') {
        // The program is what the quotes hold; what follows is its arguments.
        push(&mut out, rest.split('"').next().unwrap_or(""), true);
    } else {
        push(&mut out, text, true);
        for (i, _) in text.match_indices([' ', ',']) {
            push(&mut out, &text[..i], false);
        }
        // `file.dll\2`: the type library is resource 2 of the file.
        let index = |i: &str| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit());
        if let Some((file, _)) = text.rsplit_once('\\').filter(|(_, i)| index(i)) {
            push(&mut out, file, false);
        }
    }
    out
}

/// Adds the reading `path` and, without an extension, the program Windows would start for it.
fn push(out: &mut Vec<Reading>, path: &str, whole: bool) {
    let path = path.trim();
    if path.is_empty() || out.iter().any(|r| r.path == path) {
        return;
    }
    out.push(Reading { path: path.to_string(), whole });
    let name = path.rsplit('\\').next().unwrap_or(path);
    if !name.contains('.') {
        out.push(Reading { path: format!("{path}.exe"), whole: false });
    }
}

/// `C:\…`: absolute, with a drive letter.
fn absolute(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
}

/// An absolute path that can be looked for as it is.
fn is_path(path: &str) -> bool {
    absolute(path) && !path.contains(NOT_IN_A_PATH) && !path[2..].contains(':')
}

/// The path to show for a value that is gone: the quoted program, else the value up to its first
/// known extension, else up to its first comma.
fn shown(text: &str) -> String {
    if let Some(rest) = text.strip_prefix('"') {
        return rest.split('"').next().unwrap_or("").trim().to_string();
    }
    let lower = text.to_ascii_lowercase();
    let after_ext = SHOWN_EXT
        .iter()
        .filter_map(|ext| {
            let end = lower.find(ext)? + ext.len();
            matches!(lower[end..].chars().next(), None | Some(' ' | ',' | '"' | '/' | '.' | '\\')).then_some(end)
        })
        .min();
    let end = after_ext.or_else(|| text.find(',')).unwrap_or(text.len());
    text[..end].trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disk that holds only the listed files and folders (a folder ends with `\`), with the
    /// WOW64 twins of a real PC. `D:` is a disk that is not fixed.
    struct Listed(&'static [&'static str]);

    const TWINS: &[(&str, &str)] = &[
        (r"c:\windows\system32\", r"C:\Windows\SysWOW64\"),
        (r"c:\windows\syswow64\", r"C:\Windows\System32\"),
        (r"c:\program files\", r"C:\Program Files (x86)\"),
        (r"c:\program files (x86)\", r"C:\Program Files\"),
    ];

    impl Disk for Listed {
        fn look(&self, path: &str) -> Seen {
            if path.to_lowercase().starts_with("d:") {
                Seen::Unknown
            } else if self.0.iter().any(|f| f.eq_ignore_ascii_case(path)) {
                Seen::File
            } else if self.0.iter().any(|f| f.strip_suffix('\\').is_some_and(|d| d.eq_ignore_ascii_case(path))) {
                Seen::Folder
            } else {
                Seen::Gone
            }
        }

        fn twins(&self, path: &str) -> Vec<String> {
            let lower = path.to_lowercase();
            TWINS
                .iter()
                .filter(|(from, _)| lower.starts_with(from))
                .map(|(from, to)| format!("{to}{}", &path[from.len()..]))
                .collect()
        }
    }

    const DISK: Listed = Listed(&[
        r"C:\Program Files\Vendor\",
        r"C:\Program Files\Vendor App\app.exe",
        r"C:\Program Files\Vendor App\tool.exe",
        r"C:\Program Files\Vendor App\lib.dll",
        r"C:\Program Files (x86)\Old\old.exe",
        r"C:\Tools\run.cmd",
    ]);

    fn file(text: &str) -> Verdict {
        Judge { disk: &DISK, windir: r"C:\Windows" }.file(text)
    }

    fn gone(path: &str) -> Verdict {
        Verdict::Gone(path.to_string())
    }

    #[test]
    fn a_value_is_gone_only_when_no_reading_finds_a_file() {
        for (text, verdict) in [
            // What is there, however the value writes it.
            (r"C:\Program Files\Vendor App\app.exe", Verdict::Kept),
            (r#""C:\Program Files\Vendor App\app.exe" /background"#, Verdict::Kept),
            (r"C:\Program Files\Vendor App\app.exe --minimized", Verdict::Kept),
            (r#"C:\Program Files\Vendor App\app.exe "%1""#, Verdict::Kept),
            (r"C:\Program Files\Vendor App\lib.dll,-100", Verdict::Kept),
            (r"C:\Program Files\Vendor App\lib.dll\2", Verdict::Kept),
            (r"  C:\Tools\run.cmd  ", Verdict::Kept),
            // A program named without its extension, alone or before its arguments.
            (r"C:\Program Files\Vendor App\tool", Verdict::Kept),
            (r"C:\Program Files\Vendor App\tool /Processid:{11111111-2222-3333-4444-555555555555}", Verdict::Kept),
            (r#""C:\Program Files\Vendor App\tool" -Embedding"#, Verdict::Kept),
            // A folder counts only as the whole value.
            (r"C:\Program Files\Vendor", Verdict::Kept),
            // What is gone.
            (r"C:\Program Files\Gone\app.exe", gone(r"C:\Program Files\Gone\app.exe")),
            (r#""C:\Program Files\Gone\app.exe" /background"#, gone(r"C:\Program Files\Gone\app.exe")),
            (r"C:\Program Files\Gone\app.exe --minimized", gone(r"C:\Program Files\Gone\app.exe")),
            (r#"C:\Program Files\Gone\app.exe "%1""#, gone(r"C:\Program Files\Gone\app.exe")),
            (r"C:\Program Files\Gone\lib.dll,-100", gone(r"C:\Program Files\Gone\lib.dll")),
            (r"C:\Program Files\Gone\lib.tlb\2", gone(r"C:\Program Files\Gone\lib.tlb")),
            (r"C:\Program Files\Gone\tool /x", gone(r"C:\Program Files\Gone\tool /x")),
            // The folder `Vendor` is there, the program `Vendor Gone\app.exe` is not.
            (r"C:\Program Files\Vendor Gone\app.exe", gone(r"C:\Program Files\Vendor Gone\app.exe")),
            // Nothing to judge.
            ("", Verdict::Unjudged),
            ("combase.dll", Verdict::Unjudged),
            (r"rundll32.exe C:\Program Files\Gone\lib.dll,Entry", Verdict::Unjudged),
            (r"@C:\Program Files\Gone\lib.dll,-100", Verdict::Unjudged),
            (r"%UnknownVar%\app.exe", Verdict::Unjudged),
            (r"C:\%UnknownVar%\app.exe /x", Verdict::Unjudged),
            (r"C:\Program Files\%UnknownVar%\app.exe /x", Verdict::Unjudged),
            (r#""C:\Apps\unterminated.exe"#, Verdict::Unjudged),
            (r"\\server\share\app.exe", Verdict::Unjudged),
            (r"C:/Program Files/Gone/app.exe", Verdict::Unjudged),
        ] {
            assert_eq!(file(text), verdict, "{text}");
        }
    }

    #[test]
    fn what_cannot_be_told_or_is_not_ours_is_kept() {
        for text in [
            // A disk that is not fixed.
            r"D:\Apps\app.exe",
            r#""D:\Apps\app.exe" /x"#,
            // Packaged apps, in the machine's store and in the user's aliases.
            r"C:\Program Files\WindowsApps\Vendor.App_1.0.0.0_x64__abc\App.exe",
            r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\Vendor.App_abc\app.exe",
            // Windows' own folder, in every spelling.
            r"C:\Windows\System32\SnippingTool.exe",
            r"c:\windows\system32\absent.dll",
            r"\SystemRoot\System32\absent.sys",
            r"\??\C:\Windows\absent.exe",
            r"C:\WINDOWS\system32\absent.exe /flag",
            // A 32-bit program's file, registered under the 64-bit name and the other way round.
            r"C:\Program Files\Old\old.exe",
            r"C:\Program Files (x86)\Vendor App\app.exe -x",
        ] {
            assert_eq!(file(text), Verdict::Kept, "{text}");
        }
        // A folder whose name only starts like Windows' is judged.
        assert_eq!(file(r"C:\WindowsOld\app.exe"), gone(r"C:\WindowsOld\app.exe"));
    }

    #[test]
    fn a_32_bit_file_in_the_system_folder_is_found_through_its_twin() {
        let disk = Listed(&[r"C:\Windows\SysWOW64\legacy.ocx"]);
        // Windows' own folder is not judged whatever the disk says; another root shows the twin at work.
        let judge = Judge { disk: &disk, windir: r"C:\Other" };
        assert_eq!(judge.file(r"C:\Windows\System32\legacy.ocx"), Verdict::Kept);
        assert_eq!(judge.file(r"C:\Windows\System32\absent.ocx"), gone(r"C:\Windows\System32\absent.ocx"));
    }

    #[test]
    fn a_folder_is_gone_only_when_nothing_has_its_name() {
        let judge = Judge { disk: &DISK, windir: r"C:\Windows" };
        for (text, verdict) in [
            (r"C:\Program Files\Vendor\", Verdict::Kept),
            (r"C:\Program Files\Vendor App\app.exe", Verdict::Kept),
            (r"C:\Program Files (x86)\Vendor\", Verdict::Kept),
            (r"C:\Windows\Installer\Absent\", Verdict::Kept),
            (r"D:\Absent\", Verdict::Kept),
            (r"C:\Program Files\Gone\", gone(r"C:\Program Files\Gone")),
            (r"Gone\", Verdict::Unjudged),
            ("", Verdict::Unjudged),
        ] {
            assert_eq!(judge.folder(text), verdict, "{text}");
        }
    }

    #[test]
    fn an_entry_with_several_files_is_gone_only_when_all_of_them_are() {
        let all = |texts: &[&str]| Verdict::all_gone(texts.iter().map(|t| file(t)));
        let gone_dll = r"C:\Program Files\Gone\lib.dll";
        let gone_exe = r#""C:\Program Files\Gone\app.exe" -Embedding"#;
        assert_eq!(all(&[gone_dll]), Some(gone_dll.to_string()));
        assert_eq!(all(&[gone_dll, gone_exe]), Some(gone_dll.to_string()));
        for kept in [
            &[][..],
            // One server is there.
            &[gone_dll, r"C:\Program Files\Vendor App\app.exe -Embedding"],
            // One server is found by Windows its own way, or has no value at all.
            &[gone_exe, "combase.dll"],
            &[gone_dll, ""],
            // One server is Windows' own.
            &[gone_dll, r"C:\Windows\System32\absent.exe"],
        ] {
            assert_eq!(all(kept), None, "{kept:?}");
        }
    }

    #[test]
    fn the_shown_path_is_the_program_not_its_arguments() {
        for (text, path) in [
            (r#""C:\Program Files\A b\x.exe" /bg"#, r"C:\Program Files\A b\x.exe"),
            (r"C:\Program Files\A b\x.exe -m", r"C:\Program Files\A b\x.exe"),
            (r"C:\x\y.dll,-100", r"C:\x\y.dll"),
            (r"C:\x\y.dll\2", r"C:\x\y.dll"),
            (r"C:\x\y.bin,3", r"C:\x\y.bin"),
            (r"C:\x\no extension", r"C:\x\no extension"),
        ] {
            assert_eq!(shown(text), path, "{text}");
        }
    }
}

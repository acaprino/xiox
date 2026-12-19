//! Paths as Windows compares them: case-insensitive, either separator, no trailing separator, and
//! "inside" only on a separator boundary (`C:\App` does not hold `C:\App2`).
//!
//! Every function is pure text: the same rules hold on a path read from the registry, from a
//! command line or from the disk.

use std::path::Path;

/// Lower case, backslashes, no quotes, no trailing backslash (a drive root keeps its own).
pub fn norm(p: &str) -> String {
    let mut s = p.trim().trim_matches('"').replace('/', "\\").to_lowercase();
    while s.ends_with('\\') && s.len() > 3 {
        s.pop();
    }
    s
}

/// `child` is `parent` itself or inside it. An empty or too short parent (a bare drive letter)
/// never holds anything: an empty prefix would hold every path.
pub fn is_inside(child: &str, parent: &str) -> bool {
    let c = norm(child);
    let p = norm(parent);
    if p.len() < 4 || c.is_empty() {
        return false;
    }
    c == p || (c.starts_with(&p) && c.as_bytes().get(p.len()) == Some(&b'\\'))
}

/// A text (a command line, a registry value) names a path inside `dir`: the folder's name is
/// followed by a separator, a quote, a space, a comma, a semicolon or the end of the text.
pub fn mentions_dir(text: &str, dir: &str) -> bool {
    let d = norm(dir);
    if d.len() < 4 {
        return false;
    }
    let t = text.to_lowercase().replace('/', "\\");
    let mut start = 0;
    while let Some(i) = t[start..].find(&d) {
        let end = start + i + d.len();
        match t.as_bytes().get(end) {
            None | Some(b'\\' | b'"' | b' ' | b',' | b';' | b'|') => return true,
            _ => start = end,
        }
    }
    false
}

/// A command line split into the program and its arguments: a quoted program, else up to the
/// first `.exe`, `.cmd`, `.bat` or `.com`, else up to the first space.
pub fn split_command(cmd: &str) -> (String, String) {
    let c = cmd.trim();
    if let Some(rest) = c.strip_prefix('"')
        && let Some(end) = rest.find('"')
    {
        return (rest[..end].to_string(), rest[end + 1..].trim().to_string());
    }
    let low = c.to_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".com"] {
        if let Some(i) = low.find(ext) {
            let end = i + ext.len();
            return (c[..end].to_string(), c[end..].trim().to_string());
        }
    }
    match c.split_once(' ') {
        Some((a, b)) => (a.to_string(), b.trim().to_string()),
        None => (c.to_string(), String::new()),
    }
}

/// The folder of the program a registry value starts (`"C:\x\app.exe",0`, `C:\x\unins.exe /S`).
/// `None` for Windows' own launchers (msiexec, rundll32, anything in System32 or SysWOW64): their
/// folder is not the program's.
pub fn folder_of_command(v: &str) -> Option<String> {
    folder_of_file(&split_command(v).0)
}

/// DisplayIcon can be an unquoted resource with spaces and embedded commas.
/// Truncating it at either could turn a publisher's folder into the removal target.
pub(crate) fn folder_of_icon(v: &str) -> Option<String> {
    let (path, _) = crate::icons::resource(v);
    let ext = path.rsplit_once('.')?.1;
    if !["ico", "dll", "exe", "png"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
    {
        return None;
    }
    folder_of_file(path)
}

fn folder_of_file(prog: &str) -> Option<String> {
    if prog.is_empty() || !prog.contains('\\') {
        return None;
    }
    let low = prog.to_lowercase();
    if low.ends_with("msiexec.exe")
        || low.ends_with("rundll32.exe")
        || low.contains("\\system32\\")
        || low.contains("\\syswow64\\")
    {
        return None;
    }
    let cut = prog.rfind('\\')?;
    let folder = prog[..cut].trim_end_matches('\\');
    (folder.len() >= 3).then(|| folder.to_string())
}

/// The last component of a Windows or native path.
pub fn last_name(p: &str) -> &str {
    p.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
}

/// The path as text, as the rest of the crate keeps it.
pub fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_is_on_a_separator_boundary() {
        for (child, parent, inside) in [
            (r"C:\Apps\Foo\x.exe", r"c:\apps\foo", true),
            (r"C:\Apps\Foo", r"C:\Apps\Foo\", true),
            (r"C:\Apps\Foo2\x.exe", r"c:\apps\foo", false),
            (r"C:\Apps", "", false),
            (r"C:\Apps", "C:", false),
            ("", r"C:\Apps", false),
            ("/tmp/a/b", "/tmp/a", true),
        ] {
            assert_eq!(is_inside(child, parent), inside, "{child} in {parent}");
        }
    }

    #[test]
    fn a_text_mentions_a_folder_only_as_a_whole_name() {
        for (text, dir, hit) in [
            (r#""C:\Apps\Foo\a.exe" /x"#, r"C:\Apps\Foo", true),
            (r"C:\Apps\Foobar\a.exe", r"C:\Apps\Foo", false),
            (
                r"v2.30|Action=Allow|App=C:\Apps\Foo|Name=x",
                r"C:\Apps\Foo",
                true,
            ),
            (r"C:\Apps\Foo", r"C:\Apps\Foo", true),
            (r"C:\Apps\Foo", "C:", false),
        ] {
            assert_eq!(mentions_dir(text, dir), hit, "{text} / {dir}");
        }
    }

    #[test]
    fn commands_split_into_program_and_arguments() {
        for (cmd, prog, args) in [
            (r#""C:\a b\u.exe" /S"#, r"C:\a b\u.exe", "/S"),
            (r"C:\a b\u.exe /S", r"C:\a b\u.exe", "/S"),
            ("MsiExec.exe /X{1}", "MsiExec.exe", "/X{1}"),
            ("tool --x", "tool", "--x"),
        ] {
            assert_eq!(
                split_command(cmd),
                (prog.to_string(), args.to_string()),
                "{cmd}"
            );
        }
    }

    #[test]
    fn the_folder_of_a_command_skips_windows_launchers() {
        assert_eq!(
            folder_of_command(r#""C:\x\app.exe",0"#).as_deref(),
            Some(r"C:\x")
        );
        assert_eq!(
            folder_of_command(r"C:\Program Files\Foo\unins000.exe /S").as_deref(),
            Some(r"C:\Program Files\Foo")
        );
        assert_eq!(folder_of_command("MsiExec.exe /X{1}"), None);
        assert_eq!(
            folder_of_command(r"C:\Windows\System32\rundll32.exe x.dll"),
            None
        );
        assert_eq!(folder_of_command("app.exe"), None);
        assert_eq!(
            folder_of_icon(r"C:\Apps\Acme\Draw, Edit\icon pack.dll,-3").as_deref(),
            Some(r"C:\Apps\Acme\Draw, Edit")
        );
    }

    #[test]
    fn last_name_takes_either_separator() {
        assert_eq!(last_name(r"C:\a\b\"), "b");
        assert_eq!(last_name("/tmp/x"), "x");
    }
}

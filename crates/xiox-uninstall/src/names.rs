//! The names a program is searched by: its display name, the same without version and bitness,
//! the name of its Uninstall key, the name of its folder, and its publisher's folder.
//!
//! A name matches a folder or a key only exactly (not by similarity), and generic names are never
//! used: a folder called `Microsoft`, `Temp` or `Programs` belongs to everybody.

/// Names never used to match and never removed as the last part of a key: Windows' own folders,
/// vendors whose folders many programs share, and the registry classes of the system.
pub const PROTECTED_NAMES: &[&str] = &[
    "classes",
    "clients",
    "intel",
    "imgburn",
    "caphyou",
    "wow6432node",
    "microsoft",
    "windows",
    "policies",
    "common files",
    "common",
    "shared",
    "shared files",
    "windowsapps",
    "package cache",
    "program files",
    "programs",
    "temp",
    "packages",
    "users",
    "default",
    "public",
    "desktop",
    "documents",
    "downloads",
    "startup",
    "appdata",
    "local",
    "roaming",
    "locallow",
    "programdata",
    "system32",
    "syswow64",
    "drivers",
    "fonts",
    "google",
    "mozilla",
    "nvidia",
    "amd",
    "realtek",
    "apple",
    "oracle",
    "java",
    "python",
    "directory",
    "drive",
    "lnkfile",
    "internetshortcut",
    "exefile",
    "dllfile",
    "ocxfile",
    "giffile",
    "icofile",
    "jpegfile",
    "paint.picture",
    "pngfile",
    "tifimage.document",
    "wmffile",
    "software",
    "system",
    "setup",
    "install",
    "installer",
    "update",
    "updater",
    "uninstall",
    "xiox",
];

/// A name that may be used to find a program's folders and keys: four characters at least, no
/// character a file name cannot have, not a protected name.
pub fn usable(n: &str) -> bool {
    let t = n.trim();
    t.chars().count() >= 4
        && !t.chars().any(|c| "\\/:*?\"<>|".contains(c))
        && !PROTECTED_NAMES.contains(&t.to_lowercase().as_str())
}

/// The protected name check alone (for the last part of a registry key).
pub fn protected(n: &str) -> bool {
    PROTECTED_NAMES.contains(&n.trim().to_lowercase().as_str())
}

/// The publisher's folder name: legal suffixes dropped (`Inc.`, `Co.,Ltd.`, `Software GmbH`), and
/// none at all for Microsoft (its folders are shared by too much) or a name that is too short.
pub fn publisher_folder(p: &str) -> Option<String> {
    let mut s = p.trim().to_string();
    if s.to_lowercase().contains("microsoft") {
        return None;
    }
    for suffix in ["Inc.", "Co.,Ltd.", "Software GmbH"] {
        if let Some(i) = s.to_lowercase().find(&suffix.to_lowercase()) {
            s.replace_range(i..i + suffix.len(), "");
        }
    }
    let s = s.trim().trim_end_matches(',').trim().to_string();
    (usable(&s) && !s.eq_ignore_ascii_case("windows")).then_some(s)
}

/// The display name without trailing versions and bitness: `7-Zip 23.01 (x64)` is `7-Zip`.
pub fn without_version(n: &str) -> String {
    let mut s = n.trim().to_string();
    while s.ends_with(')') {
        let Some(open) = s.rfind('(') else { break };
        let inner = s[open..].to_lowercase();
        let tag = inner.chars().any(|c| c.is_ascii_digit()) || inner.contains("bit");
        if open == 0 || !tag {
            break;
        }
        s.truncate(open);
        s = s.trim_end().to_string();
    }
    let mut words: Vec<&str> = s.split_whitespace().collect();
    while let Some(last) = words.last() {
        let l = last.trim_matches(['(', ')', '[', ']']).to_lowercase();
        let version = l.starts_with(|c: char| c.is_ascii_digit())
            || (l.starts_with('v') && l[1..].starts_with(|c: char| c.is_ascii_digit()));
        let arch = [
            "x64", "x86", "64-bit", "32-bit", "amd64", "arm64", "bit", "64", "32", "-", "–",
        ]
        .contains(&l.as_str());
        if (version || arch) && words.len() > 1 {
            words.pop();
        } else {
            break;
        }
    }
    words.join(" ")
}

/// The name of an Uninstall key as a program name: `Foo_is1` is `Foo`; a GUID is no name.
pub fn key_name(key: &str) -> Option<&str> {
    let k = key.trim_end_matches("_is1");
    (!k.starts_with('{')).then_some(k)
}

/// The names to search, in order and without repeats (case ignored), keeping only usable ones.
pub fn search_names<'a>(candidates: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for n in candidates {
        let t = n.trim();
        if usable(t) && !names.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            names.push(t.to_string());
        }
    }
    names
}

/// A path (a file, a folder, a key) belongs to a program by name: one of its components, or a
/// component's name without extension, is one of `names`.
pub fn path_names_any(path: &str, names: &[String]) -> bool {
    let names: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
    path.split(['\\', '/']).any(|c| {
        let c = c.to_lowercase();
        let stem = c.rsplit_once('.').map_or(c.as_str(), |(a, _)| a);
        names.iter().any(|n| *n == c || n == stem)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishers_lose_their_legal_suffix() {
        for (publisher, folder) in [
            ("Acme Software GmbH", Some("Acme")),
            ("Foo Co.,Ltd.", None),
            ("Microsoft Corporation", None),
            ("Windows", None),
            ("VideoLAN", Some("VideoLAN")),
            ("Mozilla", None),
            ("Igor Pavlov", Some("Igor Pavlov")),
        ] {
            assert_eq!(
                publisher_folder(publisher).as_deref(),
                folder,
                "{publisher}"
            );
        }
    }

    #[test]
    fn versions_and_bitness_are_dropped() {
        for (name, plain) in [
            ("7-Zip 23.01 (x64)", "7-Zip"),
            ("Notepad++ (64-bit x64)", "Notepad++"),
            ("VLC media player", "VLC media player"),
            ("Git version 2.45.1", "Git version"),
            ("Audacity 3.5.1 - x64", "Audacity"),
            ("Foo v2", "Foo"),
        ] {
            assert_eq!(without_version(name), plain, "{name}");
        }
    }

    #[test]
    fn generic_and_short_names_are_never_used() {
        assert!(!usable("Microsoft"));
        assert!(!usable("abc"));
        assert!(!usable("a/b c"));
        assert!(usable("Audacity"));
        assert_eq!(
            search_names([
                "VLC media player",
                "vlc media player",
                "VLC",
                "Temp",
                "VideoLAN"
            ]),
            ["VLC media player", "VideoLAN"]
        );
    }

    #[test]
    fn uninstall_key_names() {
        assert_eq!(key_name("Foo_is1"), Some("Foo"));
        assert_eq!(key_name("{1234-5678}"), None);
    }

    #[test]
    fn a_path_belongs_by_a_whole_component() {
        let names = vec!["Audacity".to_string()];
        assert!(path_names_any(
            r"C:\Users\a\AppData\Roaming\audacity\x.cfg",
            &names
        ));
        assert!(path_names_any(r"C:\x\Audacity.lnk", &names));
        assert!(!path_names_any(r"C:\x\AudacityPortable\y", &names));
    }
}

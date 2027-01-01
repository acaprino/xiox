use std::fs::{self, Metadata};
use std::io::{self, ErrorKind};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};

use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT};
use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};

pub(crate) fn ordinary(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

pub(super) fn file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| ordinary(&metadata) && metadata.is_file())
}

/// Check ancestors from the drive down so a junction is never used to open
/// the next component. Callers use symlink_metadata for children they enumerate.
pub(crate) fn local_metadata(path: &Path) -> Option<Metadata> {
    checked_metadata(path).ok()
}

pub(crate) fn checked_metadata(path: &Path) -> io::Result<Metadata> {
    checked_local_metadata(path, false)
}

/// Portable model files may live on a USB stick. Cleanup still requires a fixed drive.
pub(crate) fn checked_local_metadata(path: &Path, allow_removable: bool) -> io::Result<Metadata> {
    let refused = || io::Error::from(ErrorKind::InvalidInput);
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(refused());
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err(refused());
    };
    if components.next() != Some(Component::RootDir) {
        return Err(refused());
    }
    let drive = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: drive is a NUL-terminated drive root, alive for the call.
    let kind = unsafe { GetDriveTypeW(drive.as_ptr()) };
    if kind != DRIVE_FIXED && !(allow_removable && kind == DRIVE_REMOVABLE) {
        return Err(refused());
    }
    let mut current = PathBuf::from(prefix.as_os_str());
    current.push(r"\");
    let mut components = components.peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(refused());
        };
        if name
            .to_str()
            .is_none_or(|name| name.ends_with(['.', ' ']) || name.contains(':'))
        {
            return Err(refused());
        }
        current.push(name);
        let metadata = fs::symlink_metadata(&current)?;
        if !ordinary(&metadata) {
            return Err(refused());
        }
        if components.peek().is_none() {
            return Ok(metadata);
        }
        if !metadata.is_dir() {
            return Err(refused());
        }
    }
    fs::symlink_metadata(current)
}

/// Resolve existing local components, even when the tail of an install record
/// has disappeared. Refuse aliases that require following a junction.
pub(super) fn canonical_local_key(path: &Path) -> Option<String> {
    let path: PathBuf = xiox_model::normalize_path(path).components().collect();
    let mut existing = path.as_path();
    loop {
        match checked_metadata(existing) {
            Ok(_) => {
                let canonical = fs::canonicalize(existing).ok()?;
                let tail = path.strip_prefix(existing).ok()?;
                return Some(xiox_model::path_key(&canonical.join(tail)));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                // Missing components must still be unambiguous: Windows can
                // interpret a trailing dot, space or colon as another entry.
                let leaf = existing.file_name()?.to_str()?;
                if leaf.ends_with(['.', ' ']) || leaf.contains(':') || leaf.contains('~') {
                    return None;
                }
                existing = existing.parent()?;
            }
            Err(_) => return None,
        }
    }
}

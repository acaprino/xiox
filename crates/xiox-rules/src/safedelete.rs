//! Cancellazione di un solo file, collegamento o cartella vuota, con i
//! controlli rifatti sullo stesso handle con cui si cancella.
//!
//! Fra la raccolta e la pulizia il disco può cambiare: una cartella del
//! percorso può diventare una giunzione verso un'altra parte del disco.
//! `delete_checked` apre la voce senza seguirne il collegamento finale,
//! chiede a Windows il percorso vero dell'handle e cancella solo se coincide
//! con quello atteso; la cancellazione avviene sullo stesso handle, quindi non
//! c'è un intervallo in cui il percorso possa cambiare di nuovo.

use std::path::Path;

use crate::guard::Guard;
use crate::model::Env;

/// Cancella `path` (un file, un collegamento o una cartella **vuota**) e
/// restituisce i byte liberati (0 per cartelle e collegamenti).
///
/// Passi: rifiuta i percorsi protetti; apre `path` con
/// `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS` e accesso
/// `DELETE` (condivisione completa); verifica con `GetFinalPathNameByHandleW`
/// che il percorso finale sia uguale a `path` (nessun collegamento o
/// giunzione in un antenato) e non sia protetto; poi cancella attraverso lo
/// stesso handle (`FileDispositionInfoEx` con `DELETE | POSIX_SEMANTICS |
/// IGNORE_READONLY_ATTRIBUTE`, o il vecchio `FileDispositionInfo` dopo aver
/// tolto la sola lettura, sui file system che non lo conoscono). Un
/// collegamento o una giunzione si toglie come collegamento: la
/// destinazione non si tocca. Una cartella con qualcosa dentro non si
/// cancella (contratto di `Collected::dirs_to_remove`).
///
/// I file e i collegamenti passano da [`Guard::protected`], le cartelle (anche
/// le giunzioni) da [`Guard::protected_dir_removal`]. Costruisce un `Guard`
/// a ogni chiamata: per molte cancellazioni usare [`delete_checked_with`].
#[cfg(windows)]
pub fn delete_checked(path: &Path, env: &Env) -> Result<u64, String> {
    delete_checked_with(path, &Guard::new(env))
}

/// Come [`delete_checked`], con un `Guard` costruito una volta per pulizia.
#[cfg(windows)]
pub fn delete_checked_with(path: &Path, guard: &Guard) -> Result<u64, String> {
    win::delete_checked(path, guard, None, false, false)
}

/// Read the identity and size of an ordinary file for a cleanup preview.
#[cfg(windows)]
pub fn preview_regular_file(path: &Path, guard: &Guard) -> Result<(String, u64), String> {
    win::preview_regular_file(path, guard)
}

/// Directories change timestamps as their children are removed. Compare their stable identity.
#[cfg(windows)]
pub fn preview_directory(path: &Path, guard: &Guard) -> Result<(u64, [u8; 16]), String> {
    win::directory(path, guard, None)
}

/// The filesystem itself refuses a directory that is no longer empty.
#[cfg(windows)]
pub fn delete_previewed_directory(path: &Path, guard: &Guard, expected: (u64, [u8; 16])) -> Result<(), String> {
    win::directory(path, guard, Some(expected)).map(|_| ())
}

/// Verify the preview identity on the same handle used to delete the file.
#[cfg(windows)]
pub fn delete_previewed_file(path: &Path, guard: &Guard, expected: &str) -> Result<u64, String> {
    win::delete_checked(path, guard, Some(expected), false, false)
}

/// Delete a previewed file only when it can be opened without sharing writes or deletes.
#[cfg(windows)]
pub fn delete_idle_previewed_file(path: &Path, guard: &Guard, expected: &str) -> Result<u64, String> {
    delete_idle_with_retry(path, guard, expected, false)
}

/// A short wait can outlast an indexer's sharing lock. The caller stops waiting after
/// the first persistent failure in a batch. No attempt ever shares writes or deletes.
#[cfg(windows)]
pub fn delete_idle_with_retry(path: &Path, guard: &Guard, expected: &str, patient: bool) -> Result<u64, String> {
    win::delete_checked(path, guard, Some(expected), true, patient)
}

/// Deletes an ordinary file only if both its timestamps on the deleting handle
/// are at or before the cutoff. Recent files and links are skipped.
#[cfg(windows)]
pub fn delete_old_file(path: &Path, guard: &Guard, cutoff: std::time::SystemTime) -> Result<Option<u64>, String> {
    use std::time::{Duration, UNIX_EPOCH};

    // FILE_BASIC_INFO counts 100 ns units since 1601-01-01 UTC.
    let since_1601 = cutoff.duration_since(UNIX_EPOCH - Duration::from_secs(11_644_473_600))
        .map_err(|error| error.to_string())?;
    let ticks = i64::try_from(since_1601.as_nanos() / 100).map_err(|error| error.to_string())?;
    win::delete_old_file(path, guard, ticks)
}

/// Componenti confrontabili di un percorso assoluto con lettera di unità:
/// `/` come `\`, prefisso `\\?\` tolto, minuscolo, senza vuoti e `.`.
/// `None` se non è di quella forma o contiene `..` o un flusso (`:`).
fn comparable(path: &str) -> Option<Vec<String>> {
    let s = path.replace('/', "\\");
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let mut out: Vec<String> = Vec::new();
    for c in s.split('\\').filter(|c| !c.is_empty() && *c != ".") {
        if out.is_empty() {
            let b = c.as_bytes();
            if !(b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':') {
                return None;
            }
        } else if c == ".." || c.contains(':') {
            return None;
        }
        out.push(c.to_lowercase());
    }
    (out.len() >= 2).then_some(out)
}

/// I due percorsi indicano la stessa voce (stessi componenti).
fn same_path(expected: &str, actual: &str) -> bool {
    match (comparable(expected), comparable(actual)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// File e collegamenti: `protected`; cartelle tolte esse stesse:
/// `protected_dir_removal`.
fn prot(path: &Path, guard: &Guard, is_dir: bool) -> Option<&'static str> {
    if is_dir {
        guard.protected_dir_removal(path)
    } else {
        guard.protected(path)
    }
}

#[cfg(windows)]
mod win {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_DIR_NOT_EMPTY, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
        GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO,
        FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_ID_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FILE_WRITE_ATTRIBUTES, FileAttributeTagInfo, FileBasicInfo,
        FileDispositionInfo, FileDispositionInfoEx, FileIdInfo, FileStandardInfo,
        GetFileInformationByHandleEx, GetFinalPathNameByHandleW, OPEN_EXISTING,
        SetFileInformationByHandle, VOLUME_NAME_DOS,
    };

    use super::{prot, same_path};
    use crate::guard::Guard;

    /// Handle chiuso all'uscita.
    struct Handle(HANDLE);

    const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    const DELETE_ACCESS: u32 = DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES;

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: handle valido aperto da `CreateFileW`, chiuso una volta sola.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn try_open<T>(
        mut access: u32,
        patient: bool,
        mut attempt: impl FnMut(u32) -> std::io::Result<T>,
        mut wait: impl FnMut(u64),
    ) -> std::io::Result<T> {
        let mut delays = [20, 60].into_iter();
        loop {
            let error = match attempt(access) {
                Ok(handle) => return Ok(handle),
                Err(error) => error,
            };
            match error.raw_os_error().map(|code| code as u32) {
                // WRITE_ATTRIBUTES is only needed by the legacy read-only fallback.
                Some(ERROR_ACCESS_DENIED) if access == DELETE_ACCESS => access &= !FILE_WRITE_ATTRIBUTES,
                Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) if patient => {
                    let Some(delay) = delays.next() else { return Err(error) };
                    wait(delay);
                }
                _ => return Err(error),
            }
        }
    }

    fn checked_handle(
        path: &Path,
        guard: &Guard,
        access: u32,
        share: u32,
        patient: bool,
    ) -> Result<(Handle, TagInfo), String> {
        let shown = path.display();
        if let Some(why) = prot(path, guard, false) {
            return Err(format!("protected path: {shown} ({why})"));
        }
        let text = path.to_str().ok_or_else(|| format!("path has invalid Unicode: {shown}"))?;
        if super::comparable(text).is_none() {
            return Err(format!("path not absolute or not valid: {shown}"));
        }
        let handle = try_open(
            access,
            patient,
            |rights| open(path, rights, share),
            |ms| {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            },
        )
        .map_err(|e| format!("cannot open {shown}: {e}"))?;
        let tag = attribute_tag(&handle).map_err(|e| format!("attributes of {shown}: {e}"))?;
        let is_dir = tag.attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        let actual = final_path(&handle).map_err(|e| format!("real path of {shown}: {e}"))?;
        if !actual.to_str().is_some_and(|resolved| same_path(text, resolved)) {
            return Err(format!("link not followed: {shown} leads to {}", actual.display()));
        }
        if let Some(why) = prot(&actual, guard, is_dir) {
            return Err(format!("protected path: {shown} ({why})"));
        }
        Ok((handle, tag))
    }

    #[test]
    fn opening_retries_only_transient_locks_and_never_drops_delete_or_read_access() {
        for (errors, patient, waits, rights, success) in [
            (vec![ERROR_ACCESS_DENIED], true, vec![], DELETE | FILE_READ_ATTRIBUTES, true),
            (vec![ERROR_ACCESS_DENIED; 2], true, vec![], DELETE | FILE_READ_ATTRIBUTES, false),
            (vec![ERROR_SHARING_VIOLATION], true, vec![20], DELETE_ACCESS, true),
            (vec![ERROR_LOCK_VIOLATION; 3], true, vec![20, 60], DELETE_ACCESS, false),
            (vec![ERROR_SHARING_VIOLATION], false, vec![], DELETE_ACCESS, false),
            (vec![2], true, vec![], DELETE_ACCESS, false),
        ] {
            let mut errors = errors.into_iter();
            let mut last = 0;
            let mut slept = Vec::new();
            let result = try_open(
                DELETE_ACCESS,
                patient,
                |access| {
                    last = access;
                    match errors.next() {
                        Some(code) => Err(std::io::Error::from_raw_os_error(code as i32)),
                        None => Ok(()),
                    }
                },
                |ms| slept.push(ms),
            );
            assert_eq!((slept, last, result.is_ok()), (waits, rights, success));
        }
    }

    fn ordinary_file_key(path: &Path, handle: &Handle, tag: &TagInfo) -> Result<(String, u64), String> {
        const RECALL_ON_OPEN: u32 = 0x4_0000;
        const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
        let nonlocal = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE
            | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS;
        if tag.attributes & (FILE_ATTRIBUTE_DIRECTORY | nonlocal) != 0 {
            return Err(format!("not an ordinary file: {}", path.display()));
        }
        let read = || -> std::io::Result<(String, u64)> {
            let id: FILE_ID_INFO = info(handle, FileIdInfo)?;
            let basic: FILE_BASIC_INFO = info(handle, FileBasicInfo)?;
            let bytes = u64::try_from(standard_info(handle)?.end_of_file).unwrap_or_default();
            let file_id = u128::from_le_bytes(id.FileId.Identifier);
            let key = format!("{}:{file_id:032x}:{}:{}:{}:{bytes}", id.VolumeSerialNumber, basic.CreationTime, basic.LastWriteTime, basic.ChangeTime);
            Ok((key, bytes))
        };
        read().map_err(|e| format!("identity of {}: {e}", path.display()))
    }

    pub(super) fn directory(path: &Path, guard: &Guard, expected: Option<(u64, [u8; 16])>) -> Result<(u64, [u8; 16]), String> {
        let access = if expected.is_some() { DELETE_ACCESS } else { FILE_READ_ATTRIBUTES };
        let (handle, tag) = checked_handle(path, guard, access, SHARE_ALL, false)?;
        if tag.attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != FILE_ATTRIBUTE_DIRECTORY {
            return Err(format!("Not an ordinary directory: {}", path.display()));
        }
        let info: FILE_ID_INFO = info(&handle, FileIdInfo).map_err(|e| e.to_string())?;
        let key = (info.VolumeSerialNumber, info.FileId.Identifier);
        if let Some(expected) = expected {
            if key != expected {
                return Err(format!("Directory changed since Analyze: {}", path.display()));
            }
            finish_delete(path, &handle, &tag)?;
        }
        Ok(key)
    }

    pub(super) fn preview_regular_file(path: &Path, guard: &Guard) -> Result<(String, u64), String> {
        let (handle, tag) = checked_handle(path, guard, FILE_READ_ATTRIBUTES, SHARE_ALL, false)?;
        ordinary_file_key(path, &handle, &tag)
    }

    pub(super) fn delete_checked(path: &Path, guard: &Guard, expected: Option<&str>, idle: bool, patient: bool) -> Result<u64, String> {
        let shown = path.display();
        let share = if idle { FILE_SHARE_READ } else { SHARE_ALL };
        let (handle, tag) = checked_handle(path, guard, DELETE_ACCESS, share, patient)?;
        let size = if let Some(expected) = expected {
            let (key, bytes) = ordinary_file_key(path, &handle, &tag)?;
            if key != expected {
                return Err(format!("file changed since Analyze: {shown}"));
            }
            bytes
        } else if tag.attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            0
        } else {
            standard_info(&handle)
                .map(|i| u64::try_from(i.end_of_file).unwrap_or(0))
                .unwrap_or(0)
        };
        finish_delete(path, &handle, &tag)?;
        Ok(size)
    }

    pub(super) fn delete_old_file(path: &Path, guard: &Guard, cutoff: i64) -> Result<Option<u64>, String> {
        // Deny shared data writes and delete access while reading the
        // timestamps and scheduling disposal.
        let (handle, tag) = checked_handle(path, guard, DELETE_ACCESS, FILE_SHARE_READ, false)?;
        if tag.attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Ok(None);
        }
        let size = standard_info(&handle)
            .map(|info| u64::try_from(info.end_of_file).unwrap_or_default())
            .map_err(|error| format!("size of {}: {error}", path.display()))?;
        let basic: FILE_BASIC_INFO = info(&handle, FileBasicInfo)
            .map_err(|error| format!("timestamps of {}: {error}", path.display()))?;
        // NTFS can carry the creation date over to a replacement of the same
        // name. A recent ChangeTime also disqualifies it.
        if [basic.CreationTime, basic.LastWriteTime].into_iter().any(|time| time <= 0 || time > cutoff)
            || basic.ChangeTime > cutoff
        {
            return Ok(None);
        }
        finish_delete(path, &handle, &tag)?;
        Ok(Some(size))
    }

    fn finish_delete(path: &Path, handle: &Handle, tag: &TagInfo) -> Result<(), String> {
        let shown = path.display();
        dispose(handle, tag.attributes).map_err(|code| {
            if code == ERROR_DIR_NOT_EMPTY {
                format!("folder not empty: {shown}")
            } else {
                format!("cannot delete {shown}: {}", std::io::Error::from_raw_os_error(code as i32))
            }
        })
    }

    /// `\\?\` davanti per i percorsi lunghi (il percorso è già assoluto con unità).
    fn wide(path: &Path) -> Vec<u16> {
        let text = path.to_string_lossy().replace('/', "\\");
        let full = if text.starts_with(r"\\?\") {
            text
        } else {
            format!(r"\\?\{text}")
        };
        std::ffi::OsStr::new(&full).encode_wide().chain(Some(0)).collect()
    }

    fn open(path: &Path, access: u32, share: u32) -> std::io::Result<Handle> {
        let name = wide(path);
        // SAFETY: `name` è una stringa UTF-16 terminata da zero che vive per
        // tutta la chiamata; gli altri argomenti sono costanti o nulli.
        let h = unsafe {
            CreateFileW(
                name.as_ptr(),
                access,
                share,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Handle(h))
    }

    fn info<T: Default>(h: &Handle, class: i32) -> std::io::Result<T> {
        let mut out = T::default();
        // SAFETY: `out` è un `T` valido della dimensione passata; la classe
        // corrisponde al tipo (vedi chi chiama).
        let ok = unsafe {
            GetFileInformationByHandleEx(
                h.0,
                class,
                (&mut out as *mut T).cast(),
                std::mem::size_of::<T>() as u32,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(out)
    }

    fn attribute_tag(h: &Handle) -> std::io::Result<TagInfo> {
        info::<TagInfo>(h, FileAttributeTagInfo)
    }

    fn standard_info(h: &Handle) -> std::io::Result<StandardInfo> {
        info::<StandardInfo>(h, FileStandardInfo)
    }

    /// Stessa disposizione di `FILE_ATTRIBUTE_TAG_INFO` e `FILE_STANDARD_INFO`,
    /// con `Default` per `info`.
    #[repr(C)]
    #[derive(Default)]
    struct TagInfo {
        attributes: u32,
        tag: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct StandardInfo {
        allocation: i64,
        end_of_file: i64,
        links: u32,
        delete_pending: u8,
        directory: u8,
    }

    fn final_path(h: &Handle) -> std::io::Result<PathBuf> {
        let mut buf = vec![0u16; 1024];
        loop {
            // SAFETY: `buf` ha `buf.len()` elementi scrivibili.
            let n = unsafe {
                GetFinalPathNameByHandleW(
                    h.0,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
                )
            } as usize;
            if n == 0 {
                return Err(std::io::Error::last_os_error());
            }
            if n < buf.len() {
                return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])));
            }
            buf.resize(n + 1, 0);
        }
    }

    /// Cancella attraverso l'handle. `Err(codice Win32)`.
    fn dispose(h: &Handle, attributes: u32) -> Result<(), u32> {
        for flags in [
            FILE_DISPOSITION_FLAG_DELETE
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
            // File system senza la semantica POSIX (FAT, exFAT…).
            FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        ] {
            let info = FILE_DISPOSITION_INFO_EX { Flags: flags };
            // SAFETY: `info` è una `FILE_DISPOSITION_INFO_EX` valida per la classe.
            let ok = unsafe {
                SetFileInformationByHandle(
                    h.0,
                    FileDispositionInfoEx,
                    (&info as *const FILE_DISPOSITION_INFO_EX).cast(),
                    std::mem::size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
                )
            };
            if ok != 0 {
                return Ok(());
            }
            // SAFETY: nessun requisito.
            let code = unsafe { GetLastError() };
            if code == ERROR_DIR_NOT_EMPTY {
                return Err(code);
            }
        }
        // Vecchia via: si toglie la sola lettura, poi `DeleteFile = TRUE`.
        if attributes & FILE_ATTRIBUTE_READONLY != 0 {
            // 0 vorrebbe dire «non cambiare»: senza altri attributi, NORMAL.
            let rest = attributes & !FILE_ATTRIBUTE_READONLY;
            let basic = FILE_BASIC_INFO {
                FileAttributes: if rest == 0 { FILE_ATTRIBUTE_NORMAL } else { rest },
                ..Default::default()
            };
            // SAFETY: `basic` è una `FILE_BASIC_INFO` valida; i tempi a 0 non
            // si cambiano.
            unsafe {
                SetFileInformationByHandle(
                    h.0,
                    FileBasicInfo,
                    (&basic as *const FILE_BASIC_INFO).cast(),
                    std::mem::size_of::<FILE_BASIC_INFO>() as u32,
                )
            };
        }
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: `info` è una `FILE_DISPOSITION_INFO` valida per la classe.
        let ok = unsafe {
            SetFileInformationByHandle(
                h.0,
                FileDispositionInfo,
                (&info as *const FILE_DISPOSITION_INFO).cast(),
                std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        if ok != 0 {
            Ok(())
        } else {
            // SAFETY: nessun requisito.
            Err(unsafe { GetLastError() })
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn env() -> Env {
        Env::default()
    }

    fn junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    #[test]
    fn normal_file_is_deleted_and_its_size_returned() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("a.tmp");
        fs::write(&f, "12345").unwrap();
        assert_eq!(delete_checked(&f, &env()), Ok(5));
        assert!(!f.exists());
        // Ciò che non c'è più è un errore, non un panico.
        assert!(delete_checked(&f, &env()).is_err());
    }

    #[test]
    fn old_file_cleanup_rechecks_the_current_file_and_rejects_directories() {
        use std::time::{Duration, SystemTime};

        let temp = tempfile::tempdir().unwrap();
        let root = xiox_model::normalize_path(&temp.path().canonicalize().unwrap());
        let guard = Guard::new(&env());
        let path = root.join("cache.tmp");
        let previous = root.join("old-cache.tmp");
        fs::write(&path, "old").unwrap();
        let cutoff = SystemTime::now() + Duration::from_secs(60);
        fs::rename(&path, &previous).unwrap();
        let replacement = fs::File::create(&path).unwrap();
        replacement.set_modified(cutoff + Duration::from_secs(60)).unwrap();
        drop(replacement);
        let dir = root.join("directory");
        fs::create_dir(&dir).unwrap();

        assert_eq!(delete_old_file(&path, &guard, cutoff), Ok(None));
        assert_eq!(delete_old_file(&dir, &guard, cutoff), Ok(None));
        assert_eq!(delete_old_file(&previous, &guard, cutoff), Ok(Some(3)));
        assert!(path.is_file() && dir.is_dir() && !previous.exists());
    }

    #[test]
    fn read_only_file_is_deleted() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("ro.tmp");
        fs::write(&f, "123").unwrap();
        let mut perm = fs::metadata(&f).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&f, perm).unwrap();
        assert_eq!(delete_checked(&f, &env()), Ok(3));
        assert!(!f.exists());
    }

    #[test]
    fn parent_swapped_for_a_junction_is_refused_and_the_target_kept() {
        let t = tempfile::tempdir().unwrap();
        let other = t.path().join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("x.txt"), "precious").unwrap();
        // Raccolto come `cache\x.txt`; poi `cache` diventa una giunzione.
        let parent = t.path().join("cache");
        if !junction(&parent, &other) {
            println!("SKIP: mklink /J failed");
            return;
        }
        let expected: PathBuf = parent.join("x.txt");
        let err = delete_checked(&expected, &env()).unwrap_err();
        assert!(err.starts_with("link not followed: "), "{err}");
        assert_eq!(fs::read_to_string(other.join("x.txt")).unwrap(), "precious");
    }

    #[test]
    fn protected_path_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("auth.json");
        fs::write(&f, "secret").unwrap();
        let err = delete_checked(&f, &env()).unwrap_err();
        assert!(err.starts_with("protected path: "), "{err}");
        assert!(f.exists());
        let err = delete_checked(Path::new(r"\\host\share\x.tmp"), &env()).unwrap_err();
        assert!(err.starts_with("protected path: "), "{err}");
    }

    #[test]
    fn only_empty_directories_are_deleted() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("d");
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("sub").join("f.txt"), "1").unwrap();
        let err = delete_checked(&d.join("sub"), &env()).unwrap_err();
        assert!(err.starts_with("folder not empty: "), "{err}");
        assert!(d.join("sub").join("f.txt").exists());
        fs::remove_file(d.join("sub").join("f.txt")).unwrap();
        assert_eq!(delete_checked(&d.join("sub"), &env()), Ok(0));
        assert!(!d.join("sub").exists());
    }

    #[test]
    fn junction_itself_is_removed_and_its_target_kept() {
        let t = tempfile::tempdir().unwrap();
        let target = t.path().join("target");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("keep.txt"), "keep").unwrap();
        let link = t.path().join("link");
        if !junction(&link, &target) {
            println!("SKIP: mklink /J failed");
            return;
        }
        assert_eq!(delete_checked(&link, &env()), Ok(0));
        assert!(std::fs::symlink_metadata(&link).is_err(), "the junction is still there");
        assert_eq!(fs::read_to_string(target.join("keep.txt")).unwrap(), "keep");
    }

    #[test]
    fn path_comparison_ignores_case_prefix_and_separators() {
        assert!(same_path(r"C:\Users\A\x.tmp", r"\\?\c:\users\a\X.TMP"));
        assert!(same_path("C:/Users/a/x", r"C:\Users\a\x\"));
        assert!(!same_path(r"C:\Users\a\cache\x", r"\\?\C:\Users\a\other\x"));
        assert!(!same_path(r"C:\a\x", r"\\?\UNC\host\share\x"));
        assert!(!same_path(r"C:\a\..\b", r"C:\b"));
        assert!(!same_path(r"C:\a\x:stream", r"C:\a\x"));
    }
}

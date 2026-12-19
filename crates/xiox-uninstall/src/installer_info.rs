//! Use the local executable's version resource for installers with a product-only filename.
//! Do not launch the file, read command lines or record process paths.

use crate::system::Proc;
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

pub fn installer(p: &Proc) -> bool {
    let mut path = [0u16; 1024];
    let mut len = (path.len() - 1) as u32;
    // SAFETY: the handle is closed once. The last code unit is reserved for NUL.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, p.pid);
        if handle.is_null() {
            return false;
        }
        let ok = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 || len < 4 || path[1] != b':' as u16 {
            return false;
        }
        if GetDriveTypeW([path[0], path[1], path[2], 0].as_ptr()) != 3 {
            return false;
        }
    }
    let file = String::from_utf16_lossy(&path[..len as usize]).to_lowercase();
    if file.contains(r"\windows\system32\") || file.contains(r"\windows\syswow64\") {
        return false;
    }
    // SAFETY: fully qualified local file, bounded version block with DWORD alignment.
    let data = unsafe {
        let bytes = GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut());
        if bytes == 0 || bytes > 1024 * 1024 {
            return false;
        }
        let mut block = vec![0u32; bytes.div_ceil(4) as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, bytes, block.as_mut_ptr().cast()) == 0 {
            return false;
        }
        block
    };
    let Some(locale) = query(&data, r"\VarFileInfo\Translation", true) else {
        return false;
    };
    let [language, codepage, ..] = locale else {
        return false;
    };
    let fields = ["FileDescription", "OriginalFilename", "ProductName"];
    let mut matched = false;
    for field in fields {
        let key = format!(r"\StringFileInfo\{language:04x}{codepage:04x}\{field}");
        if let Some(value) = query(&data, &key, false) {
            let name = String::from_utf16_lossy(value)
                .trim_end_matches('\0')
                .to_lowercase();
            if name.contains("uninstall") || name.starts_with("unins") {
                return false;
            }
            matched |= name.contains("setup")
                || name.contains("installer")
                || name.contains("bootstrapper")
                || name == "install.exe";
        }
    }
    matched
}

fn query<'a>(data: &'a [u32], key: &str, binary: bool) -> Option<&'a [u16]> {
    let key: Vec<u16> = key.encode_utf16().chain([0]).collect();
    let mut ptr = std::ptr::null_mut();
    let mut len = 0;
    // SAFETY: VerQueryValue returns a view into the version block. Check bounds and
    // alignment before borrowing. Translation length is bytes, text length is UTF-16 units.
    unsafe {
        if VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut ptr, &mut len) == 0 {
            return None;
        }
        let count = if binary { len / 2 } else { len } as usize;
        let offset = (ptr as usize).checked_sub(data.as_ptr() as usize)?;
        if !offset.is_multiple_of(2)
            || offset.checked_add(count.checked_mul(2)?)? > std::mem::size_of_val(data)
        {
            return None;
        }
        Some(std::slice::from_raw_parts(
            data.as_ptr().cast::<u16>().add(offset / 2),
            count,
        ))
    }
}

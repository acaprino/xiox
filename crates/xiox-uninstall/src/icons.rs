//! Small, local previews for Programs. Only PNG data reaches the WebView.
//! The listing worker does the extraction once, never on a search or a redraw.

use crate::Program;

#[cfg(not(windows))]
pub fn image(_: &Program) -> Option<String> {
    None
}

pub(crate) fn resource(icon: &str) -> (&str, i32) {
    let raw = icon.trim().trim_start_matches('@');
    let (path, index) = raw
        .rsplit_once(',')
        .and_then(|(path, index)| index.trim().parse::<i32>().ok().map(|n| (path, n)))
        .unwrap_or((raw, 0));
    (path.trim().trim_matches('"'), index)
}

#[cfg(any(test, windows))]
fn logo_rank(file: &str) -> Option<usize> {
    let name = file.to_ascii_lowercase();
    let stem = name.strip_suffix(".png")?;
    let base = stem.split('.').next()?;
    let kind = [
        "square44x44logo",
        "appicon",
        "logo",
        "storelogo",
        "square150x150logo",
    ]
    .iter()
    .position(|k| *k == base)?;
    let size = if stem.contains("targetsize-32") || stem.contains("targetsize-48") {
        0
    } else if stem.contains("scale-100") || stem == base {
        1
    } else {
        2
    };
    Some(kind * 3 + size)
}

#[cfg(windows)]
pub fn image(p: &Program) -> Option<String> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let bytes = win::read(p)?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::{Source, clean::is_link};
    use std::path::{Path, PathBuf};
    use std::ptr::null_mut;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const SIDE: i32 = 32;
    const LENGTH: usize = (SIDE * SIDE * 4) as usize;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn local(value: &str) -> Option<PathBuf> {
        if value.is_empty() || value.contains('\0') {
            return None;
        }
        let mut buffer = vec![0u16; 32768];
        // SAFETY: NUL-terminated input and writable buffer with the supplied capacity.
        let len = unsafe {
            ExpandEnvironmentStringsW(
                wide(value).as_ptr(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
            )
        } as usize;
        if !(4..=buffer.len()).contains(&len)
            || buffer[1] != b':' as u16
            || buffer[2] != b'\\' as u16
        {
            return None;
        }
        // SAFETY: only a local, fixed drive is accepted. No UNC or mapped network icons.
        if unsafe { GetDriveTypeW([buffer[0], buffer[1], buffer[2], 0].as_ptr()) } != 3 {
            return None;
        }
        let p = PathBuf::from(String::from_utf16(&buffer[..len - 1]).ok()?);
        if p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return None;
        }
        if p.ancestors()
            .any(|a| std::fs::symlink_metadata(a).is_ok_and(|m| is_link(&m)))
        {
            return None;
        }
        Some(p)
    }

    pub(super) fn read(p: &Program) -> Option<Vec<u8>> {
        match &p.source {
            Source::Store { .. } => {
                let root = local(&p.location)?;
                let mut candidates = Vec::new();
                for sub in ["Assets", "Images", ""] {
                    let dir = root.join(sub);
                    if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir() && !is_link(&m)) {
                        continue;
                    }
                    let Ok(entries) = std::fs::read_dir(dir) else {
                        continue;
                    };
                    for e in entries.flatten().take(512) {
                        if let Some(rank) = logo_rank(&e.file_name().to_string_lossy()) {
                            candidates.push((rank, e.path()));
                        }
                    }
                }
                candidates.sort();
                candidates.iter().find_map(|(_, path)| read_png(path))
            }
            Source::Desktop { display_icon, .. } => {
                let (path, index) = resource(display_icon);
                if let Some(bytes) = local(path).and_then(|path| extract(&path, index)) {
                    return Some(bytes);
                }
                let folder = local(&p.folder()?)?;
                for name in p.search_names() {
                    for ext in ["exe", "ico"] {
                        if let Some(bytes) = extract(&folder.join(format!("{name}.{ext}")), 0) {
                            return Some(bytes);
                        }
                    }
                }
                None
            }
        }
    }

    fn read_png(path: &Path) -> Option<Vec<u8>> {
        let md = std::fs::symlink_metadata(path).ok()?;
        if !md.is_file() || is_link(&md) || md.len() > 64 * 1024 {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        let reader = png::Decoder::new(std::io::Cursor::new(&bytes))
            .read_info()
            .ok()?;
        let info = reader.info();
        (info.width <= 256 && info.height <= 256 && info.animation_control.is_none())
            .then_some(bytes)
    }

    fn extract(path: &Path, index: i32) -> Option<Vec<u8>> {
        let md = std::fs::symlink_metadata(path).ok()?;
        if !md.is_file() || is_link(&md) {
            return None;
        }
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" => return read_png(path),
            "exe" | "ico" | "dll" => {}
            _ => return None,
        }
        let mut icon = null_mut();
        let mut pixels = [0u8; LENGTH];
        // SAFETY: request one icon without running the executable. Every acquired
        // handle is released here. No pointer to the DIB survives DeleteObject.
        unsafe {
            if PrivateExtractIconsW(
                wide(path.to_str()?).as_ptr(),
                index,
                SIDE,
                SIDE,
                &mut icon,
                null_mut(),
                1,
                0,
            ) != 1
                || icon.is_null()
            {
                return None;
            }
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                DestroyIcon(icon);
                return None;
            }
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = SIDE;
            info.bmiHeader.biHeight = -SIDE;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits = null_mut();
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let mut drawn = false;
            if !bmp.is_null() {
                let old = SelectObject(dc, bmp);
                if !old.is_null() && !bits.is_null() {
                    // Black and white renders recover the mask of legacy icons too.
                    let draw = |bg: u8, data: &mut [u8]| {
                        bits.cast::<u8>().write_bytes(bg, LENGTH);
                        if DrawIconEx(dc, 0, 0, icon, SIDE, SIDE, 0, null_mut(), DI_NORMAL) == 0 {
                            return false;
                        }
                        GdiFlush();
                        data.copy_from_slice(std::slice::from_raw_parts(bits.cast::<u8>(), LENGTH));
                        true
                    };
                    let mut white = [0u8; LENGTH];
                    drawn = draw(0, &mut pixels) && draw(255, &mut white);
                    for (px, w) in pixels
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(white.as_chunks::<4>().0)
                    {
                        let alpha = 255 - w[0].saturating_sub(px[0]);
                        px.swap(0, 2);
                        px[3] = alpha;
                        for c in &mut px[..3] {
                            *c = (u16::from(*c) * 255 / u16::from(alpha.max(1))).min(255) as u8;
                        }
                    }
                    SelectObject(dc, old);
                }
                DeleteObject(bmp);
            }
            DeleteDC(dc);
            DestroyIcon(icon);
            if !drawn {
                return None;
            }
        }
        if pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            return None;
        }
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, SIDE as u32, SIDE as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .ok()?
            .write_image_data(&pixels)
            .ok()?;
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn icon_paths_keep_commas_and_signed_resource_ids() {
        assert_eq!(
            resource(r#""C:\A, B\App.exe", -42"#),
            (r"C:\A, B\App.exe", -42)
        );
        assert_eq!(
            resource(r"%LOCALAPPDATA%\Sample.ico"),
            (r"%LOCALAPPDATA%\Sample.ico", 0)
        );
        assert!(logo_rank("Square44x44Logo.targetsize-32.png") < logo_rank("StoreLogo.png"));
        assert_eq!(logo_rank("SplashScreen.png"), None);
    }
}

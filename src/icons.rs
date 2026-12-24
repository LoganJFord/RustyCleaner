//! Programs' icons for the list: the file Windows recorded as DisplayIcon, else the program's main exe. Read on a
//! worker thread into plain pixels; the window turns them into Direct2D bitmaps when it draws.

use crate::matching::compact;
use crate::model::App;
use std::collections::HashMap;
use std::path::Path;

/// 32-bit BGRA, premultiplied, top-down.
#[derive(Clone, Debug)]
pub struct Icon {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

/// `"C:\A\x.exe",0` or `C:\A\x.exe,-12` → the file and the icon's index. Pure.
pub fn parse_icon_ref(s: &str) -> Option<(String, i32)> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (path, index) = if let Some(rest) = s.strip_prefix('"') {
        let (p, after) = rest.split_once('"').unwrap_or((rest, ""));
        (p.to_string(), after.trim_start_matches(',').trim().parse().unwrap_or(0))
    } else {
        match s.rsplit_once(',') {
            Some((p, i)) if i.trim().parse::<i32>().is_ok() => (p.trim().to_string(), i.trim().parse().unwrap_or(0)),
            _ => (s.to_string(), 0),
        }
    };
    (!path.is_empty()).then_some((path, index))
}

/// The exe in a folder that best stands for the program: its name, else the biggest. Pure given the listing.
pub fn pick_exe(app_name: &str, exes: &[(String, u64)]) -> Option<String> {
    let name = compact(app_name);
    let by_name = exes.iter().find(|(file, _)| {
        let c = compact(file.rsplit_once('.').map_or(file.as_str(), |(stem, _)| stem));
        c.len() >= 3 && (name.contains(&c) || c.contains(&name))
    });
    by_name.or_else(|| exes.iter().max_by_key(|(_, size)| *size)).map(|(s, _)| s.clone())
}

#[cfg(windows)]
pub use windows_impl::load_all;

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::Shell::SHDefExtractIconW;
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// Where a program's icon comes from: the DisplayIcon file if it exists, else an exe in its folder.
    fn source(app: &App) -> Option<(String, i32)> {
        if let Some((path, index)) = parse_icon_ref(&app.display_icon) {
            let path = crate::win::expand(&path);
            if Path::new(&path).is_file() {
                return Some((path, index));
            }
        }
        let dir = app.install_dir.as_deref()?;
        let exes: Vec<(String, u64)> = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let is_exe = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe"));
                let size = e.metadata().ok()?.len();
                is_exe.then(|| p.file_name()?.to_str().map(|n| (n.to_string(), size)))?
            })
            .collect();
        let exe = pick_exe(&app.name, &exes)?;
        Some((format!("{}\\{exe}", dir.trim_end_matches('\\')), 0))
    }

    /// The icon as pixels, `size` wide and high. `None` if the file has none.
    fn extract(path: &str, index: i32, size: u32) -> Option<Icon> {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let mut hicon = HICON::default();
        unsafe {
            // (the low word asks for the large icon's size; S_FALSE means the file has no icon)
            let hr = SHDefExtractIconW(PCWSTR(wide.as_ptr()), index, 0, Some(&mut hicon), None, size);
            if hr.is_err() || hicon.is_invalid() {
                return None;
            }
            let icon = pixels(hicon);
            let _ = DestroyIcon(hicon);
            icon
        }
    }

    unsafe fn pixels(hicon: HICON) -> Option<Icon> {
        let mut info = ICONINFO::default();
        GetIconInfo(hicon, &mut info).ok()?;
        let dc = GetDC(None);
        let read = |bitmap: HBITMAP| -> Option<(u32, u32, Vec<u8>)> {
            let mut bm = BITMAP::default();
            if GetObjectW(bitmap.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) == 0 {
                return None;
            }
            let (w, h) = (bm.bmWidth as u32, bm.bmHeight as u32);
            let mut bi = BITMAPINFO::default();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w as i32;
            bi.bmiHeader.biHeight = -(h as i32); // top-down
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB.0;
            let mut data = vec![0u8; (w * h * 4) as usize];
            let lines = GetDIBits(dc, bitmap, 0, h, Some(data.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
            (lines > 0).then_some((w, h, data))
        };
        let color = read(info.hbmColor);
        let mask = read(info.hbmMask);
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
        ReleaseDC(None, dc);
        let (w, h, mut bgra) = color?;
        if bgra.as_chunks::<4>().0.iter().all(|px| px[3] == 0) {
            // No alpha channel: the mask says what is transparent (a white mask pixel).
            if let Some((mw, mh, m)) = mask {
                if mw == w && mh >= h {
                    for (px, mp) in bgra.as_chunks_mut::<4>().0.iter_mut().zip(m.as_chunks::<4>().0) {
                        px[3] = if mp[0] == 0 { 255 } else { 0 };
                    }
                }
            } else {
                for px in bgra.as_chunks_mut::<4>().0.iter_mut() {
                    px[3] = 255;
                }
            }
        }
        for px in bgra.as_chunks_mut::<4>().0.iter_mut() {
            let a = px[3] as u32;
            for c in &mut px[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
        Some(Icon { w, h, bgra })
    }

    /// The icons of these programs, by uninstall key. Programs without one are left out.
    pub fn load_all(apps: &[App], size: u32) -> HashMap<String, Icon> {
        let mut out = HashMap::new();
        let mut cache: HashMap<(String, i32), Option<Icon>> = HashMap::new();
        for app in apps {
            let Some((path, index)) = source(app) else { continue };
            let key = (path.to_lowercase(), index);
            let icon = cache.entry(key).or_insert_with(|| extract(&path, index, size)).clone();
            if let Some(icon) = icon {
                out.insert(app.registry_key.clone(), icon);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_references_are_read() {
        assert_eq!(parse_icon_ref("\"C:\\A B\\x.exe\",0"), Some(("C:\\A B\\x.exe".into(), 0)));
        assert_eq!(parse_icon_ref("C:\\A\\x.exe,-12"), Some(("C:\\A\\x.exe".into(), -12)));
        assert_eq!(parse_icon_ref("C:\\A\\x.ico"), Some(("C:\\A\\x.ico".into(), 0)));
        assert_eq!(parse_icon_ref(""), None);
    }

    #[test]
    fn the_programs_own_exe_is_picked() {
        let exes = vec![("unins000.exe".to_string(), 3_000_000), ("Foo Editor.exe".to_string(), 900_000)];
        assert_eq!(pick_exe("Foo Editor 2.1", &exes).as_deref(), Some("Foo Editor.exe"));
        assert_eq!(pick_exe("Bar", &exes).as_deref(), Some("unins000.exe"));
    }
}

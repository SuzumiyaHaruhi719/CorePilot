//! Per-executable icon extraction for the Task-Manager process view.
//!
//! Windows Task Manager shows each process's real shell icon. We replicate that
//! by pulling the shell icon for an executable via `SHGetFileInfoW`,
//! rasterizing it into a 32-bit top-down DIB with `DrawIconEx`, converting the
//! GDI BGRA pixels to RGBA, and serving raw 32×32 RGBA pixels for GPUI.
//!
//! Icons are stable for the lifetime of a binary, so every distinct exe path is
//! resolved once and cached (the extraction touches the shell + GDI and is
//! comparatively expensive). Only successes are cached: a failure is usually
//! transient, and caching it pinned the letter placeholder for the session.

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, DrawIconEx, DI_NORMAL, HICON};

/// Rasterized at 32 px and shown at 16 CSS px: crisp on 150–200 % displays,
/// where a 16 px bitmap would be upscaled and blurry.
const ICON_SIZE: i32 = 32;

/// Concurrent `SHGetFileInfoW` calls fail (measured: 1 of 32 parallel calls got
/// an icon), and a fresh process list requests every icon at once. Serialize.
static SHELL_LOCK: Mutex<()> = Mutex::new(());

/// Raw extracted icon pixels: `(width, height, rgba8_bytes)`.
pub type RgbaIcon = (u32, u32, Vec<u8>);

/// Cache of exe-path → raw 32×32 RGBA pixels for GPUI native rendering
/// (skips PNG encoding + Base64 overhead). Bounded to 512 entries and cleared
/// on close-to-tray via [`clear_cache`] / [`clear_rgba_cache`]. Only successes
/// are cached.
static RGBA_CACHE: Lazy<Mutex<HashMap<String, RgbaIcon>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// Drop cached raw RGBA icon entries (called when the GPUI window closes to
/// tray to keep background working set minimal).
pub fn clear_rgba_cache() {
    RGBA_CACHE.lock().clear();
}

/// Alias for [`clear_rgba_cache`] — clears all in-memory process icon caches on
/// close-to-tray.
pub fn clear_cache() {
    clear_rgba_cache();
}

/// Fast raw 32×32 RGBA pixel extraction for GPUI native images — skips PNG
/// encoding and Base64 overhead completely. Cached up to 512 entries (successes
/// only).
pub fn process_icon_rgba(exe_path: &str) -> Option<(u32, u32, Vec<u8>)> {
    if exe_path.trim().is_empty() {
        return None;
    }
    if let Some(cached) = RGBA_CACHE.lock().get(exe_path) {
        return Some(cached.clone());
    }
    let result = extract_icon_rgba(Path::new(exe_path))
        .map(|rgba| (ICON_SIZE as u32, ICON_SIZE as u32, rgba));
    if let Some(ref icon) = result {
        let mut cache = RGBA_CACHE.lock();
        if cache.len() >= 512 {
            cache.clear();
        }
        cache.insert(exe_path.to_string(), icon.clone());
    }
    result
}

/// Fetch the 32×32 shell icon for `path` as raw RGBA8 bytes. Initializes COM on
/// the calling thread and serializes shell calls via [`SHELL_LOCK`].
fn extract_icon_rgba(path: &Path) -> Option<Vec<u8>> {
    // SHGetFileInfoW requires COM on the calling thread. S_OK/S_FALSE must be
    // balanced; RPC_E_CHANGED_MODE means COM is already up (works too).
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let rgba = {
        let _serial = SHELL_LOCK.lock();
        let hicon = shell_icon(path);
        match hicon {
            Some(h) => {
                let px = rasterize_icon(h);
                unsafe {
                    let _ = DestroyIcon(h);
                }
                px
            }
            None => None,
        }
    };
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    rgba
}

/// Resolve the `ICON_SIZE` `HICON` for an executable path via the shell.
/// Uses `SHGFI_USEFILEATTRIBUTES` only when the path does not exist on disk so
/// real executables yield their own embedded icon while missing/virtual paths
/// still fall back to the generic executable glyph.
fn shell_icon(path: &Path) -> Option<HICON> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let flags = if path.exists() {
        SHGFI_ICON | SHGFI_LARGEICON
    } else {
        SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES
    };
    unsafe {
        let mut info = SHFILEINFOW::default();
        let ret = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if ret == 0 || info.hIcon.is_invalid() {
            return None;
        }
        Some(info.hIcon)
    }
}

/// Draw `hicon` into a freshly created 32bpp top-down DIB and return its pixels
/// converted from GDI BGRA to RGBA (`ICON_SIZE²` × 4 bytes). `None` on any GDI
/// failure. All GDI objects are released before returning.
fn rasterize_icon(hicon: HICON) -> Option<Vec<u8>> {
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(Some(screen));
        ReleaseDC(None, screen);
        if mem_dc.is_invalid() {
            return None;
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: ICON_SIZE,
                biHeight: -ICON_SIZE,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = match CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(h) if !h.is_invalid() && !bits.is_null() => h,
            _ => {
                let _ = DeleteDC(mem_dc);
                return None;
            }
        };

        let old = SelectObject(mem_dc, HGDIOBJ(dib.0));
        let drawn = DrawIconEx(
            mem_dc, 0, 0, hicon, ICON_SIZE, ICON_SIZE, 0, None, DI_NORMAL,
        )
        .is_ok();

        let rgba = if drawn {
            Some(bgra_bits_to_rgba(bits))
        } else {
            None
        };

        SelectObject(mem_dc, old);
        let _ = DeleteObject(HGDIOBJ(dib.0));
        let _ = DeleteDC(mem_dc);
        rgba
    }
}

/// Copy `ICON_SIZE²` BGRA pixels out of a DIB section and swap to RGBA.
unsafe fn bgra_bits_to_rgba(bits: *const c_void) -> Vec<u8> {
    let count = (ICON_SIZE * ICON_SIZE) as usize;
    let src = std::slice::from_raw_parts(bits as *const u8, count * 4);
    let mut out = vec![0u8; count * 4];
    for i in 0..count {
        let s = i * 4;
        out[s] = src[s + 2]; // R ← B
        out[s + 1] = src[s + 1]; // G
        out[s + 2] = src[s]; // B ← R
        out[s + 3] = src[s + 3]; // A
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real exe must yield its own icon, not None and not the generic exe glyph
    /// the shell returns for a path it never opened.
    #[test]
    fn real_exe_gets_its_own_icon() {
        let generic = process_icon_rgba(r"C:\__corepilot_nope__\x.exe");
        for p in [
            r"C:\Windows\explorer.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Windows\System32\taskmgr.exe",
        ] {
            if !Path::new(p).exists() {
                continue;
            }
            let got = process_icon_rgba(p);
            assert!(got.is_some(), "{p}: no icon");
            assert_ne!(got, generic, "{p}: generic exe icon");
        }
    }

    /// The process list asks for every icon at once.
    #[test]
    fn concurrent_requests_all_get_icons() {
        let paths = [
            r"C:\Windows\explorer.exe",
            r"C:\Windows\regedit.exe",
            r"C:\Windows\System32\notepad.exe",
            r"C:\Windows\System32\taskmgr.exe",
        ];
        let handles: Vec<_> = (0..32)
            .map(|i| {
                let p = paths[i % paths.len()];
                std::thread::spawn(move || extract_icon_rgba(Path::new(p)).is_some())
            })
            .collect();
        let ok = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|&b| b)
            .count();
        assert_eq!(ok, 32);
    }
}

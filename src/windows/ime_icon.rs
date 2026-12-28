//! Compare the small icon supplied by the IME. No desktop or window DC.
use std::{
    hash::{DefaultHasher, Hasher},
    mem::size_of,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, SelectObject,
    },
    UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HICON},
};

const SIDE: i32 = 24;
const COUNT: usize = (SIDE * SIDE) as usize;

/// SAFETY: the caller owns a live HICON until this call returns.
pub(super) unsafe fn fingerprint(icon: HICON) -> Option<u64> {
    if icon.is_null() {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIDE,
            biHeight: -SIDE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: all GDI objects belong to this thread. Every exit below
    // creation of the section goes through cleanup, including failed draws.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bitmap);
        let result = if old.is_null() || old as isize == -1 {
            None
        } else {
            let render = || {
                if bits.is_null() {
                    return None;
                }
                // A monochrome glyph can disappear on one background. Do
                // not compare the handle or the undefined high byte of RGB.
                let mut hash = DefaultHasher::new();
                let mut visible = false;
                for background in [0u8, 255] {
                    bits.cast::<u8>().write_bytes(background, COUNT * 4);
                    let drawn = DrawIconEx(dc, 0, 0, icon, SIDE, SIDE, 0, null_mut(), DI_NORMAL);
                    if GdiFlush() == 0 || drawn == 0 {
                        return None;
                    }
                    // 32bpp rows have exactly SIDE DWORDs, no padding.
                    let pixels = std::slice::from_raw_parts(bits.cast::<u32>(), COUNT);
                    for pixel in pixels {
                        let rgb = pixel & 0x00ff_ffff;
                        visible |= rgb != (pixels[0] & 0x00ff_ffff);
                        hash.write_u32(rgb);
                    }
                }
                visible.then(|| hash.finish())
            };
            let value = render();
            SelectObject(dc, old);
            value
        };
        DeleteDC(dc);
        DeleteObject(bitmap);
        result
    }
}

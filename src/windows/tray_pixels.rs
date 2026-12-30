//! Read only the centre of the system icon pointed out by the user. The
//! UIA bounds and the physical pointer must agree on the primary taskbar.
#[cfg(windows)]
pub(super) use native::{Failure, Tray};

struct Square {
    x: i32,
    y: i32,
    side: i32,
}

fn inside([left, top, right, bottom]: [i32; 4], [x, y]: [i32; 2]) -> bool {
    (left..right).contains(&x) && (top..bottom).contains(&y)
}

fn crop(
    [xmin, ymin, xmax, ymax]: [i32; 4],
    point: [i32; 2],
    icon: [i32; 4],
    dpi: i32,
) -> Option<Square> {
    let [left, top, right, bottom] = icon;
    // Only subtract after verifying containment in the nonnegative screen.
    if !(96..=384).contains(&dpi)
        || xmin < 0
        || ymin < 0
        || !inside(icon, point)
        || left < xmin
        || top < ymin
        || right > xmax
        || bottom > ymax
    {
        return None;
    }
    let (width, height) = (right - left, bottom - top);
    if !(12 * dpi / 96..=48 * dpi / 96).contains(&width)
        || !(12 * dpi / 96..=64 * dpi / 96).contains(&height)
    {
        return None;
    }
    let side = ((16 * dpi + 48) / 96).min(width).min(height);
    Some(Square {
        x: left + (width - side) / 2,
        y: top + (height - side) / 2,
        side,
    })
}

fn grayscale(pixels: &[u32], size: usize) -> [u8; 256] {
    std::array::from_fn(|i| {
        let (x, y) = (i % 16, i / 16);
        let span = |n: usize| n * size / 16..((n + 1) * size / 16).max(n * size / 16 + 1);
        let mut sum = 0;
        let mut count = 0;
        for row in span(y) {
            for col in span(x) {
                let rgb = pixels[row * size + col];
                sum += 77 * ((rgb >> 16) & 255) + 150 * ((rgb >> 8) & 255) + 29 * (rgb & 255);
                count += 1;
            }
        }
        (sum / (count * 256)) as u8
    })
}

#[cfg(windows)]
mod native {
    use super::{Square, crop, grayscale, inside};
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::{null, null_mut},
    };
    use windows_sys::{
        Win32::{
            Foundation::{HWND, POINT, RECT, WAIT_TIMEOUT},
            Graphics::Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
                DIB_RGB_COLORS, DeleteDC, DeleteObject, EqualRect, GdiFlush, GetDC,
                GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow, ReleaseDC,
                SRCCOPY, SelectObject,
            },
            System::Threading::{
                OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                QueryFullProcessImageNameW, WaitForSingleObject,
            },
            UI::{
                HiDpi::{
                    DPI_AWARENESS_PER_MONITOR_AWARE, GetAwarenessFromDpiAwarenessContext,
                    GetDpiForWindow, GetThreadDpiAwarenessContext,
                },
                WindowsAndMessaging::{
                    FindWindowW, GA_ROOT, GetAncestor, GetPhysicalCursorPos, GetShellWindow,
                    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
                    MONITORINFOF_PRIMARY, WindowFromPhysicalPoint,
                },
            },
        },
        w,
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Failure {
        Dpi,
        Shell,
        Pointer,
        Bounds,
        Hover,
        Changed,
        Gdi,
    }

    // No Debug or serialization of coordinates, handles or pixel data.
    pub(in crate::windows) struct Tray {
        bar: HWND,
        process: OwnedHandle,
        pid: u32,
        dpi: i32,
        area: RECT,
        point: POINT,
    }

    fn edges(r: RECT) -> [i32; 4] {
        [r.left, r.top, r.right, r.bottom]
    }

    fn contains(area: RECT, p: POINT) -> bool {
        inside(edges(area), [p.x, p.y])
    }

    fn owner(hwnd: HWND) -> Option<u32> {
        let mut pid = 0;
        // SAFETY: borrowed window and local output only. Reject stale handles.
        (!hwnd.is_null() && unsafe { GetWindowThreadProcessId(hwnd, &mut pid) } != 0 && pid != 0)
            .then_some(pid)
    }

    fn pointer() -> Result<POINT, Failure> {
        let mut p = POINT::default();
        // SAFETY: p is writable for the call.
        (unsafe { GetPhysicalCursorPos(&mut p) } != 0)
            .then_some(p)
            .ok_or(Failure::Pointer)
    }

    fn explorer(pid: u32) -> Option<OwnedHandle> {
        // SAFETY: pin the shell instance, query its image name once and discard
        // the path. The owned handle closes on all returns.
        unsafe {
            let raw = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            );
            if raw.is_null() {
                return None;
            }
            let process = OwnedHandle::from_raw_handle(raw);
            let mut path = [0u16; 1024];
            let mut len = path.len() as u32;
            if QueryFullProcessImageNameW(raw, 0, path.as_mut_ptr(), &mut len) == 0 {
                return None;
            }
            let (_, name) = path[..len as usize].rsplit_once(|u| *u == b'\\' as u16)?;
            let expected = b"explorer.exe";
            (name.len() == expected.len()
                && name
                    .iter()
                    .zip(expected)
                    .all(|(&u, b)| u8::try_from(u).is_ok_and(|v| v.eq_ignore_ascii_case(b))))
            .then_some(process)
        }
    }

    fn geometry(bar: HWND) -> Result<(RECT, i32), Failure> {
        // SAFETY: all handles are borrowed. Require physical pixel coordinates
        // for the cursor, taskbar, UIA rectangle and GDI source alike.
        unsafe {
            let dpi = GetDpiForWindow(bar) as i32;
            if !(96..=384).contains(&dpi)
                || GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext())
                    != DPI_AWARENESS_PER_MONITOR_AWARE
            {
                return Err(Failure::Dpi);
            }
            let mut area = RECT::default();
            let monitor = MonitorFromWindow(bar, MONITOR_DEFAULTTONULL);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if monitor.is_null()
                || GetMonitorInfoW(monitor, &mut info) == 0
                || info.dwFlags & MONITORINFOF_PRIMARY == 0
                || IsWindowVisible(bar) == 0
                || IsIconic(bar) != 0
                || GetWindowRect(bar, &mut area) == 0
            {
                return Err(Failure::Shell);
            }
            // Limit even an otherwise valid point to the primary bottom bar's
            // right-hand system area. Reject hidden/sliding and vertical bars.
            let screen = info.rcMonitor;
            if area.left != 0
                || area.right != screen.right
                || area.top < 0
                || area.bottom != screen.bottom
                || !(16..=dpi).contains(&(area.bottom - area.top))
            {
                return Err(Failure::Bounds);
            }
            area.left = (area.right / 2).max(area.right - 512 * dpi / 96);
            Ok((area, dpi))
        }
    }

    impl Tray {
        pub(in crate::windows) fn locate() -> Result<Self, Failure> {
            // SAFETY: look up the primary class only, without requesting titles.
            let bar = unsafe { FindWindowW(w!("Shell_TrayWnd"), null()) };
            let pid = owner(bar).ok_or(Failure::Shell)?;
            let process = explorer(pid).ok_or(Failure::Shell)?;
            let (area, dpi) = geometry(bar)?;
            let point = pointer()?;
            if !contains(area, point) {
                return Err(Failure::Pointer);
            }
            let tray = Self {
                bar,
                process,
                pid,
                dpi,
                area,
                point,
            };
            tray.valid().then_some(tray).ok_or(Failure::Changed)
        }

        pub(in crate::windows) fn pid(&self) -> u32 {
            self.pid
        }

        pub(in crate::windows) fn point(&self) -> POINT {
            self.point
        }

        fn on_bar(&self, p: POINT) -> bool {
            // SAFETY: reject even a shell-owned popup outside the bar's tree.
            unsafe {
                let hwnd = WindowFromPhysicalPoint(p);
                owner(hwnd) == Some(self.pid) && GetAncestor(hwnd, GA_ROOT) == self.bar
            }
        }

        pub(in crate::windows) fn valid(&self) -> bool {
            // SAFETY: no waiting or message dispatch. Revalidate shell identity
            // and the original physical geometry, including DPI changes.
            unsafe {
                WaitForSingleObject(self.process.as_raw_handle(), 0) == WAIT_TIMEOUT
                    && FindWindowW(w!("Shell_TrayWnd"), null()) == self.bar
                    && owner(GetShellWindow()) == Some(self.pid)
                    && owner(self.bar) == Some(self.pid)
                    && geometry(self.bar).is_ok_and(|(rect, dpi)| {
                        dpi == self.dpi && EqualRect(&rect, &self.area) != 0
                    })
                    && self.on_bar(self.point)
            }
        }

        pub(in crate::windows) fn sample(&self, bounds: RECT) -> Result<[u8; 256], Failure> {
            let square = crop(
                edges(self.area),
                [self.point.x, self.point.y],
                edges(bounds),
                self.dpi,
            )
            .ok_or(Failure::Bounds)?;
            let check = || {
                if contains(self.area, pointer()?) {
                    return Err(Failure::Hover);
                }
                if !self.valid() {
                    return Err(Failure::Changed);
                }
                let last = square.side - 1;
                for dy in [0, last / 2, last] {
                    for dx in [0, last / 2, last] {
                        if !self.on_bar(POINT {
                            x: square.x + dx,
                            y: square.y + dy,
                        }) {
                            return Err(Failure::Changed);
                        }
                    }
                }
                Ok(())
            };
            check()?;
            let pixels = square.read().ok_or(Failure::Gdi)?;
            check()?;
            Ok(pixels)
        }
    }

    impl Square {
        fn read(&self) -> Option<[u8; 256]> {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.side,
                    biHeight: -self.side,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            // SAFETY: the only transfer is one validated 12..64 pixel square
            // into a same-sized anonymous DIB. No scaling or layered capture.
            // Release the borrowed screen DC on this thread, even on failure.
            unsafe {
                let screen = GetDC(null_mut());
                if screen.is_null() {
                    return None;
                }
                let dc = CreateCompatibleDC(screen);
                if dc.is_null() {
                    ReleaseDC(null_mut(), screen);
                    return None;
                }
                let mut bits = null_mut();
                let bitmap =
                    CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                let mut result = None;
                if !bitmap.is_null() {
                    let old = SelectObject(dc, bitmap);
                    if !old.is_null() && old as isize != -1 {
                        if !bits.is_null()
                            && BitBlt(
                                dc, 0, 0, self.side, self.side, screen, self.x, self.y, SRCCOPY,
                            ) != 0
                            && GdiFlush() != 0
                        {
                            // BI_RGB 32 bpp rows are naturally DWORD-aligned.
                            let size = self.side as usize;
                            let pixels =
                                std::slice::from_raw_parts(bits.cast::<u32>(), size * size);
                            result = Some(grayscale(pixels, size));
                        }
                        SelectObject(dc, old);
                    }
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                ReleaseDC(null_mut(), screen);
                result
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_centre_of_the_pointed_icon_is_available_at_each_scale() {
        for dpi in 96..=384 {
            let size = 32 * dpi / 96;
            let shell = [100, 100, 500, 300];
            let icon = [180, 100, 180 + size, 100 + size];
            let square = crop(shell, [185, 110], icon, dpi).unwrap();
            assert_eq!(square.side, (16 * dpi + 48) / 96);
            assert!(square.side <= 64);
            assert_eq!(square.x, 180 + (size - square.side) / 2);
            assert_eq!(square.y, 100 + (size - square.side) / 2);
            assert!(square.x + square.side <= icon[2] && square.y + square.side <= icon[3]);
        }
        let narrow = crop([0, 0, 400, 48], [30, 20], [20, 4, 32, 44], 96).unwrap();
        assert_eq!((narrow.x, narrow.y, narrow.side), (20, 18, 12));
    }

    #[test]
    fn malformed_ui_bounds_or_missing_consent_point_never_produce_a_crop() {
        let area = [100, 100, 500, 148];
        for bad in [
            [0, 0, 500, 148],
            [100, 100, 149, 148],
            [100, 99, 120, 148],
            [100, 100, 120, 149],
            [100, 100, 112, 112],
            [112, 100, 110, 148],
            [i32::MIN, 100, i32::MAX, 148],
            [120, 100, 150, 148],
        ] {
            assert!(crop(area, [112, 112], bad, 96).is_none());
        }
        for dpi in [0, 95, 385, i32::MAX] {
            assert!(crop(area, [112, 112], [100, 100, 130, 130], dpi).is_none());
        }
    }

    #[test]
    fn resampling_uses_bgr_without_alpha_across_every_supported_width() {
        for size in 12..=64 {
            let mut pixels = vec![0x00ff_ffff; size * size];
            assert_eq!(grayscale(&pixels, size), [255; 256]);
            pixels.fill(0xff00_0000);
            assert_eq!(grayscale(&pixels, size), [0; 256]);
        }
        let mut pixels = [0x0000_00ff; 256];
        pixels[0] = 0xffff_0000;
        pixels[255] = 0x0000_ff00;
        let gray = grayscale(&pixels, 16);
        assert_eq!((gray[0], gray[1], gray[255]), (76, 28, 149));
    }
}

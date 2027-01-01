//! One reusable, click-through volume indicator. Its owner supplies confirmed
//! endpoint values and the hide deadline. There is no timer or input hook here.
use crate::volume_feedback::{HEIGHT, WIDTH, primary_placement};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_GEN_FAILURE, ERROR_INVALID_PARAMETER, GetLastError, HWND, LPARAM, LRESULT, POINT,
            RECT, WPARAM,
        },
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    w,
};

const MUTED: isize = 1 << 8;
const UNPAINTED: isize = 1 << 9;

pub(super) struct VolumeOsd {
    class: WNDCLASSW,
    hwnd: HWND,
}

impl VolumeOsd {
    pub(super) fn new() -> Result<Self, u32> {
        // SAFETY: static class name and callback. The popup lives only on
        // this thread. WS_EX_TRANSPARENT on a layered window passes clicks
        // through even to other applications.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: w!("GlanceVolumeOsd"),
                ..Default::default()
            };
            if class.hInstance.is_null() || RegisterClassW(&class) == 0 {
                return Err(GetLastError());
            }
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class.lpszClassName,
                w!("Glance"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                class.hInstance,
                null(),
            );
            let osd = Self { class, hwnd };
            // Black is reserved for the transparent corners.
            if hwnd.is_null()
                || SetLayeredWindowAttributes(hwnd, 0, 248, LWA_ALPHA | LWA_COLORKEY) == 0
            {
                return Err(GetLastError());
            }
            Ok(osd)
        }
    }
}

impl crate::volume_feedback::View for VolumeOsd {
    type Error = u32;

    fn show(&self, percent: u8, muted: bool) -> Result<(), u32> {
        if percent > 100 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let (monitor, info) = primary_monitor()?;
        // SAFETY: the popup is ours. GWLP_USERDATA stores integers, never pointers.
        unsafe {
            let dc = GetDC(null_mut());
            if dc.is_null() {
                return Err(ERROR_GEN_FAILURE);
            }
            let dpi = GetDeviceCaps(dc, LOGPIXELSX as i32);
            ReleaseDC(null_mut(), dc);
            let RECT {
                left,
                top,
                right,
                bottom,
            } = info.rcWork;
            let (x, y, width, height) = primary_placement(
                info.dwFlags & MONITORINFOF_PRIMARY != 0,
                [left, top, right, bottom],
                dpi,
            )
            .ok_or(ERROR_GEN_FAILURE)?;
            let value = percent as isize | if muted { MUTED } else { 0 };
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, value | UNPAINTED);
            if GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != (value | UNPAINTED) {
                return Err(ERROR_GEN_FAILURE);
            }
            if SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            ) == 0
            {
                return Err(GetLastError());
            }
            // Check the actual popup, never the foreground application.
            // A failed placement must not count as a successful display.
            if MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONULL) != monitor
                || RedrawWindow(
                    self.hwnd,
                    null(),
                    null_mut(),
                    RDW_UPDATENOW | RDW_INVALIDATE | RDW_NOERASE,
                ) == 0
                || GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != value
            {
                self.hide();
                return Err(ERROR_GEN_FAILURE);
            }
        }
        Ok(())
    }

    fn hide(&self) {
        // SAFETY: no activation or foreground changes when dismissing.
        unsafe {
            SetWindowPos(
                self.hwnd,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }
    }

    fn pump(&self) {
        // SAFETY: bounded, on the creating thread. Return thread-level quit
        // to the main loop, even when this popup has its own message filter.
        unsafe {
            let mut msg = MSG::default();
            for _ in 0..8 {
                if PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if msg.message == WM_QUIT {
                    PostQuitMessage(msg.wParam as i32);
                    break;
                }
                DispatchMessageW(&msg);
            }
        }
    }
}

impl Drop for VolumeOsd {
    fn drop(&mut self) {
        // SAFETY: sole owner, including partial initialization.
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            UnregisterClassW(self.class.lpszClassName, self.class.hInstance);
        }
    }
}

fn primary_monitor() -> Result<(HMONITOR, MONITORINFO), u32> {
    // The primary monitor contains virtual-screen (0, 0). Resolve it for
    // each show so changing the primary display needs no polling or restart.
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the monitor handle is borrowed and info is sized for this API.
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        if monitor.is_null() {
            return Err(ERROR_GEN_FAILURE);
        }
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return Err(GetLastError());
        }
        Ok((monitor, info))
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: this class has a common DC and a scalar-only user data slot.
    unsafe {
        match msg {
            WM_NCHITTEST => HTTRANSPARENT as isize,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_ERASEBKGND => 1,
            WM_CLOSE => 0,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let value = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                let mut rect = RECT::default();
                if !dc.is_null()
                    && GetClientRect(hwnd, &mut rect) != 0
                    && paint(dc, rect, value as u8, value & MUTED != 0)
                {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, value & !UNPAINTED);
                } else {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, value | UNPAINTED);
                }
                EndPaint(hwnd, &ps);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

unsafe fn paint(dc: HDC, rect: RECT, percent: u8, muted: bool) -> bool {
    let px = |v| (v * rect.right + WIDTH / 2) / WIDTH;
    let accent = if muted { 0x8bc2ff } else { 0xffd483 }; // COLORREF is BGR.
    // SAFETY: BeginPaint supplied this common DC. Stock objects are borrowed.
    // The only allocated font is deselected and deleted before EndPaint.
    unsafe {
        let brush = GetStockObject(DC_BRUSH);
        SelectObject(dc, brush);
        SelectObject(dc, GetStockObject(NULL_PEN));
        SetDCBrushColor(dc, 0);
        let rounded = |color, left, top, right, bottom, corner| {
            SetDCBrushColor(dc, color);
            RoundRect(
                dc,
                px(left),
                px(top),
                px(right),
                px(bottom),
                px(corner),
                px(corner),
            ) != 0
        };
        if FillRect(dc, &rect, brush) == 0
            || !rounded(0x554b43, 0, 0, WIDTH, HEIGHT, 26)
            || !rounded(0x2a231f, 1, 1, WIDTH - 1, HEIGHT - 1, 24)
            || !rounded(0x66594f, 16, 47, 316, 54, 7)
            || (percent > 0 && !rounded(accent, 16, 47, 16 + 3 * i32::from(percent), 54, 7))
        {
            return false;
        }
        let font = CreateFontW(
            -px(19),
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            0,
            0,
            ANTIALIASED_QUALITY.into(),
            0,
            w!("Malgun Gothic"),
        );
        if font.is_null() {
            return false;
        }
        let old = SelectObject(dc, font);
        let mut line = RECT {
            left: px(16),
            top: px(6),
            right: px(316),
            bottom: px(42),
        };
        let label = if muted {
            w!("Glance  ·  음소거")
        } else {
            w!("Glance  ·  음량")
        };
        let flags = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0xfffaf5);
        let heading = DrawTextW(dc, label, -1, &mut line, flags);
        let number: Vec<u16> = format!("{percent}%").encode_utf16().collect();
        SetTextColor(dc, accent);
        let level = DrawTextW(
            dc,
            number.as_ptr(),
            number.len() as i32,
            &mut line,
            flags | DT_RIGHT,
        );
        SelectObject(dc, old);
        DeleteObject(font);
        !old.is_null() && heading != 0 && level != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_origin_resolves_to_the_windows_primary_display() {
        let (_, info) = primary_monitor().unwrap();
        assert_ne!(info.dwFlags & MONITORINFOF_PRIMARY, 0);
        assert!(info.rcWork.right > info.rcWork.left && info.rcWork.bottom > info.rcWork.top);
    }
}

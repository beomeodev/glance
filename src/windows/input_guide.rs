//! A single client area receives ordinary Windows mouse messages. No child
//! controls, global hooks, capture or raw device input. The caller owns time.
use crate::mx_input::{Native, SECONDS};
use crate::mx_wheel::{self, View};
use std::cell::Cell;
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_GEN_FAILURE, ERROR_NOT_READY, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT,
            WPARAM,
        },
        Graphics::Gdi::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{VK_BROWSER_BACK, VK_BROWSER_FORWARD, VK_ESCAPE},
            WindowsAndMessaging::*,
        },
    },
    w,
};

const WIDTH: i32 = 640;
const HEIGHT: i32 = 332;

// Only redraw a changed indication, not every high-resolution wheel delta.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Display {
    seconds: u64,
    horizontal: [bool; 2],
    vertical: [bool; 2],
    clicks: [bool; 3],
    sides: usize,
    ready: bool,
    navigation: bool,
    wheel: Option<View>,
}

impl Display {
    fn new(n: Native, seconds: u64, sides: usize, wheel: Option<View>) -> Self {
        // In the wheel guide the host owns the selected source and offset.
        // Do not treat background activity as a second source of motion.
        let n = if wheel.is_some() {
            Native::default()
        } else {
            n
        };
        Self {
            seconds,
            horizontal: n.horizontal.map(|v| v > 0),
            vertical: n.vertical.map(|v| v > 0),
            clicks: n.clicks.map(|v| v > 0),
            sides,
            ready: n.ready() && sides == 2,
            navigation: n.navigation > 0,
            wheel,
        }
    }
}

// The private class is registered for one window. Access by value so no
// reference into the UI state is held during a reentrant Win32 call.
thread_local! {
    static INPUT: Cell<Native> = Cell::new(Native::default());
    static DISPLAY: Cell<Display> = Cell::new(Display::new(Native::default(), SECONDS, 0, None));
    static PAINT_FAILED: Cell<bool> = const { Cell::new(false) };
}

fn record(change: impl FnOnce(&mut Native)) {
    let mut state = INPUT.get();
    if !state.stopped {
        change(&mut state);
        INPUT.set(state);
    }
}

fn stop() {
    record(|n| n.stopped = true);
}

fn navigation_command(lp: LPARAM) -> bool {
    // GET_APPCOMMAND_LPARAM. The upper nibble is the input source.
    matches!((lp as u32 >> 16) & !FAPPCOMMAND_MASK, 1 | 2)
}

fn handle_message(msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_CLOSE | WM_WTSSESSION_CHANGE => stop(),
        WM_ENDSESSION if wp != 0 => stop(),
        WM_ACTIVATE if wp as u16 == WA_INACTIVE as u16 => stop(),
        WM_POWERBROADCAST if wp == PBT_APMSUSPEND as usize => {
            stop();
            return Some(1);
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if wp == VK_ESCAPE as usize => stop(),
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP
            if matches!(wp as u16, VK_BROWSER_BACK | VK_BROWSER_FORWARD) =>
        {
            record(|n| n.navigation());
        }
        WM_APPCOMMAND if navigation_command(lp) => {
            record(|n| n.navigation());
            return Some(1);
        }
        WM_XBUTTONDOWN | WM_XBUTTONUP | WM_XBUTTONDBLCLK | WM_NCXBUTTONDOWN | WM_NCXBUTTONUP
        | WM_NCXBUTTONDBLCLK => {
            record(|n| n.navigation());
            return Some(1);
        }
        WM_MOUSEHWHEEL | WM_MOUSEWHEEL => {
            record(|n| n.wheel(msg == WM_MOUSEHWHEEL, (wp >> 16) as i16));
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP => record(|n| n.button(0, msg == WM_LBUTTONDOWN)),
        WM_RBUTTONDOWN | WM_RBUTTONUP => record(|n| n.button(1, msg == WM_RBUTTONDOWN)),
        WM_MBUTTONDOWN | WM_MBUTTONUP => record(|n| n.button(2, msg == WM_MBUTTONDOWN)),
        // No nested title-bar tracking, drag or context menu during the trial.
        WM_NCLBUTTONDOWN if wp == HTCLOSE as usize => stop(),
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK | WM_NCRBUTTONDOWN | WM_NCRBUTTONUP
        | WM_CONTEXTMENU => {}
        WM_SYSCOMMAND if matches!(wp as u32 & 0xfff0, SC_MOVE | SC_MOUSEMENU | SC_KEYMENU) => {}
        _ => return None,
    }
    Some(0)
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(result) = handle_message(msg, wp, lp) {
        return result;
    }
    if msg != WM_PAINT {
        // SAFETY: pass the original arguments through for default processing.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    // SAFETY: this common DC belongs to this paint cycle only.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        if dc.is_null() || !paint(dc, DISPLAY.get()) {
            PAINT_FAILED.set(true);
        }
        EndPaint(hwnd, &ps);
    }
    0
}

pub(super) struct InputGuide {
    class: WNDCLASSW,
    hwnd: HWND,
    registered: bool,
}

impl InputGuide {
    pub(super) fn open() -> Result<Self, u32> {
        Self::create(None)
    }

    pub(super) fn open_wheel(view: View) -> Result<Self, u32> {
        Self::create(Some(view))
    }

    fn create(wheel: Option<View>) -> Result<Self, u32> {
        let (seconds, title) = if wheel.is_some() {
            (
                mx_wheel::SECONDS,
                w!("Glance  ·  MX Master 3S 가로 휠 시험"),
            )
        } else {
            (SECONDS, w!("Glance  ·  MX Master 3S 기본 입력 시험"))
        };
        // SAFETY: static callback and names. Creation, pumping and teardown
        // stay on this thread. No pointers are stored in the window.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: w!("GlanceMxInputGuide"),
                ..Default::default()
            };
            if class.hInstance.is_null() || RegisterClassW(&class) == 0 {
                return Err(GetLastError());
            }
            let mut guide = Self {
                class,
                hwnd: null_mut(),
                registered: false,
            };
            INPUT.set(Native::default());
            DISPLAY.set(Display::new(INPUT.get(), seconds, 0, wheel));
            PAINT_FAILED.set(false);
            let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: WIDTH,
                bottom: HEIGHT,
            };
            if GetMonitorInfoW(monitor, &mut info) == 0
                || AdjustWindowRectEx(&mut rect, style, 0, WS_EX_TOPMOST) == 0
            {
                return Err(GetLastError());
            }
            let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
            let area = info.rcWork;
            guide.hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                guide.class.lpszClassName,
                title,
                style,
                area.left + (area.right - area.left - w) / 2,
                area.top + (area.bottom - area.top - h) / 2,
                w,
                h,
                null_mut(),
                null_mut(),
                guide.class.hInstance,
                null(),
            );
            if guide.hwnd.is_null()
                || WTSRegisterSessionNotification(guide.hwnd, NOTIFY_FOR_THIS_SESSION) == 0
            {
                return Err(GetLastError());
            }
            guide.registered = true;
            ShowWindow(guide.hwnd, SW_SHOW);
            SetForegroundWindow(guide.hwnd);
            UpdateWindow(guide.hwnd);
            if guide.pump(seconds, 0, wheel)?.stopped {
                return Err(ERROR_NOT_READY);
            }
            Ok(guide)
        }
    }

    pub(super) fn pointer_inside(&self) -> bool {
        let mut point = POINT::default();
        let mut rect = RECT::default();
        // SAFETY: local outputs only. Check the actual target and exclude
        // title bar and frame. Retain no pointer location.
        unsafe {
            GetCursorPos(&mut point) != 0
                && WindowFromPoint(point) == self.hwnd
                && ScreenToClient(self.hwnd, &mut point) != 0
                && GetClientRect(self.hwnd, &mut rect) != 0
                && PtInRect(&rect, point) != 0
        }
    }

    pub(super) fn update(&self, remaining_secs: u64, side_clicks: usize) -> Result<Native, u32> {
        self.pump(remaining_secs, side_clicks, None)
    }

    pub(super) fn update_wheel(&self, remaining_secs: u64, view: View) -> Result<Native, u32> {
        self.pump(remaining_secs, 0, Some(view))
    }

    fn pump(
        &self,
        remaining_secs: u64,
        side_clicks: usize,
        wheel: Option<View>,
    ) -> Result<Native, u32> {
        // SAFETY: pump this thread's own guide. A sustained backlog must
        // neither hold up the deadline nor hide navigation or cancellation.
        unsafe {
            let mut msg = MSG::default();
            for i in 0..128 {
                if PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if msg.message == WM_QUIT {
                    stop();
                    break;
                }
                DispatchMessageW(&msg);
                if i == 127 && PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_NOREMOVE) != 0 {
                    stop();
                }
            }
            if remaining_secs == 0 || GetForegroundWindow() != self.hwnd {
                stop();
            }
            let native = INPUT.get();
            let display = Display::new(native, remaining_secs, side_clicks, wheel);
            if !native.stopped
                && DISPLAY.replace(display) != display
                && (InvalidateRect(self.hwnd, null(), 0) == 0 || UpdateWindow(self.hwnd) == 0)
            {
                return Err(ERROR_GEN_FAILURE);
            }
        }
        if PAINT_FAILED.get() {
            return Err(ERROR_GEN_FAILURE);
        }
        Ok(INPUT.get())
    }
}

impl Drop for InputGuide {
    fn drop(&mut self) {
        // SAFETY: this thread unregisters only its own successful resources.
        unsafe {
            if self.registered {
                WTSUnRegisterSessionNotification(self.hwnd);
            }
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            UnregisterClassW(self.class.lpszClassName, self.class.hInstance);
        }
    }
}

unsafe fn paint(dc: HDC, display: Display) -> bool {
    // SAFETY: buffer the moving strip so the user never sees an erased
    // frame. The bitmap is deselected before disposal, even on draw failure.
    unsafe {
        if display.wheel.is_none() {
            return draw(dc, display);
        }
        let buffer = CreateCompatibleDC(dc);
        if buffer.is_null() {
            return false;
        }
        let bitmap = CreateCompatibleBitmap(dc, WIDTH, HEIGHT);
        if bitmap.is_null() {
            DeleteDC(buffer);
            return false;
        }
        let old = SelectObject(buffer, bitmap);
        let ok = !old.is_null()
            && draw(buffer, display)
            && BitBlt(dc, 0, 0, WIDTH, HEIGHT, buffer, 0, 0, SRCCOPY) != 0;
        if !old.is_null() {
            SelectObject(buffer, old);
        }
        DeleteDC(buffer);
        DeleteObject(bitmap);
        ok
    }
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

const CELL: i32 = 80;

// Keep a column's absolute number stable as it moves past the center tick.
// Positive scroll offsets expose columns to the right by moving content left.
fn columns(offset: i32) -> impl Iterator<Item = (i32, i32)> {
    let nearest = (offset + CELL / 2).div_euclid(CELL);
    (nearest - 4..=nearest + 4)
        .map(move |i| (100 + i, WIDTH / 2 + i * CELL - offset))
        .filter(|&(_, center)| center + 38 > 24 && center - 38 < WIDTH - 24)
}

fn draw_wheel(
    view: View,
    seconds: u64,
    fill: impl Fn(RECT, u32) -> bool,
    text: impl Fn(RECT, &str, u32, u32) -> bool,
) -> bool {
    let title = if view.left && view.right {
        "양방향 입력 확인 중입니다. 손을 떼세요."
    } else {
        "엄지 가로 휠을 양방향으로 천천히 돌리세요"
    };
    let source = if view.diverted {
        "HID++ 변환  ·  안내창 전용"
    } else {
        "Windows 기본 입력"
    };
    let mut ok = fill(rect(0, 0, WIDTH, HEIGHT), 0xffffff)
        && fill(rect(0, 0, WIDTH, 54), 0x423023)
        && text(rect(24, 0, 476, 54), title, 0xffffff, DT_LEFT)
        && text(
            rect(476, 0, 616, 54),
            &format!("{seconds}초 남음"),
            0xffe3ae,
            DT_RIGHT,
        )
        && text(
            rect(24, 56, 616, 100),
            "포인터를 창 가운데 두세요. 버튼은 누르지 마세요.",
            0x544030,
            DT_LEFT,
        );
    for (number, center) in columns(view.offset) {
        let active = (-CELL / 2..CELL / 2).contains(&(WIDTH / 2 - center));
        let cell = rect(center - 38, 120, center + 38, 182);
        ok &= fill(cell, if active { 0x9b5622 } else { 0xfaf5f0 })
            && text(
                cell,
                &number.to_string(),
                if active { 0xffffff } else { 0x674f3b },
                DT_CENTER,
            );
    }
    // Mask the partially visible columns at the edges and leave the tick fixed.
    ok &= fill(rect(0, 120, 24, 182), 0xffffff)
        && fill(rect(616, 120, WIDTH, 182), 0xffffff)
        && fill(rect(318, 103, 322, 117), 0x9b5622)
        && fill(rect(318, 185, 322, 199), 0x9b5622);
    for (x, label, seen) in [(24, "←  왼쪽", view.left), (324, "오른쪽  →", view.right)] {
        let r = rect(x, 218, x + 292, 264);
        ok &= if seen {
            fill(r, 0xe5f5db) && text(r, &format!("{label}  확인"), 0x435706, DT_CENTER)
        } else {
            fill(r, 0xfaf5f0) && text(r, label, 0x674f3b, DT_CENTER)
        };
    }
    ok && text(rect(24, 276, 500, HEIGHT), source, 0x674f3b, DT_LEFT)
        && text(rect(505, 276, 616, HEIGHT), "Esc 중단", 0x674f3b, DT_RIGHT)
}

unsafe fn draw(dc: HDC, d: Display) -> bool {
    // SAFETY: a private paint cycle. Restore the old font before deleting
    // ours, and use only the borrowed stock brush. COLORREF values are BGR.
    unsafe {
        let font = CreateFontW(
            -18,
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            0,
            0,
            0,
            0,
            w!("Malgun Gothic"),
        );
        if font.is_null() {
            return false;
        }
        let old = SelectObject(dc, font);
        let brush = GetStockObject(DC_BRUSH);
        let fill = |r: RECT, color| {
            SetDCBrushColor(dc, color);
            FillRect(dc, &r, brush) != 0
        };
        SetBkMode(dc, TRANSPARENT as i32);
        let text = |mut r: RECT, value: &str, color, align| {
            let s: Vec<_> = value.encode_utf16().collect();
            SetTextColor(dc, color);
            DrawTextW(
                dc,
                s.as_ptr(),
                s.len() as i32,
                &mut r,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | align,
            ) != 0
        };
        if let Some(view) = d.wheel {
            let ok = !old.is_null() && draw_wheel(view, d.seconds, fill, text);
            SelectObject(dc, old);
            DeleteObject(font);
            return ok;
        }
        let title = if d.navigation {
            "뒤로·앞으로 이동 신호 감지"
        } else if d.ready {
            "입력 확인 중입니다. 손을 떼고 기다리세요."
        } else {
            "휠은 양방향으로, 버튼은 한 번씩"
        };
        let mut ok = !old.is_null()
            && fill(rect(0, 0, WIDTH, HEIGHT), 0xffffff)
            && fill(rect(0, 0, WIDTH, 54), 0x423023)
            && text(
                rect(24, 0, 476, 54),
                title,
                if d.navigation { 0x99cfff } else { 0xffffff },
                DT_LEFT,
            )
            && text(
                rect(476, 0, 616, 54),
                &format!("{}초 남음", d.seconds),
                0xffe3ae,
                DT_RIGHT,
            )
            && text(
                rect(24, 55, 616, 99),
                "포인터를 창 가운데 두세요. 표시가 그대로여도 계속하세요.",
                0x544030,
                DT_LEFT,
            );
        let mut row = |y, label, items: &[(&str, bool)]| {
            ok &= text(rect(24, y, 165, y + 38), label, 0x423023, DT_LEFT);
            let width = 456 / items.len() as i32;
            for (i, &(name, done)) in items.iter().enumerate() {
                let x = 166 + width * i as i32;
                let r = rect(x, y, x + width - 6, y + 38);
                if done {
                    ok &=
                        fill(r, 0xe5f5db) && text(r, &format!("{name} 완료"), 0x435706, DT_CENTER);
                } else {
                    ok &= fill(r, 0xfaf5f0) && text(r, name, 0x674f3b, DT_CENTER);
                }
            }
        };
        row(
            100,
            "1   가로 휠",
            &[("왼쪽", d.horizontal[0]), ("오른쪽", d.horizontal[1])],
        );
        row(
            147,
            "2   세로 휠",
            &[("위", d.vertical[1]), ("아래", d.vertical[0])],
        );
        row(
            194,
            "3   클릭",
            &[
                ("왼쪽", d.clicks[0]),
                ("오른쪽", d.clicks[1]),
                ("가운데", d.clicks[2]),
            ],
        );
        row(
            241,
            "4   측면 순서",
            &[
                ("뒤로 (손목 쪽)", d.sides >= 1),
                ("앞으로 (손끝 쪽)", d.sides >= 2),
            ],
        );
        ok &= text(
            rect(24, 282, 505, HEIGHT),
            "측면은 뒤로 → 앞으로 한 번씩. 엄지 받침은 피하세요.",
            0x674f3b,
            DT_LEFT,
        );
        ok &= text(rect(505, 282, 616, HEIGHT), "Esc 중단", 0x674f3b, DT_RIGHT);
        SelectObject(dc, old);
        DeleteObject(font);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_strip_moves_left_with_positive_scroll_and_has_one_center_column() {
        for offset in -4096..=4096 {
            let cells: Vec<_> = columns(offset).collect();
            let mut centered = 0;
            for (number, x) in cells {
                assert_eq!(x + offset, WIDTH / 2 + (number - 100) * CELL);
                centered += usize::from((-CELL / 2..CELL / 2).contains(&(WIDTH / 2 - x)));
            }
            assert_eq!(centered, 1);
        }
    }

    #[test]
    fn wheel_sign_and_button_pairs_are_independent_of_modifiers() {
        INPUT.set(Native::default());
        assert_eq!(handle_message(WM_MOUSEHWHEEL, 0xffff_0008, 0), Some(0));
        assert_eq!(handle_message(WM_MOUSEWHEEL, 0x0001_0004, 0), Some(0));
        assert_eq!(handle_message(WM_MOUSEWHEEL, 8, 0), Some(0));
        assert_eq!(INPUT.get().horizontal, [1, 0]);
        assert_eq!(INPUT.get().vertical, [0, 1]);
        for (down, up) in [
            (WM_LBUTTONDOWN, WM_LBUTTONUP),
            (WM_RBUTTONDOWN, WM_RBUTTONUP),
            (WM_MBUTTONDOWN, WM_MBUTTONUP),
        ] {
            assert_eq!(handle_message(down, 0, 0), Some(0));
            assert_eq!(handle_message(up, 0, 0), Some(0));
        }
        assert_eq!(INPUT.get().clicks, [1, 1, 1]);
    }

    #[test]
    fn navigation_is_consumed_and_cancellation_is_sticky() {
        INPUT.set(Native::default());
        for msg in [WM_XBUTTONDOWN, WM_XBUTTONUP, WM_NCXBUTTONDOWN] {
            assert_eq!(handle_message(msg, 0, 0), Some(1));
        }
        for cmd in [1, 0x8002, 0x1001] {
            assert_eq!(handle_message(WM_APPCOMMAND, 0, cmd << 16), Some(1));
        }
        assert_eq!(handle_message(WM_APPCOMMAND, 0, 3 << 16), None);
        for key in [VK_BROWSER_BACK, VK_BROWSER_FORWARD] {
            assert_eq!(handle_message(WM_KEYDOWN, key.into(), 0), Some(0));
        }
        assert_eq!(INPUT.get().navigation, 8);
        assert_eq!(handle_message(WM_KEYDOWN, VK_ESCAPE.into(), 0), Some(0));
        assert_eq!(handle_message(WM_MOUSEWHEEL, 120 << 16, 0), Some(0));
        assert!(INPUT.get().stopped);
        assert_eq!(INPUT.get().vertical, [0, 0]);
    }
}

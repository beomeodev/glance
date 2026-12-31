//! A mouse-only guide. No child controls or SetFocus calls: the selected
//! Terminal pane must remain the keyboard target throughout a click.
use std::{
    cell::Cell,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_NOT_READY, GetLastError, HWND, LPARAM, LRESULT, RECT, WAIT_FAILED, WPARAM,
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
            Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
            WindowsAndMessaging::*,
        },
    },
    w,
};

const WIDTH: i32 = 510;
const HEIGHT: i32 = 150;
const CHECK: RECT = area(18, 90, 354, 134);
const CANCEL: RECT = area(366, 90, 492, 134);
const EX_STYLE: u32 = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
const STYLE: u32 = WS_POPUP | WS_CAPTION | WS_SYSMENU;
// WinUser.h. The bindings are under Win32_UI_Controls and Win32_System_SystemServices.
const WM_MOUSELEAVE: u32 = 0x02a3;
const MK_LBUTTON: WPARAM = 0x0001;

const fn area(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Event {
    #[default]
    Idle,
    Sample,
    Cancel,
}

#[derive(Default, Clone, Copy)]
struct View {
    step: usize,
    busy: bool,
    retry: bool,
}

impl View {
    fn hit(self, lp: LPARAM, plain: bool) -> Event {
        let x = lp as i16 as i32;
        let y = (lp >> 16) as i16 as i32;
        let inside = |r: RECT| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y);
        if inside(CANCEL) {
            Event::Cancel
        } else if plain && !self.busy && inside(CHECK) {
            Event::Sample
        } else {
            Event::Idle
        }
    }
}

thread_local! {
    static VIEW: Cell<View> = Cell::new(View::default());
    static DOWN: Cell<Event> = const { Cell::new(Event::Idle) };
    static EVENT: Cell<Event> = const { Cell::new(Event::Idle) };
}

fn release(hit: Event) {
    if DOWN.replace(Event::Idle) == hit && hit != Event::Idle && EVENT.get() != Event::Cancel {
        EVENT.set(hit);
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_CLOSE | WM_DESTROY | WM_WTSSESSION_CHANGE => EVENT.set(Event::Cancel),
        WM_QUERYENDSESSION | WM_ENDSESSION if msg == WM_QUERYENDSESSION || wp != 0 => {
            EVENT.set(Event::Cancel);
            return 1;
        }
        WM_POWERBROADCAST if wp == PBT_APMSUSPEND as usize => {
            EVENT.set(Event::Cancel);
            return 1;
        }
        WM_LBUTTONDOWN => {
            // Use only this mouse message's flags. Ctrl, Shift or another
            // button must not advance a step. Cancel remains available.
            DOWN.set(VIEW.get().hit(lp, wp == MK_LBUTTON));
            // SAFETY: this tracks exit from our own client area only. No
            // mouse capture, which could interfere with Terminal selection.
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            if unsafe { TrackMouseEvent(&mut track) } == 0 {
                EVENT.set(Event::Cancel);
            }
        }
        WM_LBUTTONUP => release(VIEW.get().hit(lp, wp == 0)),
        WM_MOUSELEAVE | WM_CAPTURECHANGED | WM_CANCELMODE | WM_LBUTTONDBLCLK => {
            DOWN.set(Event::Idle)
        }
        // No modal title bar loops while waiting for the next sample.
        WM_NCLBUTTONDOWN if wp == HTCLOSE as usize => EVENT.set(Event::Cancel),
        WM_NCLBUTTONDOWN | WM_NCLBUTTONUP | WM_NCLBUTTONDBLCLK | WM_NCRBUTTONDOWN
        | WM_NCRBUTTONUP | WM_CONTEXTMENU => {}
        WM_PAINT => {
            // SAFETY: pair the paint calls for this window on its owner thread.
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                if dc.is_null() || !draw(dc, VIEW.get()) {
                    EVENT.set(Event::Cancel);
                }
                EndPaint(hwnd, &ps);
            }
        }
        // SAFETY: unchanged parameters from the system.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    0
}

pub(super) struct Guide {
    class: WNDCLASSW,
    hwnd: HWND,
    registered: bool,
}

impl Guide {
    pub(super) fn open() -> Result<Self, u32> {
        // SAFETY: static strings and procedure. Class, subscription and
        // window live only on this thread and are released together in Drop.
        unsafe {
            let mut monitor = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let screen = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
            let mut bounds = area(0, 0, WIDTH, HEIGHT);
            if GetMonitorInfoW(screen, &mut monitor) == 0
                || AdjustWindowRectEx(&mut bounds, STYLE, 0, EX_STYLE) == 0
            {
                return Err(GetLastError());
            }
            let class = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: w!("GlanceTerminalPaneGuide"),
                ..Default::default()
            };
            if class.hInstance.is_null() || class.hCursor.is_null() || RegisterClassW(&class) == 0 {
                return Err(GetLastError());
            }
            let mut guide = Self {
                class,
                hwnd: null_mut(),
                registered: false,
            };
            EVENT.set(Event::Idle);
            DOWN.set(Event::Idle);
            VIEW.set(View::default());
            let work = monitor.rcWork;
            let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
            guide.hwnd = CreateWindowExW(
                EX_STYLE,
                class.lpszClassName,
                w!("Glance  ·  Windows Terminal 한 창에서 A → B → A"),
                STYLE,
                (work.right - w - 20).max(work.left),
                (work.bottom - h - 20).max(work.top),
                w,
                h,
                null_mut(),
                null_mut(),
                class.hInstance,
                null(),
            );
            if guide.hwnd.is_null()
                || WTSRegisterSessionNotification(guide.hwnd, NOTIFY_FOR_THIS_SESSION) == 0
            {
                return Err(GetLastError());
            }
            guide.registered = true;
            if SetWindowPos(
                guide.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            ) == 0
                || UpdateWindow(guide.hwnd) == 0
                || EVENT.get() == Event::Cancel
            {
                return Err(ERROR_NOT_READY);
            }
            Ok(guide)
        }
    }

    pub(super) fn show(&mut self, step: usize, busy: bool, retry: bool) {
        if EVENT.get() == Event::Cancel {
            return;
        }
        DOWN.set(Event::Idle);
        VIEW.set(View { step, busy, retry });
        // SAFETY: repaint only on a caller-driven state change.
        unsafe {
            if InvalidateRect(self.hwnd, null(), 0) == 0 || UpdateWindow(self.hwnd) == 0 {
                EVENT.set(Event::Cancel);
            }
        }
    }

    pub(super) fn wait(&mut self, timeout_ms: u32) -> Event {
        // SAFETY: no event handles, only this thread's messages. Bound the
        // drain to return control of the trial deadline to the caller.
        unsafe {
            if EVENT.get() == Event::Idle
                && MsgWaitForMultipleObjectsEx(
                    0,
                    null(),
                    timeout_ms,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                ) == WAIT_FAILED
            {
                EVENT.set(Event::Cancel);
            }
            let mut msg = MSG::default();
            for _ in 0..128 {
                if EVENT.get() == Event::Cancel
                    || PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0
                {
                    break;
                }
                if msg.message == WM_QUIT {
                    EVENT.set(Event::Cancel);
                    break;
                }
                DispatchMessageW(&msg);
            }
        }
        let event = EVENT.get();
        if event == Event::Sample {
            EVENT.set(Event::Idle);
        }
        event
    }
}

impl Drop for Guide {
    fn drop(&mut self) {
        // SAFETY: only release successfully acquired resources.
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

unsafe fn draw(dc: HDC, view: View) -> bool {
    let title = match view.step {
        0 => "1 / 3    로컬 탭 두 개 중 하나를 선택하세요 (A)",
        1 => "2 / 3    같은 창 위쪽에서 다른 탭을 선택하세요 (B)",
        _ => "3 / 3    같은 창에서 처음 탭(A)으로 돌아가세요",
    };
    let hint = if view.busy {
        "확인이 끝날 때까지 탭을 바꾸지 마세요."
    } else if view.retry {
        "재시도  ·  탭 본문 빈 곳 한 번 클릭 → ‘현재 탭 확인’"
    } else {
        "탭 본문 빈 곳 한 번 클릭 → 아래 ‘현재 탭 확인’"
    };
    // SAFETY: the paint cycle owns the DC. Borrow system brushes and
    // restore the original font before releasing our single GDI object.
    unsafe {
        let font = CreateFontW(
            -15,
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
        let label = |mut r: RECT, s: &str, bg, fg| {
            let wide: Vec<_> = s.encode_utf16().collect();
            SetTextColor(dc, GetSysColor(fg));
            FillRect(dc, &r, GetSysColorBrush(bg)) != 0
                && DrawTextW(
                    dc,
                    wide.as_ptr(),
                    wide.len() as i32,
                    &mut r,
                    DT_CENTER | DT_VCENTER | DT_NOPREFIX | DT_SINGLELINE,
                ) != 0
        };
        let ok = !old.is_null()
            && SetBkMode(dc, TRANSPARENT as i32) != 0
            && FillRect(
                dc,
                &area(0, 0, WIDTH, HEIGHT),
                GetSysColorBrush(COLOR_WINDOW),
            ) != 0
            && label(
                area(6, 10, WIDTH - 6, 44),
                title,
                COLOR_WINDOW,
                COLOR_WINDOWTEXT,
            )
            && label(
                area(6, 44, WIDTH - 6, 76),
                hint,
                COLOR_WINDOW,
                COLOR_WINDOWTEXT,
            )
            && if view.busy {
                label(CHECK, "확인 중…", COLOR_BTNFACE, COLOR_GRAYTEXT)
            } else {
                label(CHECK, "현재 탭 확인", COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT)
            }
            && label(CANCEL, "취소", COLOR_BTNFACE, COLOR_BTNTEXT);
        if !old.is_null() {
            SelectObject(dc, old);
        }
        DeleteObject(font);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_full_plain_click_on_an_enabled_button_can_advance() {
        let sample = (112 << 16) | 166;
        let cancel = (112 << 16) | 392;
        let view = View::default();
        let busy = View { busy: true, ..view };
        EVENT.set(Event::Idle);
        for ignored in [
            view.hit(sample, false),
            busy.hit(sample, true),
            view.hit(cancel, true),
            view.hit(-1, true),
            Event::Idle,
        ] {
            DOWN.set(ignored);
            release(view.hit(sample, true));
            DOWN.set(view.hit(sample, true));
            release(ignored);
            assert_eq!(EVENT.get(), Event::Idle);
        }
        DOWN.set(view.hit(sample, true));
        release(view.hit(sample, true));
        assert_eq!(EVENT.replace(Event::Idle), Event::Sample);
        release(view.hit(sample, true));
        assert_eq!(EVENT.get(), Event::Idle);
        DOWN.set(busy.hit(cancel, false));
        release(busy.hit(cancel, false));
        assert_eq!(EVENT.get(), Event::Cancel);
    }
}

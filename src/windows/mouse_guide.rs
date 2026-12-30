//! Foreground-only guide for the passive MX trial. The caller owns the
//! deadline and pumps this window on the same thread as open and drop.
use std::cell::Cell;
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_GEN_FAILURE, ERROR_NOT_READY, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
        },
        Graphics::Gdi::{COLOR_BTNFACE, CreateFontW, DeleteObject, HFONT, UpdateWindow},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::VK_ESCAPE, WindowsAndMessaging::*},
    },
    w,
};

pub(super) const SECONDS: u64 = 12;
const STOP: usize = 1;

pub(super) struct MouseGuide {
    class: WNDCLASSW,
    hwnd: HWND,
    countdown: HWND,
    font: HFONT,
    shown: Cell<(u64, usize)>,
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: only our own top-level window uses this class. User data is
    // zero-initialized and stores only a sticky stop flag, never a pointer.
    unsafe {
        match msg {
            WM_CLOSE => {}
            WM_COMMAND if wp == STOP => {}
            WM_ACTIVATE if wp as u16 == WA_INACTIVE as u16 => {}
            WM_POWERBROADCAST if wp == PBT_APMSUSPEND as usize => {}
            // Do not let a side click on this window become browser navigation.
            WM_XBUTTONDOWN | WM_XBUTTONUP | WM_XBUTTONDBLCLK | WM_NCXBUTTONDOWN
            | WM_NCXBUTTONUP | WM_NCXBUTTONDBLCLK => return 1,
            // Avoid a nested move/menu loop consuming the observation deadline.
            WM_SYSCOMMAND if matches!(wp as u32 & 0xfff0, SC_MOVE | SC_MOUSEMENU | SC_KEYMENU) => {
                return 0;
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
    }
    isize::from(msg == WM_POWERBROADCAST)
}

impl MouseGuide {
    pub(super) fn open() -> Result<Self, u32> {
        // SAFETY: static UTF-16 literals, a process-lifetime callback and
        // thread-local ownership of all windows and the shared control font.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_BTNFACE + 1) as _,
                lpszClassName: w!("GlanceMxMouseGuide"),
                ..Default::default()
            };
            if class.hInstance.is_null() || RegisterClassW(&class) == 0 {
                return Err(GetLastError());
            }
            let mut view = Self {
                class,
                hwnd: null_mut(),
                countdown: null_mut(),
                font: null_mut(),
                shown: Cell::new((0, 0)),
            };
            let instance = view.class.hInstance;
            view.hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                view.class.lpszClassName,
                w!("Glance  ·  MX Master 3S 버튼 신호 확인"),
                WS_POPUP | WS_CAPTION | WS_SYSMENU,
                (GetSystemMetrics(SM_CXSCREEN) - 640) / 2,
                (GetSystemMetrics(SM_CYSCREEN) - 380) / 2,
                640,
                380,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if view.hwnd.is_null() {
                return Err(GetLastError());
            }
            let child = |kind, text, x, y, width, height, id| {
                let control = CreateWindowExW(
                    0,
                    kind,
                    text,
                    WS_CHILD | WS_VISIBLE,
                    x,
                    y,
                    width,
                    height,
                    view.hwnd,
                    id as HMENU,
                    instance,
                    null(),
                );
                if control.is_null() {
                    Err(GetLastError())
                } else {
                    Ok(control)
                }
            };
            view.countdown = child(w!("STATIC"), w!(""), 26, 18, 570, 30, 0usize)?;
            let label = child(
                w!("STATIC"),
                w!("포인터를 이 창 안에 두고 마우스를 움직이지 마세요.\r\n\
                    1초 간격으로 아래 버튼을 한 번씩 가볍게 눌렀다 떼세요.\r\n\r\n\
                    1.  뒤로  (손목 쪽)\r\n\
                    2.  앞으로  (손끝 쪽)\r\n\
                    3.  엄지 받침  (납작한 부분)\r\n\r\n\
                    3/3이 되면 아무것도 누르지 말고 기다리세요.\r\n\
                    Glance는 버튼 재지정, 음량 조절, Win+D를 실행하지 않습니다."),
                26,
                52,
                580,
                222,
                0,
            )?;
            let stop = child(
                w!("BUTTON"),
                w!("시험 중단  (Esc)"),
                227,
                280,
                170,
                40,
                STOP,
            )?;
            view.font = CreateFontW(
                -18,
                0,
                0,
                0,
                500,
                0,
                0,
                0,
                1,
                0,
                0,
                0,
                0,
                w!("Malgun Gothic"),
            );
            if view.font.is_null() {
                return Err(ERROR_GEN_FAILURE);
            }
            for control in [view.countdown, label, stop] {
                SendMessageW(control, WM_SETFONT, view.font as usize, 0);
            }
            ShowWindow(view.hwnd, SW_SHOW);
            SetForegroundWindow(view.hwnd);
            if !view.update(0, 0) {
                return Err(ERROR_NOT_READY);
            }
            UpdateWindow(view.hwnd);
            Ok(view)
        }
    }

    pub(super) fn update(&self, elapsed_ms: u64, completed: usize) -> bool {
        // SAFETY: pump on the creating thread only. A bounded batch ensures
        // the caller can keep checking the absolute trial deadline.
        unsafe {
            let mut msg = MSG::default();
            for _ in 0..64 {
                if PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                match msg.message {
                    WM_QUIT => return false,
                    WM_KEYDOWN if msg.wParam == VK_ESCAPE as usize => return false,
                    // Include side clicks targeting our child controls.
                    WM_XBUTTONDOWN | WM_XBUTTONUP | WM_XBUTTONDBLCLK => continue,
                    _ => {
                        DispatchMessageW(&msg);
                    }
                }
            }
            if GetForegroundWindow() != self.hwnd
                || GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != 0
            {
                return false;
            }
            let left = SECONDS.saturating_sub(elapsed_ms / 1000);
            if (left, completed) != self.shown.get() {
                let text: Vec<u16> =
                    format!("버튼 신호 확인     {completed}/3     ·     {left}초 남음")
                        .encode_utf16()
                        .chain([0])
                        .collect();
                if SetWindowTextW(self.countdown, text.as_ptr()) == 0 {
                    return false;
                }
                self.shown.set((left, completed));
            }
        }
        true
    }
}

impl Drop for MouseGuide {
    fn drop(&mut self) {
        // SAFETY: destroy children before their font; includes partial setup.
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            UnregisterClassW(self.class.lpszClassName, self.class.hInstance);
        }
    }
}

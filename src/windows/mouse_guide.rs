//! MX and desktop guide. Only the armed desktop phase permits deactivation. The caller owns the
//! deadline and pumps this window on the same thread as open and drop.
use crate::mx_repeat::Stage;
use std::cell::Cell;
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_GEN_FAILURE, ERROR_NOT_READY, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
        },
        Graphics::Gdi::{COLOR_BTNFACE, CreateFontW, DeleteObject, HFONT, UpdateWindow},
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE},
            WindowsAndMessaging::*,
        },
    },
    w,
};

pub(super) const SECONDS: u64 = 12;
const STOP: usize = 1;
const STOPPED: isize = 1;
const SHELL_TRANSITION: isize = 2;

enum Trial {
    Buttons,
    Temporary,
    Actions(u8),
    Desktop,
    Repeat(u8),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    Clicks(u64, usize),
    Repeat(u64, u8, Stage),
}

pub(super) struct MouseGuide {
    class: WNDCLASSW,
    hwnd: HWND,
    countdown: HWND,
    font: HFONT,
    heading_font: HFONT,
    desktop: bool,
    session_notifications: bool,
    shown: Cell<Option<Shown>>,
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: only our own top-level window uses this class. User data is
    // zero-initialized and stores only a state flag, never a pointer.
    unsafe {
        match msg {
            WM_CLOSE | WM_WTSSESSION_CHANGE | WM_QUERYENDSESSION => {}
            WM_ENDSESSION if wp != 0 => {}
            WM_COMMAND if wp == STOP => {}
            WM_ACTIVATE
                if wp as u16 == WA_INACTIVE as u16
                    && GetWindowLongPtrW(hwnd, GWLP_USERDATA) != SHELL_TRANSITION => {}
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
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, STOPPED);
    }
    isize::from(matches!(msg, WM_QUERYENDSESSION | WM_POWERBROADCAST))
}

impl MouseGuide {
    pub(super) fn open(initial: Option<u8>) -> Result<Self, u32> {
        Self::create(initial.map_or(Trial::Buttons, Trial::Actions))
    }

    /// Open only after verifying temporary reporting for all three buttons.
    pub(super) fn open_temp() -> Result<Self, u32> {
        Self::create(Trial::Temporary)
    }

    pub(super) fn open_desktop() -> Result<Self, u32> {
        Self::create(Trial::Desktop)
    }

    pub(super) fn open_repeat(initial: u8) -> Result<Self, u32> {
        Self::create(Trial::Repeat(initial))
    }

    fn create(trial: Trial) -> Result<Self, u32> {
        let desktop = matches!(trial, Trial::Desktop);
        let minimizable = desktop || matches!(trial, Trial::Actions(_));
        let repeat = matches!(trial, Trial::Repeat(_));
        let temporary = matches!(trial, Trial::Temporary);
        let (height, heading_height, label_y, label_height) = match trial {
            Trial::Desktop => (280, 40, 62, 112),
            Trial::Repeat(_) => (380, 80, 104, 168),
            _ => (380, 30, 52, 222),
        };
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
                heading_font: null_mut(),
                desktop,
                session_notifications: false,
                shown: Cell::new(None),
            };
            let instance = view.class.hInstance;
            view.hwnd = CreateWindowExW(
                if minimizable {
                    WS_EX_APPWINDOW
                } else {
                    WS_EX_TOPMOST
                },
                view.class.lpszClassName,
                match trial {
                    Trial::Buttons => w!("Glance  ·  MX Master 3S 버튼 신호 확인"),
                    Trial::Temporary => w!("Glance  ·  MX Master 3S 버튼 임시 전환과 복귀"),
                    Trial::Actions(_) => w!("Glance  ·  MX Master 3S 음량과 바탕화면"),
                    Trial::Desktop => w!("Glance  ·  바탕화면 전환 확인"),
                    Trial::Repeat(_) => w!("Glance  ·  MX Master 3S 음량 버튼 길게 누르기"),
                },
                WS_CAPTION
                    | WS_SYSMENU
                    | if minimizable {
                        WS_OVERLAPPED | WS_MINIMIZEBOX
                    } else {
                        WS_POPUP
                    },
                (GetSystemMetrics(SM_CXSCREEN) - 640) / 2,
                (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
                640,
                height,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if view.hwnd.is_null() {
                return Err(GetLastError());
            }
            if repeat || temporary || desktop {
                // Stop on session lock or disconnect, even when minimized.
                if WTSRegisterSessionNotification(view.hwnd, NOTIFY_FOR_THIS_SESSION) == 0 {
                    return Err(GetLastError());
                }
                view.session_notifications = true;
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
            view.countdown = child(
                w!("STATIC"),
                if desktop {
                    w!("마우스와 키보드에서 손을 떼 주세요.")
                } else {
                    w!("")
                },
                26,
                18,
                580,
                heading_height,
                0usize,
            )?;
            let label = child(
                w!("STATIC"),
                if desktop {
                    w!("약 1초 뒤 ‘바탕 화면 보기’ 버튼을 확인합니다.\r\n\
                        바탕화면이 확인되면 복귀를 한 번 요청합니다.\r\n\r\n\
                        창이 보이지 않을 때도 Esc를 길게 누르면 중단됩니다.")
                } else if repeat {
                    w!(
                        "포인터를 창 안에 두고 위 안내에 맞춰 한 번씩만 누르세요.\r\n\
                        ‘앞으로’ 안내가 뜰 때까지 다음 버튼을 누르지 마세요.\r\n\r\n\
                        음량은 최대 3단계(6%p) 내려가며 0이 될 수 있습니다.\r\n\
                        올릴 때는 시작 음량에서 멈춥니다.\r\n\
                        숫자가 멈춰도 1초쯤 지나면 버튼을 놓으세요."
                    )
                } else if temporary {
                    w!("세 버튼을 임시로 전환했습니다. 이 창을 앞에 두세요.\r\n\
                        포인터를 이 창 안에 놓고 아래 순서로 짧게 눌렀다 떼세요.\r\n\r\n\
                        1.  뒤로  (손목 쪽) 한 번\r\n\
                        2.  앞으로  (손끝 쪽) 한 번\r\n\
                        3.  엄지 받침  (납작한 부분) 한 번\r\n\r\n\
                        음량 조절과 Win+D는 실행하지 않습니다.\r\n\
                        세 번째 버튼을 놓으면 자동 종료됩니다. 복귀 결과를 기다리세요.")
                } else if matches!(trial, Trial::Actions(_)) {
                    w!("포인터를 창 안에 두고 1초 간격으로 짧게 눌렀다 떼세요.\r\n\
                        화면 하단의 Glance 음량 막대와 숫자를 확인하세요.\r\n\r\n\
                        1.  뒤로  (손목 쪽)    →    음량 내리기\r\n\
                        2.  앞으로  (손끝 쪽)    →    원래 음량 복원\r\n\
                        3.  엄지 받침    →    바탕화면 보기\r\n\
                        4.  바탕화면이 보이면 1초 후 엄지 받침 한 번 더\r\n\r\n\
                        창이 돌아오지 않으면 시험이 끝난 뒤 Win+D를 누르세요.")
                } else {
                    w!("포인터를 이 창 안에 두고 마우스를 움직이지 마세요.\r\n\
                    1초 간격으로 아래 버튼을 한 번씩 가볍게 눌렀다 떼세요.\r\n\r\n\
                    1.  뒤로  (손목 쪽)\r\n\
                    2.  앞으로  (손끝 쪽)\r\n\
                    3.  엄지 받침  (납작한 부분)\r\n\r\n\
                    3/3이 되면 아무것도 누르지 말고 기다리세요.\r\n\
                    Glance는 버튼 재지정, 음량 조절, Win+D를 실행하지 않습니다.")
                },
                26,
                label_y,
                580,
                label_height,
                0,
            )?;
            let stop = child(
                w!("BUTTON"),
                w!("시험 중단  (Esc)"),
                227,
                height - 100,
                170,
                40,
                STOP,
            )?;
            let font = |height, weight| {
                CreateFontW(
                    height,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    0,
                    0,
                    w!("Malgun Gothic"),
                )
            };
            view.font = font(-18, 500);
            if view.font.is_null() {
                return Err(ERROR_GEN_FAILURE);
            }
            let heading = if repeat || desktop {
                view.heading_font = font(-26, 600);
                if view.heading_font.is_null() {
                    return Err(ERROR_GEN_FAILURE);
                }
                view.heading_font
            } else {
                view.font
            };
            SendMessageW(view.countdown, WM_SETFONT, heading as usize, 0);
            for control in [label, stop] {
                SendMessageW(control, WM_SETFONT, view.font as usize, 0);
            }
            ShowWindow(view.hwnd, SW_SHOW);
            SetForegroundWindow(view.hwnd);
            if GetForegroundWindow() != view.hwnd
                || !match trial {
                    Trial::Buttons | Trial::Temporary => view.update(0, 0, None),
                    Trial::Actions(initial) => view.update(0, 0, Some(initial)),
                    Trial::Desktop => view.pump(),
                    Trial::Repeat(initial) => view.update_repeat(0, initial, Stage::Back),
                }
            {
                return Err(ERROR_NOT_READY);
            }
            UpdateWindow(view.hwnd);
            Ok(view)
        }
    }

    pub(super) fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub(super) fn arm_desktop(&self) -> bool {
        // SAFETY: same thread, never clear a sticky cancellation.
        unsafe {
            if GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != 0 {
                return false;
            }
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, SHELL_TRANSITION);
            GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) == SHELL_TRANSITION
        }
    }

    pub(super) fn pump(&self) -> bool {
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
            // A minimized guide no longer receives WM_KEYDOWN. Check only
            // the current Esc state during the standalone desktop trial.
            if self.desktop && GetAsyncKeyState(VK_ESCAPE.into()) < 0 {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, STOPPED);
            }
            GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != STOPPED
        }
    }

    pub(super) fn update(&self, elapsed_ms: u64, completed: usize, level: Option<u8>) -> bool {
        if !self.pump() {
            return false;
        }
        // SAFETY: window and child control live on this thread.
        unsafe {
            if level.is_none() && GetForegroundWindow() != self.hwnd {
                return false;
            }
            let duration = if level.is_some() {
                crate::mx_actions::SECONDS
            } else {
                SECONDS
            };
            let left = duration.saturating_sub(elapsed_ms / 1000);
            self.set_heading(Shown::Clicks(left, completed), || match level {
                Some(v) => format!("음량 {v}%     ·     {completed}/4     ·     {left}초 남음"),
                None => format!("버튼 신호 확인     {completed}/3     ·     {left}초 남음"),
            })
        }
    }

    pub(super) fn update_repeat(&self, elapsed_ms: u64, level: u8, stage: Stage) -> bool {
        // SAFETY: only the owning guide thread can accept repeat input.
        if !self.pump() || unsafe { GetForegroundWindow() } != self.hwnd {
            return false;
        }
        let left = crate::mx_repeat::SECONDS.saturating_sub(elapsed_ms / 1000);
        self.set_heading(Shown::Repeat(left, level, stage), || {
            let action = match stage {
                Stage::Back => "뒤로 버튼(손목 쪽)을 1초간 누르세요",
                Stage::Lowering => "1초가 지나면 뒤로 버튼을 놓으세요",
                Stage::Wait => "버튼을 모두 놓고 기다리세요",
                Stage::Forward => "앞으로 버튼(손끝 쪽)을 1초간 누르세요",
                Stage::Raising => "1초가 지나면 앞으로 버튼을 놓으세요",
                Stage::Checking => "반복이 멈췄는지 확인 중입니다",
                Stage::Done => "시험을 마쳤습니다",
            };
            format!("음량 {level}%     ·     {left}초 남음\r\n{action}")
        })
    }

    fn set_heading(&self, state: Shown, title: impl FnOnce() -> String) -> bool {
        if self.shown.get() == Some(state) {
            return true;
        }
        let text: Vec<u16> = title().encode_utf16().chain([0]).collect();
        // SAFETY: the child control and terminated text live through the call.
        if unsafe { SetWindowTextW(self.countdown, text.as_ptr()) } == 0 {
            return false;
        }
        self.shown.set(Some(state));
        true
    }
}

impl Drop for MouseGuide {
    fn drop(&mut self) {
        // SAFETY: destroy children before their font; includes partial setup.
        unsafe {
            if self.session_notifications {
                WTSUnRegisterSessionNotification(self.hwnd);
            }
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            if !self.heading_font.is_null() {
                DeleteObject(self.heading_font);
            }
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            UnregisterClassW(self.class.lpszClassName, self.class.hInstance);
        }
    }
}

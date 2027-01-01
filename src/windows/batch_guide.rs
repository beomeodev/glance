//! One native window for consent and cable or power changes. Wait only for
//! messages, with no device handles open while the user gets ready.
use crate::mx_batch::Kind;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_GEN_FAILURE, ERROR_INVALID_PARAMETER, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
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
            Input::KeyboardAndMouse::{
                GetDoubleClickTime, GetFocus, SetFocus, VK_ESCAPE, VK_RETURN, VK_SPACE, VK_TAB,
            },
            WindowsAndMessaging::*,
        },
    },
    w,
};

const NEXT: usize = 1;
const CANCEL: usize = 2;
const STOPPED: isize = 1;
const CLICKED: isize = 2;

pub(super) struct Guide {
    class: WNDCLASSW,
    hwnd: HWND,
    label: HWND,
    next: HWND,
    cancel: HWND,
    font: HFONT,
    registered: bool,
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: only this guide uses the class. Store a sticky cancellation
    // flag, never a pointer. Wake GetMessage even on synchronous delivery.
    unsafe {
        let state = match msg {
            WM_CLOSE | WM_WTSSESSION_CHANGE | WM_QUERYENDSESSION => STOPPED,
            WM_ENDSESSION if wp != 0 => STOPPED,
            WM_POWERBROADCAST if wp == PBT_APMSUSPEND as usize => STOPPED,
            WM_COMMAND if wp == CANCEL => STOPPED,
            WM_COMMAND if wp == NEXT && lp != 0 && lp as HWND == GetDlgItem(hwnd, NEXT as i32) => {
                CLICKED
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        };
        if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != STOPPED {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state);
            PostMessageW(hwnd, WM_NULL, 0, 0);
        }
    }
    isize::from(matches!(msg, WM_QUERYENDSESSION | WM_POWERBROADCAST))
}

impl Guide {
    pub(super) fn open() -> Result<Self, u32> {
        // SAFETY: static class and string literals. Drop releases the
        // controls, font and class on this same thread on every exit.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_BTNFACE + 1) as _,
                lpszClassName: w!("GlanceMxBatchGuide"),
                ..Default::default()
            };
            if class.hInstance.is_null() || RegisterClassW(&class) == 0 {
                return Err(GetLastError());
            }
            let mut guide = Self {
                class,
                hwnd: null_mut(),
                label: null_mut(),
                next: null_mut(),
                cancel: null_mut(),
                font: null_mut(),
                registered: false,
            };
            let instance = guide.class.hInstance;
            guide.hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                guide.class.lpszClassName,
                w!("Glance  ·  MX Master 3S 배터리와 버튼·휠 설정 확인"),
                WS_CAPTION | WS_SYSMENU | WS_POPUP,
                (GetSystemMetrics(SM_CXSCREEN) - 640) / 2,
                (GetSystemMetrics(SM_CYSCREEN) - 360) / 2,
                640,
                360,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if guide.hwnd.is_null()
                || WTSRegisterSessionNotification(guide.hwnd, NOTIFY_FOR_THIS_SESSION) == 0
            {
                return Err(GetLastError());
            }
            guide.registered = true;
            guide.font = CreateFontW(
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
            if guide.font.is_null() {
                return Err(ERROR_GEN_FAILURE);
            }
            let child = |kind, text, x, y, width, height, id: usize| {
                let control = CreateWindowExW(
                    0,
                    kind,
                    text,
                    WS_CHILD | WS_VISIBLE,
                    x,
                    y,
                    width,
                    height,
                    guide.hwnd,
                    id as HMENU,
                    instance,
                    null(),
                );
                if control.is_null() {
                    return Err(GetLastError());
                }
                SendMessageW(control, WM_SETFONT, guide.font as usize, 0);
                Ok(control)
            };
            guide.label = child(w!("STATIC"), w!(""), 26, 20, 580, 228, 0)?;
            guide.next = child(w!("BUTTON"), w!(""), 210, 254, 202, 42, NEXT)?;
            guide.cancel = child(w!("BUTTON"), w!("중단  (Esc)"), 430, 254, 162, 42, CANCEL)?;
            Ok(guide)
        }
    }

    pub(super) fn ready(&mut self, trial: Kind, step: usize) -> Result<bool, u32> {
        let (label, action) = match (trial, step) {
            (Kind::Cable, 1) => (
                w!(
                    "1 / 3     마우스에서 충전 케이블을 빼고 포인터를 움직여 보세요.\r\n\r\n\
                    Logi Options+는 종료하고 Bolt 수신기는 꽂아 두세요.\r\n\
                    충전 전, 연결 후, 분리 후의 배터리와 설정을 비교합니다.\r\n\r\n\
                    단계마다 Bolt C548은 최대 6회, MX Master 3S B034는\r\n\
                    최대 20회 조회합니다. 입력 전송과 설정 변경은 없습니다.\r\n\
                    포인터가 정상으로 움직이면 조회를 시작할까요?"
                ),
                w!("동의하고 시작"),
            ),
            (Kind::Cable, 2) => (
                w!("2 / 3     마우스에 USB-C 충전 케이블을 연결하세요.\r\n\r\n\
                    전원이 들어오는 충전 케이블을 사용하세요.\r\n\
                    Bolt 수신기는 그대로 두세요.\r\n\r\n\
                    3초 정도 기다린 뒤 ‘연결 완료’를 누르세요.\r\n\
                    배터리가 이미 가득 찼어도 진행할 수 있습니다."),
                w!("연결 완료  (Enter)"),
            ),
            (Kind::Cable, 3) => (
                w!("3 / 3     마우스에서 USB-C 충전 케이블을 빼세요.\r\n\r\n\
                    Bolt 수신기는 그대로 두세요.\r\n\r\n\
                    3초 정도 기다린 뒤 ‘분리 완료’를 누르세요.\r\n\
                    마지막 조회 후 결과가 콘솔에 표시됩니다."),
                w!("분리 완료  (Enter)"),
            ),
            (Kind::PowerCycle, 1) => (
                w!("1 / 2     다음 화면까지 마우스 전원을 켜 두세요.\r\n\
                    Logi Options+를 종료하고 충전 케이블을 빼세요.\r\n\
                    Bolt 수신기와 연결 채널은 그대로 두세요.\r\n\
                    전원을 끄면 버튼·휠의 임시 설정이 풀릴 수 있습니다.\r\n\r\n\
                    전원 전환 전후에 각각 Bolt C548은 최대 6회,\r\n\
                    MX Master 3S B034는 최대 20회 조회합니다.\r\n\
                    Glance는 입력을 보내거나 설정을 바꾸지 않습니다.\r\n\
                    포인터가 잘 움직이면 두 차례 조회에 동의하시겠어요?"),
                w!("동의하고 시작"),
            ),
            (Kind::PowerCycle, 2) => (
                w!("2 / 2     이제 마우스 바닥의 전원 스위치만 끄세요.\r\n\r\n\
                    5초 기다렸다가 마우스를 다시 켜세요.\r\n\
                    채널 버튼은 누르지 말고 Bolt 수신기는 꽂아 두세요.\r\n\
                    Logi Options+는 계속 꺼 두세요.\r\n\r\n\
                    포인터가 정상으로 움직일 때까지 기다린 뒤\r\n\
                    ‘다시 켰음’을 클릭하거나 Enter를 누르세요.\r\n\
                    중단하려면 Esc를 누르세요."),
                w!("다시 켰음  (Enter)"),
            ),
            _ => return Err(ERROR_INVALID_PARAMETER),
        };
        // SAFETY: owned controls and constant NUL-terminated text. The
        // first Enter defaults to cancel. Tab switches between the buttons.
        unsafe {
            if SetWindowTextW(self.label, label) == 0 || SetWindowTextW(self.next, action) == 0 {
                return Err(GetLastError());
            }
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
            SetFocus(if step == 1 { self.cancel } else { self.next });
            UpdateWindow(self.hwnd);
            let result = self.wait(trial, step);
            ShowWindow(self.hwnd, SW_HIDE);
            result
        }
    }

    fn wait(&self, trial: Kind, step: usize) -> Result<bool, u32> {
        // SAFETY: filter to the guide and its children on the creating thread.
        // A held key or a second click must not acknowledge the next phase.
        unsafe {
            let shown = Instant::now();
            // A minimum delay rejects an accidental early confirmation. Only
            // the user can attest to the switch position during this interval.
            let debounce = match trial {
                Kind::Cable => Duration::from_millis(GetDoubleClickTime().into()),
                Kind::PowerCycle => Duration::from_secs(5),
            };
            let mut msg = MSG::default();
            while !super::console::interrupted()
                && GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != STOPPED
            {
                match GetMessageW(&mut msg, self.hwnd, 0, 0) {
                    -1 => return Err(GetLastError()),
                    0 => return Ok(false),
                    _ => {}
                }
                let key = msg.wParam as u16;
                match msg.message {
                    WM_KEYDOWN if key == VK_ESCAPE => return Ok(false),
                    WM_KEYDOWN if msg.lParam & (1 << 30) != 0 => continue,
                    WM_KEYDOWN if key == VK_TAB => {
                        SetFocus(if GetFocus() == self.next {
                            self.cancel
                        } else {
                            self.next
                        });
                        continue;
                    }
                    WM_KEYDOWN if matches!(key, VK_RETURN | VK_SPACE) => {
                        if GetFocus() != self.next {
                            return Ok(false);
                        }
                    }
                    WM_NULL if GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) == CLICKED => {
                        SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                    }
                    _ => {
                        DispatchMessageW(&msg);
                        continue;
                    }
                }
                if (step == 1 || shown.elapsed() >= debounce) && GetForegroundWindow() == self.hwnd
                {
                    return Ok(!super::console::interrupted()
                        && GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != STOPPED);
                }
            }
            Ok(false)
        }
    }
}

impl Drop for Guide {
    fn drop(&mut self) {
        // SAFETY: release only resources created by this guide.
        unsafe {
            if self.registered {
                WTSUnRegisterSessionNotification(self.hwnd);
            }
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

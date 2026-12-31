//! One native, childless guide. The caller owns the trial clock and HID
//! stream. A deliberate app switch suspends input without closing the guide.
use crate::key_trial::{AppResult, Kind, View, WHEEL_TAG};
use std::{
    cell::Cell,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_NOT_READY, GetLastError, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN, VK_SPACE},
            WindowsAndMessaging::*,
        },
    },
    w,
};

const WIDTH: i32 = 690;
const HEIGHT: i32 = 416;
const APPS_HEIGHT: i32 = 366;
const TERMINAL_HEIGHT: i32 = 238;
// App slots are dense, but the "seen" bitmap always uses the physical key.
const APP_KEYS: [usize; 3] = [0, 1, 5];
const SHORTCUT_KEYS: [usize; 4] = [2, 3, 4, 6];

fn height(kind: Kind) -> i32 {
    match kind {
        Kind::Apps => APPS_HEIGHT,
        Kind::Terminal => TERMINAL_HEIGHT,
        Kind::Keys | Kind::Shortcuts => HEIGHT,
    }
}

#[derive(Default, Copy, Clone)]
struct Signals {
    kind: Kind,
    stopped: bool,
    finished: bool,
    epoch: u64,
    wheel: [u32; 2],
    rearm_visible: bool,
    left_down: bool,
    clicks: u64,
}

impl Signals {
    // Arm only after presenting the notice. A focus repaint between down
    // and up is harmless, but a new notice needs a fresh complete click.
    fn painted(&mut self, rearm: bool) {
        self.rearm_visible = self.kind == Kind::Shortcuts && rearm;
        self.left_down &= self.rearm_visible;
    }

    fn message(&mut self, msg: u32, wp: WPARAM, lp: LPARAM, extra: isize) -> Option<LRESULT> {
        match msg {
            WM_CLOSE | WM_WTSSESSION_CHANGE => self.stopped = true,
            WM_QUERYENDSESSION | WM_ENDSESSION if msg == WM_QUERYENDSESSION || wp != 0 => {
                self.stopped = true;
                return Some(1);
            }
            WM_POWERBROADCAST if wp == PBT_APMSUSPEND as usize => {
                self.stopped = true;
                return Some(1);
            }
            WM_ACTIVATE | WM_KILLFOCUS
                if msg == WM_KILLFOCUS || wp as u16 == WA_INACTIVE as u16 =>
            {
                self.epoch = self.epoch.wrapping_add(1);
                self.left_down = false;
                return None;
            }
            WM_CANCELMODE | WM_CAPTURECHANGED => {
                self.left_down = false;
                return None;
            }
            WM_LBUTTONDOWN if self.rearm_visible => {
                self.left_down = !self.stopped && !self.finished;
            }
            WM_LBUTTONUP if self.rearm_visible => {
                if self.left_down && !self.stopped && !self.finished {
                    self.clicks = self.clicks.wrapping_add(1);
                }
                self.left_down = false;
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if wp == VK_ESCAPE as usize => {
                // Esc dismisses transient Windows panels in the shortcut trial.
                if self.kind != Kind::Shortcuts {
                    self.stopped = true;
                }
            }
            // Both Enter keys have the same VK. Ignore a held confirmation key.
            WM_KEYDOWN if wp == VK_RETURN as usize && lp & (1 << 30) == 0 => self.finished = true,
            WM_MOUSEWHEEL => {
                let delta = (wp >> 16) as i16;
                if !self.stopped && !self.finished && extra == WHEEL_TAG && delta != 0 {
                    let count = &mut self.wheel[usize::from(delta > 0)];
                    *count = count.saturating_add(1);
                }
            }
            // Keep system menus and modal title-bar tracking out of the HID loop.
            WM_NCLBUTTONDOWN if wp == HTCLOSE as usize => self.stopped = true,
            WM_NCLBUTTONDOWN | WM_NCLBUTTONUP | WM_NCLBUTTONDBLCLK | WM_NCRBUTTONDOWN
            | WM_NCRBUTTONUP | WM_NCRBUTTONDBLCLK | WM_CONTEXTMENU => {}
            WM_SYSKEYDOWN | WM_SYSCHAR if wp == VK_SPACE as usize => {}
            WM_SYSCOMMAND
                if matches!(
                    wp as u32 & 0xfff0,
                    SC_MOVE
                        | SC_SIZE
                        | SC_MOUSEMENU
                        | SC_KEYMENU
                        | SC_HSCROLL
                        | SC_VSCROLL
                        | SC_CONTEXTHELP
                ) => {}
            _ => return None,
        }
        Some(0)
    }
}

// One registered class, one window on its creating thread. Never hold a
// borrow into the state across a Win32 call that may reenter the procedure.
thread_local! {
    static SIGNALS: Cell<Signals> = Cell::new(Signals::default());
    static VIEW: Cell<View> = Cell::new(View::default());
}

fn stop() {
    SIGNALS.set(Signals {
        stopped: true,
        ..SIGNALS.get()
    });
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        // SAFETY: match one BeginPaint and EndPaint for this window.
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let view = VIEW.get();
            if dc.is_null() || !paint(dc, view) {
                stop();
            } else {
                let mut signals = SIGNALS.get();
                signals.painted(view.rearm);
                SIGNALS.set(signals);
            }
            EndPaint(hwnd, &ps);
        }
        return 0;
    }
    // Esc and Enter are local guide controls. Discard a stale queued
    // message if the user has already switched away from the guide.
    if matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN)
        && matches!(wp as u16, VK_ESCAPE | VK_RETURN)
        && VIEW.get().kind == Kind::Terminal
        // SAFETY: compare borrowed handles without querying window content.
        && unsafe { GetForegroundWindow() } != hwnd
    {
        return 0;
    }
    // SAFETY: read the current thread's message tag only for vertical scroll.
    let extra = if msg == WM_MOUSEWHEEL {
        unsafe { GetMessageExtraInfo() }
    } else {
        0
    };
    let mut state = SIGNALS.get();
    let handled = state.message(msg, wp, lp, extra);
    SIGNALS.set(state);
    // SAFETY: pass through the original message, including focus processing.
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
}

pub(super) struct Guide {
    class: WNDCLASSW,
    hwnd: HWND,
    registered: bool,
}

impl Guide {
    pub(super) fn open(kind: Kind) -> Result<Self, u32> {
        // SAFETY: the class name, title and procedure have static lifetime.
        // The creating thread owns dispatch, WTS registration and teardown.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: w!("GlanceK100KeyGuide"),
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
            SIGNALS.set(Signals {
                kind,
                ..Signals::default()
            });
            VIEW.set(View {
                kind,
                ..View::default()
            });
            let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // Stay visible after an app switch. Do not reclaim foreground.
            let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
            let mut bounds = rect(0, 0, WIDTH, height(kind));
            if GetMonitorInfoW(monitor, &mut info) == 0
                || AdjustWindowRectEx(&mut bounds, style, 0, WS_EX_TOPMOST) == 0
            {
                return Err(GetLastError());
            }
            let area = info.rcWork;
            let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
            // Leave room below for the voice panel or the user's terminal.
            let center = (area.bottom - area.top - h) / 2;
            let offset = match kind {
                Kind::Shortcuts => center.clamp(0, 32),
                Kind::Terminal => center.clamp(0, 12),
                _ => center,
            };
            guide.hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                guide.class.lpszClassName,
                match kind {
                    Kind::Apps => w!("Glance  ·  K100 G1·G2·G6 앱 실행과 전환"),
                    Kind::Keys => w!("Glance  ·  K100 G키와 왼쪽 다이얼"),
                    Kind::Shortcuts => w!("Glance  ·  K100 Windows 단축키와 미디어 키"),
                    Kind::Terminal => w!("Glance  ·  Windows Terminal G키 확인"),
                },
                style,
                area.left + (area.right - area.left - w) / 2,
                area.top + offset,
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
            if UpdateWindow(guide.hwnd) == 0 || !guide.poll() {
                return Err(ERROR_NOT_READY);
            }
            Ok(guide)
        }
    }

    pub(super) fn poll(&self) -> bool {
        // Pump the installing thread's queue for the out-of-context
        // foreground callback. Other trials only need the guide window.
        let filter = if VIEW.get().kind == Kind::Terminal {
            null_mut()
        } else {
            self.hwnd
        };
        // SAFETY: local queue only. Do not translate keys into text.
        // Bound the backlog so it cannot delay cancellation or cleanup.
        unsafe {
            let mut msg = MSG::default();
            for _ in 0..128 {
                if PeekMessageW(&mut msg, filter, 0, 0, PM_REMOVE) == 0 {
                    return !SIGNALS.get().stopped;
                }
                if msg.message == WM_QUIT {
                    stop();
                    return false;
                }
                DispatchMessageW(&msg);
                if SIGNALS.get().stopped {
                    return false;
                }
            }
            if PeekMessageW(&mut msg, filter, 0, 0, PM_NOREMOVE) != 0 {
                stop();
            }
        }
        !SIGNALS.get().stopped
    }

    pub(super) fn active(&self) -> bool {
        // SAFETY: query only the owned window and current foreground handle.
        unsafe {
            IsWindowVisible(self.hwnd) != 0
                && IsIconic(self.hwnd) == 0
                && GetForegroundWindow() == self.hwnd
        }
    }

    pub(super) fn hwnd(&self) -> HWND {
        self.hwnd
    }
    pub(super) fn wheel(&self) -> [u32; 2] {
        SIGNALS.get().wheel
    }
    pub(super) fn clicks(&self) -> u64 {
        SIGNALS.get().clicks
    }
    pub(super) fn epoch(&self) -> u64 {
        SIGNALS.get().epoch
    }
    pub(super) fn finished(&self) -> bool {
        SIGNALS.get().finished
    }

    pub(super) fn show(&self, view: View) {
        if !SIGNALS.get().stopped && VIEW.replace(view) != view {
            // SAFETY: repaint only on a changed indication. No timer or
            // continuous invalidation is needed while waiting for input.
            unsafe {
                if InvalidateRect(self.hwnd, null(), 0) == 0 || UpdateWindow(self.hwnd) == 0 {
                    stop();
                }
            }
        }
    }
}

impl Drop for Guide {
    fn drop(&mut self) {
        // SAFETY: remove the session subscription before destroying the HWND.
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

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn prompts(v: View) -> (&'static str, &'static str) {
    if v.kind == Kind::Terminal {
        terminal_prompts(v)
    } else if v.kind == Kind::Shortcuts && v.rearm {
        (
            "패널을 닫은 뒤 Glance 안내창 안을 클릭하세요",
            "창이 뜨지 않았어도 클릭하세요. 음성 입력 중이면 마이크부터 끄세요.",
        )
    } else if v.kind == Kind::Apps && v.apps[1] == Some(AppResult::Opening) {
        (
            "새 터미널 창을 확인하고 있어요",
            "Windows 승인 창이 뜨면 직접 확인하세요. G2를 다시 누르지 마세요.",
        )
    } else if v.kind != Kind::Keys && v.away {
        (
            "Glance 안내창 안을 클릭해 주세요",
            "이 창에 돌아올 때까지 다른 앱에서 키를 누르지 마세요.",
        )
    } else if v.away {
        (
            "이 안내창 안을 클릭해 주세요",
            "다른 창에서는 시험을 멈춥니다. 돌아오면 남은 항목부터 계속하세요.",
        )
    } else if v.kind == Kind::Shortcuts && v.done {
        (
            "네 가지 키 입력 전송을 마쳤어요",
            "원래 조명과 입력이 돌아오는지 확인하세요.",
        )
    } else if v.done {
        (
            "입력을 모두 확인했어요",
            "이제 키에서 손을 떼세요. 원래 조명과 입력이 돌아오는지 확인하세요.",
        )
    } else if !v.listening {
        (
            "입력 준비 중입니다",
            "키에서 손을 떼고 포인터를 안내창 안에 두세요.",
        )
    } else if !v.ready {
        (
            "Shift만 한 번 눌렀다 놓으세요",
            "마우스 포인터는 이 창 안에 두세요. 준비가 끝나면 남은 항목을 확인하세요.",
        )
    } else if v.kind == Kind::Shortcuts {
        (
            "원하는 순서로 한 번씩 눌렀다 놓으세요",
            "매번 패널을 닫고 이 창을 클릭하세요. 마지막 입력 뒤에도 클릭해야 끝나요.",
        )
    } else if v.kind == Kind::Apps && v.apps.contains(&Some(AppResult::Opening)) {
        (
            "앱이 열릴 때까지 잠시 기다리세요",
            "앱이 바뀌면 Glance 안내창 안을 클릭한 뒤 계속하세요.",
        )
    } else if v.kind == Kind::Apps {
        let title = match APP_KEYS.map(|key| v.seen[key]) {
            [false, false, false] => "G1, G2, G6을 한 번씩 눌렀다 놓으세요",
            [false, ..] => "이제 G1을 한 번 눌렀다 놓으세요",
            [true, false, _] => "이제 G2를 한 번 눌렀다 놓으세요",
            [true, true, false] => "이제 G6을 한 번 눌렀다 놓으세요",
            [true, true, true] => "키에서 손을 떼고 잠시 기다리세요",
        };
        (
            title,
            "앱이 바뀔 때마다 Glance 안내창 안을 클릭한 뒤 계속하세요.",
        )
    } else {
        (
            "G키와 왼쪽 다이얼을 한 번씩 사용하세요",
            "포인터는 이 창 안에 두세요. G1과 G2로 앱이 바뀌면 이 창을 다시 클릭하세요.",
        )
    }
}

fn terminal_prompts(v: View) -> (&'static str, &'static str) {
    let complete = !v.seen[..6].contains(&false);
    if v.done {
        (
            "터미널과 일반 프로필을 확인했어요",
            "원래 조명과 입력이 돌아오는지 확인하세요.",
        )
    } else if v.away && (!v.listening || !v.ready || complete) {
        (
            "Glance 안내창 안을 클릭하세요",
            "지금은 키를 누르지 마세요. 이 창에 돌아오면 다음 안내가 나와요.",
        )
    } else if !v.listening {
        (
            "입력 준비 중입니다",
            "키에서 손을 떼고 이 창에서 기다리세요.",
        )
    } else if !v.ready {
        (
            "이 창에서 Shift만 한 번 눌렀다 놓으세요",
            "터미널을 클릭하라는 안내가 나올 때까지 기다리세요.",
        )
    } else if v.away && v.terminal {
        (
            "Windows Terminal 확인  ·  G1~G6을 한 번씩 누르세요",
            "순서는 자유예요. 터미널에 글자나 Enter를 입력하지 마세요.",
        )
    } else if v.away {
        (
            "터미널 미확인  ·  키를 누르지 마세요",
            "로컬 Windows Terminal 창을 클릭하고 확인 표시를 기다리세요.",
        )
    } else if complete {
        (
            "마지막으로 이 안내창에서 G1을 한 번 누르세요",
            "일반 프로필의 ChatGPT 동작을 미리보기로만 확인해요.",
        )
    } else {
        (
            "로컬 Windows Terminal 창을 클릭하세요",
            "실행기 창도 돼요. ‘Windows Terminal 확인’ 표시를 기다리세요.",
        )
    }
}

fn progress(v: View) -> (usize, usize) {
    let keys = match v.kind {
        Kind::Apps => &APP_KEYS[..],
        Kind::Shortcuts => &SHORTCUT_KEYS[..],
        Kind::Terminal => return (v.seen.into_iter().filter(|&key| key).count(), v.seen.len()),
        Kind::Keys => {
            let count = v
                .seen
                .into_iter()
                .chain(v.scroll)
                .filter(|&seen| seen)
                .count();
            return (count, v.seen.len() + v.scroll.len());
        }
    };
    (keys.iter().filter(|&&key| v.seen[key]).count(), keys.len())
}

fn app_label(status: Option<AppResult>) -> &'static str {
    match status {
        Some(AppResult::Focused) => "창 전환",
        Some(AppResult::Opening) => "실행 중",
        Some(AppResult::Opened) => "새 창 확인",
        Some(AppResult::Dispatched) => "실행 요청",
        Some(AppResult::Unavailable) => "등록 미확인",
        Some(AppResult::Unverified) => "전환 미확인",
        Some(AppResult::Missing) => "창 없음",
        Some(AppResult::Ambiguous) => "여러 창",
        Some(AppResult::Denied) => "전환 거부",
        Some(AppResult::Cancelled) => "전환 중단",
        None => "대기",
    }
}

// COLORREF values are BGR. Pair every color change with a visible text label.
const INK: u32 = 0x48301a;
const MUTED: u32 = 0x775d46;
const GREEN: u32 = 0x594f00;
const MINT: u32 = 0xebf7de;
const GRAY: u32 = 0xfaf6f1;
const GOLD: u32 = 0x135e8a;
const CREAM: u32 = 0xd9f3ff;
const WHITE: u32 = 0xffffff;

fn draw(dc: HDC, v: View) -> bool {
    // SAFETY: the caller owns this paint cycle. The stock brush is borrowed.
    // Restore the original font before deleting our own.
    unsafe {
        let font = CreateFontW(
            -17,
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
        let previous = SelectObject(dc, font);
        let brush = GetStockObject(DC_BRUSH);
        let fill = |r: RECT, color| {
            SetDCBrushColor(dc, color);
            FillRect(dc, &r, brush) != 0
        };
        let text = |mut r: RECT, s: &str, color, align| {
            let wide: Vec<_> = s.encode_utf16().collect();
            SetTextColor(dc, color);
            DrawTextW(
                dc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut r,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | align,
            ) != 0
        };
        let ok = !previous.is_null()
            && !brush.is_null()
            && SetBkMode(dc, TRANSPARENT as i32) != 0
            && draw_view(v, fill, text);
        if !previous.is_null() {
            SelectObject(dc, previous);
        }
        DeleteObject(font);
        ok
    }
}

fn draw_view(
    v: View,
    fill: impl Fn(RECT, u32) -> bool,
    text: impl Fn(RECT, &str, u32, u32) -> bool,
) -> bool {
    let (title, hint) = prompts(v);
    let (count, total) = progress(v);
    let height = height(v.kind);
    let unit = match v.kind {
        Kind::Shortcuts => "전송",
        Kind::Terminal => "확인",
        _ => "입력",
    };
    let header = if v.kind == Kind::Terminal
        && v.away
        && v.terminal
        && v.listening
        && v.ready
        && v.seen[..6].contains(&false)
    {
        GREEN
    } else if v.away || v.rearm {
        GOLD
    } else {
        INK
    };
    let mut ok = fill(rect(0, 0, WIDTH, height), WHITE)
        && fill(rect(0, 0, WIDTH, 54), header)
        && text(rect(22, 0, 550, 54), title, WHITE, DT_LEFT)
        && text(
            rect(550, 0, 668, 54),
            &format!("{unit}  {count} / {total}"),
            WHITE,
            DT_RIGHT,
        )
        && text(rect(22, 54, 668, 98), hint, INK, DT_LEFT);
    if v.kind == Kind::Terminal {
        return ok && draw_terminal(v, fill, text);
    }
    if v.kind == Kind::Shortcuts {
        return ok && draw_shortcuts(v, fill, text);
    }
    if v.kind == Kind::Apps {
        ok &= text(
            rect(22, 98, 668, 130),
            "G1은 ChatGPT 전환 또는 실행, G2는 터미널 기본 프로필로 새 창 열기",
            MUTED,
            DT_LEFT,
        );
    } else {
        ok &= text(
            rect(22, 98, 366, 130),
            "G키   ·   G1과 G2는 열려 있는 창만 전환",
            MUTED,
            DT_LEFT,
        ) && text(
            rect(386, 98, 668, 130),
            "왼쪽 다이얼   ·   양쪽으로 한 칸씩",
            MUTED,
            DT_LEFT,
        );
    }
    let keys = [
        "ChatGPT",
        "Windows Terminal",
        "영역 캡처",
        "클립보드 기록",
        "음성 입력",
        if v.kind == Kind::Apps {
            "Crown PWA"
        } else {
            "Crown"
        },
    ];

    let (indices, top, h, gap, right) = if v.kind == Kind::Apps {
        (&APP_KEYS[..], 138, 52, 8, 668)
    } else {
        (&[0, 1, 2, 3, 4, 5][..], 134, 35, 4, 366)
    };
    let status_left = if v.kind == Kind::Apps { 500 } else { 270 };
    for (row, &key) in indices.iter().enumerate() {
        let y = top + row as i32 * (h + gap);
        let app_row = v.kind == Kind::Apps || key < 2;
        let app = if app_row { v.apps[row] } else { None };
        let received = v.seen[key] || (v.kind == Kind::Apps && app.is_some());
        let (bg, fg, status) = if !received {
            (GRAY, MUTED, "대기")
        } else if app_row {
            if matches!(app, Some(AppResult::Focused | AppResult::Opened)) {
                (MINT, GREEN, app_label(app))
            } else {
                (CREAM, GOLD, app_label(app))
            }
        } else {
            (MINT, GREEN, "미리보기")
        };
        ok &= fill(rect(22, y, right, y + h), bg)
            && text(
                rect(22, y, 74, y + h),
                &format!("G{}", key + 1),
                fg,
                DT_CENTER,
            )
            && text(rect(78, y, status_left, y + h), keys[key], INK, DT_LEFT)
            && text(
                rect(status_left, y, right - 12, y + h),
                status,
                fg,
                DT_RIGHT,
            );
    }

    if v.kind == Kind::Keys {
        // The rail tracks the first received direction and recenters when
        // both tagged wheel messages have arrived, in either order.
        let offset = match v.scroll {
            [true, false] => 36,
            [false, true] => -36,
            _ => 0,
        };
        ok &= fill(rect(386, 134, 430, 286), GRAY)
            && fill(rect(405, 148, 411, 272), 0xddccbd)
            && fill(rect(396, 198 + offset, 420, 222 + offset), GREEN);
        for (i, name) in ["반시계 방향  ↑  위로", "시계 방향  ↓  아래로"]
            .into_iter()
            .enumerate()
        {
            let y = 134 + 78 * i as i32;
            let (bg, fg, status) = if v.scroll[1 - i] {
                (MINT, GREEN, "스크롤 확인")
            } else {
                (GRAY, MUTED, "대기")
            };
            ok &= fill(rect(434, y, 668, y + 74), bg)
                && text(rect(448, y + 7, 654, y + 37), name, INK, DT_LEFT)
                && text(rect(448, y + 37, 654, y + 67), status, fg, DT_LEFT);
        }
        let (bg, fg, status) = if v.seen[6] {
            (MINT, GREEN, "미리보기")
        } else {
            (GRAY, MUTED, "대기")
        };
        ok &= fill(rect(386, 290, 668, 364), bg)
            && text(
                rect(400, 297, 654, 327),
                "가운데 클릭 · 재생/일시정지",
                INK,
                DT_LEFT,
            )
            && text(rect(400, 327, 654, 357), status, fg, DT_LEFT);
    }
    let footer = if v.kind == Kind::Apps && v.apps[2] == Some(AppResult::Dispatched) {
        "Crown 창이 열렸는지 직접 확인하세요."
    } else if v.kind == Kind::Apps {
        "관리자 승인 창은 직접 확인하세요."
    } else {
        "G3~G6과 가운데 클릭은 미리보기만 합니다."
    };
    ok && text(rect(22, height - 48, 442, height), footer, MUTED, DT_LEFT)
        && text(
            rect(442, height - 48, 668, height),
            if v.kind == Kind::Apps && v.apps[1] == Some(AppResult::Opening) {
                "잠시 기다리세요"
            } else if v.away {
                "클릭한 뒤 계속"
            } else {
                "Enter 종료  ·  Esc 중단"
            },
            INK,
            DT_RIGHT,
        )
}

fn draw_terminal(
    v: View,
    fill: impl Fn(RECT, u32) -> bool,
    text: impl Fn(RECT, &str, u32, u32) -> bool,
) -> bool {
    if !text(
        rect(22, 98, 496, 128),
        "Windows Terminal  ·  동작 차단",
        MUTED,
        DT_LEFT,
    ) || !text(rect(510, 98, 668, 128), "Glance  ·  일반", MUTED, DT_CENTER)
    {
        return false;
    }
    for (i, seen) in v.seen.into_iter().enumerate() {
        // The last flag is a separate preview on return to Glance.
        let (left, right, key, result) = if i == 6 {
            (510, 668, 1, "미리보기")
        } else {
            let x = 22 + 80 * i as i32;
            (x, x + 74, i + 1, "무동작")
        };
        let (bg, fg, status) = if seen {
            (MINT, GREEN, result)
        } else {
            (GRAY, MUTED, "대기")
        };
        if !fill(rect(left, 130, right, 192), bg)
            || !text(
                rect(left, 130, right, 161),
                &format!("G{key}"),
                fg,
                DT_CENTER,
            )
            || !text(rect(left, 161, right, 192), status, fg, DT_CENTER)
        {
            return false;
        }
    }
    text(
        rect(22, 194, 387, TERMINAL_HEIGHT),
        "SSH 접속·co 실행·앱 실행·입력 전송 없음",
        MUTED,
        DT_LEFT,
    ) && text(
        rect(387, 194, 668, TERMINAL_HEIGHT),
        if v.away {
            "종료 키는 안내창에서만"
        } else {
            "이 창에서 Enter 종료 · Esc 중단"
        },
        INK,
        DT_RIGHT,
    )
}

fn draw_shortcuts(
    v: View,
    fill: impl Fn(RECT, u32) -> bool,
    text: impl Fn(RECT, &str, u32, u32) -> bool,
) -> bool {
    let rows = [
        (
            "G3",
            "영역 캡처  ·  Win+Shift+S",
            "영역을 선택하지 말고 Esc로 닫으세요.",
        ),
        (
            "G4",
            "클립보드 기록  ·  Win+V",
            "항목을 선택하지 말고 Esc로 닫으세요.",
        ),
        (
            "G5",
            "음성 입력  ·  Win+H",
            "마이크를 끄고 음성 창이나 입력란 경고를 닫으세요.",
        ),
        (
            "다이얼",
            "왼쪽 다이얼 가운데  ·  재생/일시정지",
            "돌리지 말고 가운데를 한 번만 누르세요.",
        ),
    ];
    for (row, (key, title, hint)) in rows.into_iter().enumerate() {
        let y = 98 + row as i32 * 58;
        let (bg, fg, status) = if v.seen[SHORTCUT_KEYS[row]] {
            (MINT, GREEN, "전송함")
        } else {
            (GRAY, MUTED, "대기")
        };
        let ok = fill(rect(22, y, 668, y + 54), bg)
            && text(rect(22, y, 112, y + 54), key, fg, DT_CENTER)
            && text(rect(116, y + 1, 576, y + 27), title, INK, DT_LEFT)
            && text(rect(116, y + 27, 576, y + 53), hint, MUTED, DT_LEFT)
            && text(rect(580, y, 668, y + 54), status, fg, DT_CENTER);
        if !ok {
            return false;
        }
    }
    let (bg, color, note) = if v.rearm {
        if SHORTCUT_KEYS.into_iter().all(|key| v.seen[key]) {
            (
                CREAM,
                GOLD,
                "마지막 단계  ·  이 창을 클릭하면 시험이 끝납니다",
            )
        } else {
            (CREAM, GOLD, "이 창을 클릭하면 다음 입력을 받을 수 있어요")
        }
    } else {
        (
            GRAY,
            MUTED,
            "전송 여부만 표시합니다. 실제 반응은 직접 확인하세요.",
        )
    };
    let footer = if v.away || v.rearm {
        "오른쪽 위 × 중단"
    } else {
        "이 창에서 Enter 종료  ·  오른쪽 위 × 중단"
    };
    fill(rect(22, 332, 668, 374), bg)
        && text(rect(22, 332, 668, 374), note, color, DT_CENTER)
        && text(
            rect(22, 374, 294, HEIGHT),
            "Esc로 캡처·클립보드 닫기",
            MUTED,
            DT_LEFT,
        )
        && text(rect(294, 374, 668, HEIGHT), footer, INK, DT_RIGHT)
}

unsafe fn paint(dc: HDC, v: View) -> bool {
    // SAFETY: compose a complete frame before presenting it. Release both
    // temporary GDI objects on every path and never delete a selected bitmap.
    unsafe {
        let buffer = CreateCompatibleDC(dc);
        if buffer.is_null() {
            return false;
        }
        let height = height(v.kind);
        let bitmap = CreateCompatibleBitmap(dc, WIDTH, height);
        if bitmap.is_null() {
            DeleteDC(buffer);
            return false;
        }
        let old = SelectObject(buffer, bitmap);
        let ok = !old.is_null()
            && draw(buffer, v)
            && BitBlt(dc, 0, 0, WIDTH, height, buffer, 0, 0, SRCCOPY) != 0;
        if !old.is_null() {
            SelectObject(buffer, old);
        }
        DeleteDC(buffer);
        DeleteObject(bitmap);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(v: View) -> Vec<String> {
        let result = std::cell::RefCell::new(Vec::new());
        let boxes = std::cell::RefCell::new(Vec::<RECT>::new());
        let inside = |r: RECT| {
            0 <= r.left
                && r.left < r.right
                && r.right <= WIDTH
                && 0 <= r.top
                && r.top < r.bottom
                && r.bottom <= height(v.kind)
        };
        assert!(draw_view(
            v,
            |r, _| inside(r),
            |r, label, _, _| {
                let mut boxes = boxes.borrow_mut();
                assert!(
                    boxes.iter().all(|other| {
                        r.right <= other.left
                            || r.left >= other.right
                            || r.bottom <= other.top
                            || r.top >= other.bottom
                    }),
                    "overlapping text for {label}"
                );
                boxes.push(r);
                result.borrow_mut().push(label.to_owned());
                inside(r)
            }
        ));
        result.into_inner()
    }

    #[test]
    fn terminal_guide_waits_for_readiness_and_a_verified_foreground() {
        let mut v = View {
            kind: Kind::Terminal,
            ..View::default()
        };
        assert!(prompts(v).0.contains("준비"));
        v.listening = true;
        assert!(prompts(v).0.contains("Shift"));
        v.away = true;
        for terminal in [false, true] {
            v.terminal = terminal;
            let view = labels(v).join("\n");
            assert!(view.contains("Glance 안내창 안을 클릭"));
            for hidden in ["Shift", "Enter 종료", "Esc 중단", "G1~G6"] {
                assert!(!view.contains(hidden));
            }
        }
        v.ready = true;
        v.terminal = false;
        assert!(prompts(v).0.contains("키를 누르지 마세요"));
        assert!(prompts(v).1.contains("Windows Terminal"));
        v.away = false;
        assert!(prompts(v).0.contains("Windows Terminal"));
        assert!(prompts(v).1.contains("기다리세요"));
        assert!(labels(v).join("\n").contains("Enter 종료"));
    }

    #[test]
    fn six_terminal_suppressions_precede_a_separate_guide_g1_preview() {
        let mut v = View {
            kind: Kind::Terminal,
            listening: true,
            ready: true,
            away: true,
            terminal: true,
            scroll: [true; 2],
            ..View::default()
        };
        for mask in 0u8..64 {
            v.seen = std::array::from_fn(|i| mask & (1 << i) != 0);
            let count = mask.count_ones() as usize;
            let view = labels(v).join("\n");
            assert_eq!(progress(v), (count, 7));
            assert_eq!(view.matches("무동작").count(), count);
            assert_eq!(view.matches("대기").count(), 7 - count);
            assert!(!view.contains("미리보기") && !view.contains("Enter 종료"));
            if count < 6 {
                assert!(prompts(v).0.contains("Windows Terminal 확인"));
                assert!(prompts(v).0.contains("G1~G6"));
                assert!(prompts(v).1.contains("Enter를 입력하지 마세요"));
            } else {
                assert!(prompts(v).0.contains("클릭"));
            }
        }
        v.terminal = false;
        v.away = false;
        assert!(prompts(v).0.contains("안내창에서 G1"));
        v.seen[6] = true;
        v.done = true;
        let view = labels(v).join("\n");
        assert!(view.contains("확인  7 / 7"));
        assert!(view.contains("G1\n무동작"));
        assert!(view.contains("G1\n미리보기"));
    }

    #[test]
    fn shortcuts_show_each_sent_key_and_require_a_final_click() {
        let mut v = View {
            kind: Kind::Shortcuts,
            seen: [true, true, false, false, false, true, false],
            scroll: [true; 2],
            ..View::default()
        };
        assert_eq!(progress(v), (0, 4));
        assert!(prompts(v).0.contains("준비"));
        v.listening = true;
        assert!(prompts(v).0.contains("Shift"));
        v.ready = true;
        let start = labels(v).join("\n");
        for shown in [
            "G3",
            "Win+Shift+S",
            "G4",
            "Win+V",
            "G5",
            "Win+H",
            "마이크를 끄고",
            "돌리지 말고",
            "Enter 종료",
        ] {
            assert!(start.contains(shown));
        }
        for hidden in ["G1", "G2", "G6", "스크롤", "미리보기", "Esc 중단"] {
            assert!(!start.contains(hidden));
        }
        for (n, key) in [6, 4, 2, 3].into_iter().enumerate() {
            v.seen[key] = true;
            v.rearm = true;
            assert_eq!(progress(v), (n + 1, 4));
            for away in [false, true] {
                v.away = away;
                let notice = labels(v).join("\n");
                assert_eq!(notice.matches("전송함").count(), n + 1);
                assert!(notice.contains("클릭"));
                assert!(!notice.contains("Enter"));
                assert_eq!(notice.contains("마지막 단계"), n == 3);
            }
            v.away = false;
            v.rearm = false;
        }
        v.done = true;
        assert!(labels(v).join("\n").contains("전송  4 / 4"));
    }

    #[test]
    fn shortcuts_click_requires_a_full_client_click_on_the_painted_notice() {
        let mut s = Signals {
            kind: Kind::Shortcuts,
            ..Signals::default()
        };
        s.message(WM_LBUTTONDOWN, 0, 0, 0);
        s.painted(true);
        s.message(WM_LBUTTONUP, 0, 0, 0);
        for msg in [WM_KILLFOCUS, WM_CANCELMODE, WM_CAPTURECHANGED] {
            s.message(WM_LBUTTONDOWN, 0, 0, 0);
            s.message(msg, 0, 0, 0);
            s.message(WM_LBUTTONUP, 0, 0, 0);
        }
        s.message(WM_LBUTTONDOWN, 0, 0, 0);
        s.painted(false);
        s.painted(true);
        s.message(WM_LBUTTONUP, 0, 0, 0);
        assert_eq!(s.clicks, 0);
        s.message(WM_LBUTTONDOWN, 0, 0, 0);
        s.painted(true);
        s.message(WM_LBUTTONUP, 0, 0, 0);
        s.message(WM_LBUTTONUP, 0, 0, 0);
        assert_eq!(s.clicks, 1);
        s.clicks = u64::MAX;
        s.message(WM_LBUTTONDOWN, 0, 0, 0);
        s.message(WM_LBUTTONUP, 0, 0, 0);
        assert_eq!(s.clicks, 0);
    }

    #[test]
    fn esc_can_dismiss_shortcut_panels_but_close_and_enter_are_still_terminal() {
        for kind in [Kind::Keys, Kind::Apps, Kind::Shortcuts, Kind::Terminal] {
            let mut s = Signals {
                kind,
                ..Signals::default()
            };
            for msg in [WM_KEYDOWN, WM_SYSKEYDOWN] {
                s.message(msg, VK_ESCAPE as usize, 0, 0);
                assert_eq!(s.stopped, kind != Kind::Shortcuts);
            }
            s.painted(true);
            s.message(WM_LBUTTONDOWN, 0, 0, 0);
            s.message(WM_LBUTTONUP, 0, 0, 0);
            assert_eq!(s.clicks, u64::from(kind == Kind::Shortcuts));
            s.message(WM_NCLBUTTONDOWN, HTCLOSE as usize, 0, 0);
            assert!(s.stopped);
        }
        let mut s = Signals {
            kind: Kind::Shortcuts,
            ..Signals::default()
        };
        s.message(WM_KEYDOWN, VK_RETURN as usize, 0, 0);
        assert!(s.finished);
    }

    #[test]
    fn app_guide_counts_and_draws_only_the_three_app_keys() {
        let mut v = View {
            kind: Kind::Apps,
            listening: true,
            ready: true,
            seen: [true; 7],
            apps: [
                Some(AppResult::Focused),
                Some(AppResult::Missing),
                Some(AppResult::Dispatched),
            ],
            scroll: [true; 2],
            ..View::default()
        };
        let compact = labels(v).join("\n");
        for label in [
            "입력  3 / 3",
            "G1",
            "ChatGPT",
            "창 전환",
            "G2",
            "Windows Terminal",
            "창 없음",
            "G6\nCrown PWA\n실행 요청",
            "Crown 창이 열렸는지 직접 확인하세요.",
        ] {
            assert!(compact.contains(label));
        }
        for other in [
            "G3",
            "G4",
            "G5",
            "다이얼",
            "클릭 · 재생",
            "미리보기",
            "스크롤",
            "새 창 확인",
        ] {
            assert!(!compact.contains(other));
        }
        assert!(compact.contains("터미널 기본 프로필로 새 창 열기"));
        v.kind = Kind::Keys;
        let full = labels(v).join("\n");
        assert!(!full.contains("실행 요청"));
        for label in [
            "입력  9 / 9",
            "열려 있는 창만 전환",
            "G6\nCrown\n미리보기",
            "G3~G6",
            "스크롤 확인",
            "왼쪽 다이얼",
            "재생/일시정지",
        ] {
            assert!(full.contains(label));
        }
    }

    #[test]
    fn pending_g2_keeps_uac_manual_and_waits_for_window_observation() {
        let mut v = View {
            kind: Kind::Apps,
            listening: true,
            ready: true,
            apps: [None, Some(AppResult::Opening), None],
            ..View::default()
        };
        for away in [false, true] {
            v.away = away;
            let view = labels(v).join("\n");
            assert!(view.contains("새 터미널 창을 확인"));
            assert!(view.contains("Windows 승인 창이 뜨면 직접 확인"));
            assert!(!view.contains("클릭") && !view.contains("Enter"));
        }
        v.apps[1] = Some(AppResult::Opened);
        assert!(prompts(v).0.contains("클릭"));
    }

    #[test]
    fn app_launch_and_verification_outcomes_are_distinct() {
        let mut v = View {
            kind: Kind::Apps,
            listening: true,
            ready: true,
            apps: [Some(AppResult::Opening), None, None],
            ..View::default()
        };
        assert!(prompts(v).0.contains("기다리세요"));
        assert!(labels(v).iter().any(|s| s == "실행 중"));
        v.seen[0] = true;
        for (result, expected) in [
            (AppResult::Opened, "새 창 확인"),
            (AppResult::Unavailable, "등록 미확인"),
            (AppResult::Unverified, "전환 미확인"),
        ] {
            v.apps[0] = Some(result);
            assert!(labels(v).iter().any(|s| s == expected));
        }
    }

    #[test]
    fn app_guide_waits_for_input_and_click_back_before_prompting_any_remaining_key() {
        let mut v = View {
            kind: Kind::Apps,
            // Neither G3..G5 nor any dial input counts towards the three apps.
            seen: [false, false, true, true, true, false, true],
            scroll: [true; 2],
            ..View::default()
        };
        assert!(prompts(v).0.contains("준비"));
        assert!(labels(v).join("\n").contains("관리자 승인 창은 직접 확인"));
        v.listening = true;
        assert!(prompts(v).0.contains("Shift"));
        v.ready = true;
        assert_eq!(progress(v), (0, 3));
        for (key, name) in [(0, "G1"), (1, "G2"), (5, "G6")] {
            v.seen = [true; 7];
            v.seen[key] = false;
            v.away = true;
            assert!(prompts(v).0.contains("Glance"));
            assert!(!labels(v).join("\n").contains("Enter"));
            v.away = false;
            assert!(prompts(v).0.contains(name));
            assert_eq!(progress(v), (2, 3));
        }
    }

    #[test]
    fn only_tagged_nonzero_wheels_are_counted_in_down_up_order() {
        let mut state = Signals::default();
        for (delta, extra) in [(120i16, 0), (0, WHEEL_TAG), (-120, WHEEL_TAG)] {
            state.message(WM_MOUSEWHEEL, (delta as u16 as usize) << 16 | 8, 0, extra);
        }
        assert_eq!(state.wheel, [1, 0]);
        state.message(WM_MOUSEWHEEL, 120 << 16, 0, WHEEL_TAG);
        assert_eq!(state.wheel, [1, 1]);
    }

    #[test]
    fn app_switch_invalidates_held_inputs_without_cancelling_the_guide() {
        assert!(prompts(View::default()).0.contains("준비"));
        assert!(
            prompts(View {
                listening: true,
                ..View::default()
            })
            .0
            .contains("Shift")
        );
        let mut state = Signals::default();
        state.message(WM_ACTIVATE, WA_INACTIVE as usize, 0, 0);
        state.message(WM_KILLFOCUS, 0, 0, 0);
        state.message(WM_ACTIVATE, WA_ACTIVE as usize, 0, 0);
        assert_eq!(state.epoch, 2);
        assert!(!state.stopped && !state.finished);
        assert!(
            prompts(View {
                away: true,
                ..View::default()
            })
            .0
            .contains("클릭")
        );
    }

    #[test]
    fn modal_title_bar_actions_are_consumed_but_close_still_stops() {
        let mut state = Signals::default();
        for command in [SC_SIZE, SC_MOVE, SC_MOUSEMENU, SC_KEYMENU, SC_CONTEXTHELP] {
            assert_eq!(
                state.message(WM_SYSCOMMAND, command as usize | 2, 0, 0),
                Some(0)
            );
        }
        for (msg, wp) in [
            (WM_NCLBUTTONDOWN, HTCAPTION as usize),
            (WM_NCRBUTTONDOWN, HTCAPTION as usize),
            (WM_SYSKEYDOWN, VK_SPACE as usize),
            (WM_CONTEXTMENU, 0),
        ] {
            assert_eq!(state.message(msg, wp, 0, 0), Some(0));
        }
        assert!(!state.stopped);
        state.message(WM_NCLBUTTONDOWN, HTCLOSE as usize, 0, 0);
        assert!(state.stopped);
    }

    #[test]
    fn enter_excludes_auto_repeat_and_stopping_is_sticky() {
        let mut state = Signals::default();
        state.message(WM_KEYDOWN, VK_RETURN as usize, 1 << 30, 0);
        assert!(!state.finished);
        state.message(WM_KEYDOWN, VK_RETURN as usize, 1 << 24, 0);
        assert!(state.finished && !state.stopped);
        for (msg, wp) in [
            (WM_CLOSE, 0),
            (WM_WTSSESSION_CHANGE, 0),
            (WM_QUERYENDSESSION, 0),
            (WM_KEYDOWN, VK_ESCAPE as usize),
            (WM_POWERBROADCAST, PBT_APMSUSPEND as usize),
        ] {
            let mut s = Signals::default();
            s.message(msg, wp, 0, 0);
            s.message(WM_MOUSEWHEEL, 120 << 16, 0, WHEEL_TAG);
            assert!(s.stopped);
            assert_eq!(s.wheel, [0, 0]);
        }
    }
}

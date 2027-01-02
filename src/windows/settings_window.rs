//! One on-demand settings form. All controls and GDI resources belong to
//! this thread. Window messages never carry Rust references or run file I/O.
use crate::{
    config::Config,
    settings_cycle::CYCLES,
    settings_trial::{ACTIONS, Draft},
};
use std::{
    cell::Cell,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_GEN_FAILURE, ERROR_INVALID_DATA, ERROR_INVALID_PARAMETER, ERROR_TIMEOUT,
            GetLastError, HWND, LPARAM, LRESULT, RECT, S_OK, WAIT_FAILED, WPARAM,
        },
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::*,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::*,
            Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_RETURN},
            WindowsAndMessaging::*,
        },
    },
    w,
};

const WIDTH: i32 = 680;
const HEIGHT: i32 = 468;
const STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
const EX: u32 = WS_EX_APPWINDOW | WS_EX_CONTROLPARENT;
// EM_SETLIMITTEXT in WinUser.h. The controls module isn't required otherwise.
const LIMIT_TEXT: u32 = 0x00c5;
const FIRST: i32 = 10;
const IDLE: i32 = FIRST + 2;
const G1: i32 = 20;
const ID_SAVE: usize = IDOK as usize;
const ID_CANCEL: usize = IDCANCEL as usize;
// These button IDs double as percentages, outside the ordinary form's ID range.
const PRESETS: [i32; 2] = [30, 80];

pub(super) enum Outcome {
    Saved,
    Cancelled { changed: bool },
    Interrupted,
}

#[derive(Clone, Copy)]
pub(super) enum LightingMode {
    Trial,
    Resident,
}

#[derive(Default, Clone, Copy)]
enum Mode {
    #[default]
    Preview,
    Tune,
    Resident,
    Pilot,
    Instance {
        received: bool,
    },
    Cycle {
        index: usize,
    },
}

impl Mode {
    fn size(self) -> (i32, i32) {
        match self {
            Self::Pilot => (480, 244),
            Self::Resident => (480, 444),
            _ => (WIDTH, HEIGHT),
        }
    }

    fn has_presets(self) -> bool {
        matches!(self, Self::Pilot | Self::Resident)
    }

    fn automatic(self) -> bool {
        matches!(self, Self::Instance { .. } | Self::Cycle { .. })
    }

    fn palette(self, draft: &Draft, config: &Config) -> Option<[[u8; 3]; 3]> {
        match self {
            Self::Pilot | Self::Resident => None,
            _ => draft.preview(config),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Action {
    #[default]
    Idle,
    Refresh,
    Preset(u8),
    Save,
    Cancel,
    Stop,
}

#[derive(Default, Clone, Copy)]
struct View {
    mode: Mode,
    dpi: i32,
    colors: Option<[[u8; 3]; 3]>,
    error: Option<&'static str>,
}

thread_local! {
    static VIEW: Cell<View> = Cell::new(View::default());
    static EVENT: Cell<Action> = const { Cell::new(Action::Idle) };
}

fn signal(next: Action) {
    if next == Action::Save && VIEW.get().mode.automatic() {
        return;
    }
    // A synchronous notification can arrive during message dispatch.
    // Never let a late edit or click overwrite a cancellation.
    let current = EVENT.get();
    if current == Action::Idle
        || current == Action::Refresh
        || next == Action::Stop
        || next == Action::Cancel && current != Action::Stop
    {
        EVENT.set(next);
    }
}

fn shortcut(key: u16, control: i32, dropped: bool) -> Option<Action> {
    if dropped {
        return None;
    }
    match key {
        VK_ESCAPE => Some(Action::Cancel),
        VK_RETURN if control == IDCANCEL => Some(Action::Cancel),
        VK_RETURN if PRESETS.contains(&control) => Some(Action::Preset(control as u8)),
        VK_RETURN => Some(Action::Save),
        _ => None,
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: only the current settings window uses this class. No
    // controls or pointers supplied by a notification are dereferenced.
    unsafe {
        match msg {
            WM_CLOSE => signal(Action::Cancel),
            WM_DESTROY => signal(Action::Stop),
            WM_QUERYENDSESSION | WM_ENDSESSION => {
                signal(Action::Stop);
                return 1;
            }
            WM_COMMAND => {
                let id = wp & 0xffff;
                let notice = (wp >> 16) as u32;
                match (id, notice) {
                    (ID_CANCEL, BN_CLICKED) => signal(Action::Cancel),
                    (ID_SAVE, BN_CLICKED) if lp != 0 && lp as HWND == GetDlgItem(hwnd, IDOK) => {
                        signal(Action::Save)
                    }
                    (_, BN_CLICKED)
                        if VIEW.get().mode.has_presets()
                            && PRESETS.contains(&(id as i32))
                            && lp != 0
                            && lp as HWND == GetDlgItem(hwnd, id as i32) =>
                    {
                        signal(Action::Preset(id as u8))
                    }
                    (_, EN_CHANGE | CBN_SELCHANGE | BN_CLICKED) => signal(Action::Refresh),
                    _ => {}
                }
            }
            WM_CTLCOLORSTATIC => {
                SetTextColor(wp as HDC, GetSysColor(COLOR_WINDOWTEXT));
                SetBkColor(wp as HDC, GetSysColor(COLOR_WINDOW));
                return GetSysColorBrush(COLOR_WINDOW) as LRESULT;
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                if dc.is_null() || !draw(dc, VIEW.get()) {
                    signal(Action::Stop);
                }
                EndPaint(hwnd, &ps);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    0
}

// Keep a fixed client layout at the system DPI. Windows handles bitmap
// scaling if the user moves the form to a monitor with a different DPI.
struct Awareness(DPI_AWARENESS_CONTEXT);

impl Awareness {
    fn system() -> Result<Self, u32> {
        // SAFETY: context change is confined to this thread and scoped to one form.
        let old = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE) };
        if old.is_null() {
            return Err(unsafe { GetLastError() });
        }
        Ok(Self(old))
    }
}

impl Drop for Awareness {
    fn drop(&mut self) {
        // SAFETY: restore the previous context on the same thread.
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

struct Window {
    class: WNDCLASSW,
    hwnd: HWND,
    font: HFONT,
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: controls retain their font until the parent is destroyed.
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            UnregisterClassW(self.class.lpszClassName, self.class.hInstance);
        }
        VIEW.set(View::default());
        EVENT.set(Action::Idle);
    }
}

fn scale(dpi: i32, value: i32) -> i32 {
    (dpi * value + 48) / 96
}

fn font(dpi: i32, size: i32, weight: i32) -> HFONT {
    // SAFETY: static font name. The caller must release the returned font.
    unsafe {
        CreateFontW(
            -scale(dpi, size),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            0,
            0,
            CLEARTYPE_QUALITY.into(),
            0,
            w!("Malgun Gothic"),
        )
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn pilot_draft(original: &Draft, brightness: String) -> Draft {
    Draft {
        brightness,
        ..original.clone()
    }
}

impl Window {
    fn create(mode: Mode, config: &Config, draft: &Draft) -> Result<Self, u32> {
        // SAFETY: the work area is local, the class and procedure are static,
        // and partial constructions are cleaned up through Drop.
        unsafe {
            let mut work = RECT::default();
            let dpi = GetDpiForSystem();
            if dpi == 0 || SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut work).cast(), 0) == 0
            {
                return Err(GetLastError());
            }
            let mut frame = RECT::default();
            if AdjustWindowRectExForDpi(&mut frame, STYLE, 0, EX, dpi) == 0 {
                return Err(GetLastError());
            }
            let (width, height) = (work.right - work.left, work.bottom - work.top);
            let (dw, dh) = (frame.right - frame.left, frame.bottom - frame.top);
            let (client_w, client_h) = mode.size();
            let dpi = (dpi as i32)
                .min((width - dw) * 96 / client_w)
                .min((height - dh) * 96 / client_h);
            if dpi <= 0 {
                return Err(ERROR_GEN_FAILURE);
            }
            let (w, h) = (scale(dpi, client_w) + dw, scale(dpi, client_h) + dh);
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: w!("GlanceSettings"),
                ..Default::default()
            };
            if class.hInstance.is_null() || class.hCursor.is_null() || RegisterClassW(&class) == 0 {
                return Err(GetLastError());
            }
            let mut window = Self {
                class,
                hwnd: null_mut(),
                font: font(dpi, 15, 400),
            };
            if window.font.is_null() {
                return Err(ERROR_GEN_FAILURE);
            }
            EVENT.set(Action::Idle);
            VIEW.set(View {
                mode,
                dpi,
                colors: mode.palette(draft, config),
                error: None,
            });
            window.hwnd = CreateWindowExW(
                EX,
                window.class.lpszClassName,
                match mode {
                    Mode::Preview => w!("Glance  ·  설정 미리보기"),
                    Mode::Tune => w!("Glance  ·  K100 밝기 조절"),
                    Mode::Resident => w!("Glance  ·  키보드 조명"),
                    Mode::Pilot => w!("Glance  ·  K100 임시 밝기 조절"),
                    Mode::Instance { .. } => w!("Glance  ·  중복 실행 확인"),
                    Mode::Cycle { .. } => w!("Glance  ·  설정 창 반복 확인"),
                },
                STYLE,
                work.left + (width - w) / 2,
                work.top + (height - h) / 2,
                w,
                h,
                null_mut(),
                null_mut(),
                window.class.hInstance,
                null(),
            );
            if window.hwnd.is_null() {
                return Err(GetLastError());
            }
            window.controls(draft, dpi, mode)?;
            ShowWindow(
                window.hwnd,
                if matches!(mode, Mode::Cycle { .. }) {
                    SW_SHOWNOACTIVATE
                } else {
                    SW_SHOW
                },
            );
            if !mode.automatic() {
                SetForegroundWindow(window.hwnd);
                SetFocus(GetDlgItem(window.hwnd, FIRST));
            }
            UpdateWindow(window.hwnd);
            Ok(window)
        }
    }

    fn controls(&self, draft: &Draft, dpi: i32, mode: Mode) -> Result<(), u32> {
        // SAFETY: each child is owned by this form. Input strings remain
        // valid for the synchronous call. The form font outlives all controls.
        unsafe {
            let field_style = if matches!(mode, Mode::Instance { .. }) {
                WS_DISABLED
            } else {
                WS_TABSTOP
            };
            let child = |kind, text: &str, style, id: i32, bounds: [i32; 4]| {
                let [x, y, w, h] = bounds.map(|v| scale(dpi, v));
                let ex = if (FIRST..FIRST + 6).contains(&id) && id != IDLE {
                    WS_EX_CLIENTEDGE
                } else {
                    0
                };
                let hwnd = CreateWindowExW(
                    ex,
                    kind,
                    wide(text).as_ptr(),
                    WS_CHILD | WS_VISIBLE | style,
                    x,
                    y,
                    w,
                    h,
                    self.hwnd,
                    id as HMENU,
                    self.class.hInstance,
                    null(),
                );
                if hwnd.is_null() {
                    return Err(GetLastError());
                }
                SendMessageW(hwnd, WM_SETFONT, self.font as usize, 0);
                Ok(hwnd)
            };
            if matches!(mode, Mode::Pilot) {
                child(w!("STATIC"), "전체 밝기", 0, 0, [26, 102, 82, 26])?;
                let field = child(
                    w!("EDIT"),
                    &draft.brightness,
                    WS_TABSTOP | (ES_NUMBER | ES_RIGHT | ES_AUTOHSCROLL) as u32,
                    FIRST,
                    [114, 98, 82, 28],
                )?;
                SendMessageW(field, LIMIT_TEXT, 24, 0);
                child(w!("STATIC"), "%", 0, 0, [206, 102, 26, 26])?;
                for (i, pct) in PRESETS.into_iter().enumerate() {
                    child(
                        w!("BUTTON"),
                        &format!("{pct}%"),
                        WS_TABSTOP,
                        pct,
                        [254 + i as i32 * 106, 95, 94, 34],
                    )?;
                }
                child(
                    w!("BUTTON"),
                    "적용",
                    WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
                    IDOK,
                    [360, 195, 94, 34],
                )?;
                child(
                    w!("BUTTON"),
                    "취소",
                    WS_TABSTOP,
                    IDCANCEL,
                    [254, 195, 94, 34],
                )?;
                return Ok(());
            }
            let resident = matches!(mode, Mode::Resident);
            let white = if resident {
                "측면·다이얼 백색 밝기"
            } else {
                "미할당 백색 강도"
            };
            for (i, (name, value, unit)) in [
                ("전체 밝기", draft.brightness.as_str(), "%"),
                (white, &draft.white, "%"),
                ("유휴 시 조명 절전", "", ""),
                ("감광 시작 시간", &draft.dim_seconds, "초"),
                ("감광 시 상대 밝기", &draft.dim_factor, "%"),
                ("소등 시작 시간", &draft.off_seconds, "초"),
            ]
            .into_iter()
            .enumerate()
            {
                let id = FIRST + i as i32;
                let y = if resident {
                    [101, 139, 200, 238, 276, 314][i]
                } else {
                    132 + 38 * i as i32
                };
                if id == IDLE {
                    let check = child(
                        w!("BUTTON"),
                        name,
                        field_style | BS_AUTOCHECKBOX as u32,
                        id,
                        [26, y, 270, 26],
                    )?;
                    SendMessageW(check, BM_SETCHECK, usize::from(draft.idle), 0);
                } else {
                    child(w!("STATIC"), name, 0, 0, [26, y + 3, 162, 24])?;
                    let field = child(
                        w!("EDIT"),
                        value,
                        field_style | (ES_NUMBER | ES_RIGHT | ES_AUTOHSCROLL) as u32,
                        id,
                        [196, y, 86, 26],
                    )?;
                    SendMessageW(field, LIMIT_TEXT, 24, 0);
                    child(w!("STATIC"), unit, 0, 0, [292, y + 3, 28, 24])?;
                    if resident && id == FIRST {
                        for (j, pct) in PRESETS.into_iter().enumerate() {
                            child(
                                w!("BUTTON"),
                                &format!("{pct}%"),
                                WS_TABSTOP,
                                pct,
                                [318 + j as i32 * 72, y - 2, 64, 30],
                            )?;
                        }
                    }
                }
            }
            if resident {
                child(w!("STATIC"), "전체 밝기 기준", 0, 0, [322, 142, 132, 24])?;
                child(
                    w!("BUTTON"),
                    "저장",
                    WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
                    IDOK,
                    [360, 395, 94, 34],
                )?;
                child(
                    w!("BUTTON"),
                    "취소",
                    WS_TABSTOP,
                    IDCANCEL,
                    [254, 395, 94, 34],
                )?;
                return Ok(());
            }
            for (i, &selected) in draft.normal.iter().enumerate() {
                let y = 132 + 38 * i as i32;
                child(
                    w!("STATIC"),
                    &format!("G{}", i + 1),
                    0,
                    0,
                    [366, y + 3, 42, 24],
                )?;
                let combo = child(
                    w!("COMBOBOX"),
                    "",
                    field_style | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
                    G1 + i as i32,
                    [410, y, 244, 234],
                )?;
                for (index, label) in ACTIONS.iter().enumerate() {
                    if SendMessageW(combo, CB_ADDSTRING, 0, wide(label).as_ptr() as LPARAM)
                        != index as isize
                    {
                        return Err(ERROR_GEN_FAILURE);
                    }
                }
                if SendMessageW(combo, CB_SETCURSEL, selected, 0) != selected as isize {
                    return Err(ERROR_GEN_FAILURE);
                }
            }
            if mode.automatic() {
                child(
                    w!("BUTTON"),
                    if matches!(mode, Mode::Cycle { .. }) {
                        "중단"
                    } else {
                        "닫기"
                    },
                    WS_TABSTOP,
                    IDCANCEL,
                    [552, 418, 102, 34],
                )?;
            } else {
                child(
                    w!("BUTTON"),
                    "저장",
                    WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
                    IDOK,
                    [552, 418, 102, 34],
                )?;
                child(
                    w!("BUTTON"),
                    "취소",
                    WS_TABSTOP,
                    IDCANCEL,
                    [444, 418, 96, 34],
                )?;
            }
        }
        Ok(())
    }

    fn set_brightness(&self, value: u8) -> Result<(), u32> {
        let text = wide(&value.to_string());
        // SAFETY: this form owns the field. SetWindowTextW copies the
        // terminated text synchronously and does not generate key input.
        unsafe {
            let field = GetDlgItem(self.hwnd, FIRST);
            if field.is_null() || SetWindowTextW(field, text.as_ptr()) == 0 {
                return Err(ERROR_GEN_FAILURE);
            }
        }
        Ok(())
    }

    fn read(&self, original: &Draft) -> Result<Draft, u32> {
        // SAFETY: read only known fields in the app's own form. Never accept
        // truncated text, a missing control or an invalid combo selection.
        unsafe {
            let control = |id| {
                let hwnd = GetDlgItem(self.hwnd, id);
                if hwnd.is_null() {
                    Err(ERROR_GEN_FAILURE)
                } else {
                    Ok(hwnd)
                }
            };
            let number = |id| {
                let mut buf = [0u16; 25];
                let field = control(id)?;
                let length = GetWindowTextLengthW(field);
                let n = GetWindowTextW(field, buf.as_mut_ptr(), buf.len() as i32);
                if n != length || n < 0 || n as usize >= buf.len() {
                    return Err(ERROR_GEN_FAILURE);
                }
                String::from_utf16(&buf[..n as usize]).map_err(|_| ERROR_GEN_FAILURE)
            };
            if matches!(VIEW.get().mode, Mode::Pilot) {
                return Ok(pilot_draft(original, number(FIRST)?));
            }
            let mut normal = original.normal;
            if !matches!(VIEW.get().mode, Mode::Resident) {
                for (i, selection) in normal.iter_mut().enumerate() {
                    *selection = SendMessageW(control(G1 + i as i32)?, CB_GETCURSEL, 0, 0) as usize;
                    if *selection >= ACTIONS.len() {
                        return Err(ERROR_GEN_FAILURE);
                    }
                }
            }
            Ok(Draft {
                brightness: number(FIRST)?,
                white: number(FIRST + 1)?,
                idle: SendMessageW(control(IDLE)?, BM_GETCHECK, 0, 0) == 1,
                dim_seconds: number(FIRST + 3)?,
                dim_factor: number(FIRST + 4)?,
                off_seconds: number(FIRST + 5)?,
                normal,
            })
        }
    }

    fn visible(&self) -> bool {
        let mut cloaked = 0u32;
        // SAFETY: query only this form. DWMWA_CLOAKED writes one DWORD.
        unsafe {
            IsWindowVisible(self.hwnd) != 0
                && IsIconic(self.hwnd) == 0
                && DwmGetWindowAttribute(
                    self.hwnd,
                    DWMWA_CLOAKED as u32,
                    (&raw mut cloaked).cast(),
                    size_of::<u32>() as u32,
                ) == S_OK
                && cloaked == 0
        }
    }

    fn present(&self) -> Result<(), u32> {
        // SAFETY: restore the original form in place. No focus request,
        // replacement controls or reload of partially edited settings.
        unsafe {
            if IsIconic(self.hwnd) != 0 {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            if SetWindowPos(
                self.hwnd,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            ) == 0
            {
                return Err(GetLastError());
            }
        }
        Ok(())
    }

    fn wait(&self, timeout_ms: u32) -> Result<Action, u32> {
        // SAFETY: dispatch only our UI thread's messages. Wake periodically
        // to check for a launch request, interruption or deadline.
        unsafe {
            if EVENT.get() == Action::Idle
                && MsgWaitForMultipleObjectsEx(
                    0,
                    null(),
                    timeout_ms,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                ) == WAIT_FAILED
            {
                return Err(GetLastError());
            }
            let mut msg = MSG::default();
            for _ in 0..64 {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if msg.message == WM_QUIT {
                    return Ok(Action::Stop);
                }
                if msg.message == WM_KEYDOWN
                    && msg.hwnd == self.hwnd
                    && msg.wParam == VK_ESCAPE as usize
                    && (VIEW.get().mode.automatic() || VIEW.get().mode.has_presets())
                {
                    signal(Action::Cancel);
                    break;
                }
                if msg.message == WM_KEYDOWN && IsChild(self.hwnd, msg.hwnd) != 0 {
                    let id = GetDlgCtrlID(msg.hwnd);
                    let dropped = (G1..G1 + 6).contains(&id)
                        && SendMessageW(msg.hwnd, CB_GETDROPPEDSTATE, 0, 0) != 0;
                    if let Some(action) = shortcut(msg.wParam as u16, id, dropped) {
                        // Enter/Esc select or dismiss a dropped combo first.
                        // Holding the key must not then submit the form.
                        if msg.lParam & (1 << 30) == 0 {
                            signal(action);
                            break;
                        }
                        continue;
                    }
                }
                if IsDialogMessageW(self.hwnd, &msg) == 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if !matches!(EVENT.get(), Action::Idle | Action::Refresh) {
                    break;
                }
            }
        }
        Ok(EVENT.replace(Action::Idle))
    }

    fn closed(&self, stop: &impl Fn() -> bool, wait_ms: u32) -> Result<bool, u32> {
        if stop() {
            return Ok(true);
        }
        Ok(matches!(self.wait(wait_ms)?, Action::Stop | Action::Cancel) || stop())
    }

    // Creation and restoration can precede a compositor update.
    fn wait_visible(&self, stop: &impl Fn() -> bool) -> Result<bool, u32> {
        let until = Instant::now() + Duration::from_millis(750);
        if self.closed(stop, 0)? {
            return Ok(false);
        }
        while !self.visible() {
            if Instant::now() >= until {
                return Err(ERROR_TIMEOUT);
            }
            if self.closed(stop, 40)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn exchange(
        &self,
        stop: &impl Fn() -> bool,
        shown: impl FnOnce() -> Result<(), u32>,
        mut request: impl FnMut() -> Result<bool, u32>,
    ) -> Result<bool, u32> {
        if !self.wait_visible(stop)? {
            return Ok(false);
        }
        shown()?;
        loop {
            if self.closed(stop, 50)? {
                return Ok(false);
            }
            if request()? {
                break;
            }
        }
        if self.closed(stop, 0)? {
            return Ok(false);
        }
        self.present()?;
        self.wait_visible(stop)
    }

    fn finish(self) -> Result<bool, u32> {
        let handle = self.hwnd;
        drop(self);
        // SAFETY: only query whether our former handle still names a live
        // window. Never act on a stale handle.
        if unsafe { IsWindow(handle) } != 0 {
            return Err(ERROR_GEN_FAILURE);
        }
        Ok(true)
    }

    fn refresh(
        &self,
        config: &Config,
        draft: &Draft,
        error: Option<&'static str>,
    ) -> Result<(), u32> {
        let old = VIEW.get();
        let colors = old.mode.palette(draft, config);
        if old.colors != colors || old.error != error {
            VIEW.set(View {
                colors,
                error,
                ..old
            });
            // SAFETY: queue a repaint on a visible change only.
            if unsafe { InvalidateRect(self.hwnd, null(), 0) } == 0 {
                return Err(ERROR_GEN_FAILURE);
            }
        }
        Ok(())
    }

    fn cancel(&self, original: &Draft, expected: Option<&Draft>) -> Result<Outcome, u32> {
        let draft = self.read(original)?;
        if expected.is_some_and(|expected| *expected != draft) {
            return Err(ERROR_INVALID_DATA);
        }
        Ok(Outcome::Cancelled {
            changed: draft != *original,
        })
    }
}

/// Use one read-only form for the entire test. No editor session or save
/// callback exists here, even if Windows sends a submit notification.
pub(super) fn instance(
    stop: impl Fn() -> bool,
    shown: impl FnOnce() -> Result<(), u32>,
    request: impl FnMut() -> Result<bool, u32>,
) -> Result<bool, u32> {
    if stop() {
        return Ok(false);
    }
    let _awareness = Awareness::system()?;
    let config = Config::default();
    let form = Window::create(
        Mode::Instance { received: false },
        &config,
        &Draft::from_config(&config),
    )?;
    if !form.exchange(&stop, shown, request)? {
        return Ok(false);
    }
    VIEW.set(View {
        mode: Mode::Instance { received: true },
        ..VIEW.get()
    });
    // SAFETY: repaint the status on the same live UI-thread window.
    if unsafe { InvalidateRect(form.hwnd, null(), 0) == 0 || UpdateWindow(form.hwnd) == 0 } {
        return Err(ERROR_GEN_FAILURE);
    }
    if form.closed(&stop, 0)? {
        return Ok(false);
    }
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until && !form.closed(&stop, 50)? {}
    form.finish()
}

/// Exercise real controls and the usual cancel path without a save callback.
/// The caller keeps the same immutable, in-memory settings for all 20 forms.
pub(super) fn cycle(
    index: usize,
    base: &Config,
    stop: impl Fn() -> bool,
    shown: impl FnOnce() -> Result<(), u32>,
    request: impl FnMut() -> Result<bool, u32>,
) -> Result<bool, u32> {
    if !(1..=CYCLES).contains(&index) {
        return Err(ERROR_INVALID_PARAMETER);
    }
    if stop() {
        return Ok(false);
    }
    let _awareness = Awareness::system()?;
    let original = Draft::from_config(base);
    let form = Window::create(Mode::Cycle { index }, base, &original)?;
    let until = Instant::now() + Duration::from_millis(350);
    if form.read(&original)? != original {
        return Err(ERROR_INVALID_DATA);
    }
    let mut expected = base.clone();
    expected.lights.brightness_pct =
        ((usize::from(base.lights.brightness_pct) + index) % 101) as u8;
    form.set_brightness(expected.lights.brightness_pct)?;
    let changed = form.read(&original)?;
    if changed != Draft::from_config(&expected) || changed.apply(base).as_ref() != Ok(&expected) {
        return Err(ERROR_INVALID_DATA);
    }
    form.refresh(base, &changed, None)?;
    if !form.exchange(&stop, shown, request)? {
        return Ok(false);
    }
    while Instant::now() < until {
        if form.closed(&stop, 35)? {
            return Ok(false);
        }
    }
    if form.closed(&stop, 0)? {
        return Ok(false);
    }
    if !matches!(
        form.cancel(&original, Some(&changed))?,
        Outcome::Cancelled { changed: true }
    ) || Draft::from_config(base) != original
    {
        return Err(ERROR_INVALID_DATA);
    }
    form.finish()
}

pub(super) fn edit(
    config: &Config,
    stop: impl Fn() -> bool,
    save: impl FnMut(Config) -> Result<(), &'static str>,
    request: impl FnMut() -> Result<bool, u32>,
) -> Result<Outcome, u32> {
    show(Mode::Preview, config, stop, save, request)
}

pub(super) fn lighting(
    mode: LightingMode,
    config: &Config,
    stop: impl Fn() -> bool,
    save: impl FnMut(Config) -> Result<(), &'static str>,
    request: impl FnMut() -> Result<bool, u32>,
) -> Result<Outcome, u32> {
    let mode = match mode {
        LightingMode::Trial => Mode::Tune,
        LightingMode::Resident => Mode::Resident,
    };
    show(mode, config, stop, save, request)
}

/// The owner applies the validated brightness to the running session only.
/// Preset buttons update the draft until the user chooses Apply.
pub(super) fn pilot(
    base: &Config,
    stop: impl Fn() -> bool,
    mut apply: impl FnMut(&Config) -> Result<(), &'static str>,
) -> Result<Outcome, u32> {
    show(Mode::Pilot, base, stop, |next| apply(&next), || Ok(false))
}

fn show(
    mode: Mode,
    config: &Config,
    stop: impl Fn() -> bool,
    mut save: impl FnMut(Config) -> Result<(), &'static str>,
    mut request: impl FnMut() -> Result<bool, u32>,
) -> Result<Outcome, u32> {
    if stop() {
        return Ok(Outcome::Interrupted);
    }
    let _awareness = Awareness::system()?;
    let original = Draft::from_config(config);
    let window = Window::create(mode, config, &original)?;
    let poll_ms = if mode.has_presets() { 100 } else { 500 };
    while !stop() {
        let action = window.wait(poll_ms)?;
        if action == Action::Stop || stop() {
            return Ok(Outcome::Interrupted);
        }
        if matches!(action, Action::Idle | Action::Refresh) && request()? {
            window.present()?;
        }
        if action == Action::Idle {
            continue;
        }
        if action == Action::Cancel {
            return window.cancel(&original, None);
        }
        if let Action::Preset(value) = action {
            window.set_brightness(value)?;
        }
        let draft = window.read(&original)?;
        let error = match draft.apply(config) {
            Err(reason) => Some(reason),
            Ok(next) if action == Action::Save => {
                if stop() {
                    return Ok(Outcome::Interrupted);
                }
                match save(next) {
                    Ok(()) => return Ok(Outcome::Saved),
                    Err(reason) => Some(reason),
                }
            }
            Ok(_) => None,
        };
        window.refresh(config, &draft, error)?;
    }
    Ok(Outcome::Interrupted)
}

fn color([r, g, b]: [u8; 3]) -> u32 {
    u32::from_le_bytes([r, g, b, 0])
}

fn draw(dc: HDC, view: View) -> bool {
    let progress;
    let (subtitle, steps, note) = match view.mode {
        Mode::Preview => (
            "모의 미리보기   ·   실제 장치에는 적용되지 않습니다",
            "밝기 변경 후 저장   →   트레이 G에서 설정 열기   →   다시 변경 후 취소   →   G에서 종료",
            "시험용 설정 파일에만 저장합니다.",
        ),
        Mode::Tune => (
            "K100   ·   저장하면 키보드 밝기가 바로 바뀝니다",
            "전체 밝기 변경 후 저장   →   키보드 조명 확인   →   트레이의 파란 G에서 종료",
            "시험 파일에만 저장합니다. G키 동작은 실행하지 않습니다.",
        ),
        Mode::Resident => (
            "저장하면 바로 적용되고 다음 실행에도 유지됩니다.",
            "마지막 입력부터 감광과 소등까지 걸리는 시간을 설정하세요.",
            "전체 밝기가 0%면 꺼집니다.",
        ),
        Mode::Pilot => (
            "이번 실행에만 적용합니다. 설정 파일에 저장하지 않습니다.",
            "0~100 사이의 숫자를 입력하거나 30%, 80% 버튼을 누르세요.",
            "0%를 적용하면 조명이 꺼집니다.",
        ),
        Mode::Instance { received } => (
            "중복 실행 확인   ·   읽기 전용",
            if received {
                "두 번째 실행 요청을 기존 설정 창에서 받았습니다. 잠시 후 자동으로 닫힙니다."
            } else {
                "두 번째 실행 요청을 기다리고 있습니다. 아무것도 누르지 않아도 됩니다."
            },
            "기본값만 표시합니다. 설정을 저장하지 않습니다.",
        ),
        Mode::Cycle { index } => {
            progress = format!("설정 창 반복 확인   ·   {index} / {CYCLES}");
            (
                progress.as_str(),
                "편집한 밝기가 유지되는지 확인한 뒤 자동으로 취소합니다.",
                "설정 파일과 실제 장치에는 적용되지 않습니다.",
            )
        }
    };
    let dpi = view.dpi;
    let (width, height) = view.mode.size();
    let compact = view.mode.has_presets();
    let bounds = |[x, y, w, h]: [i32; 4]| RECT {
        left: scale(dpi, x),
        top: scale(dpi, y),
        right: scale(dpi, x + w),
        bottom: scale(dpi, y + h),
    };
    // SAFETY: BeginPaint owns this DC. The stock brush is borrowed. Restore
    // the original font before releasing the title and body fonts.
    unsafe {
        let brush = GetStockObject(DC_BRUSH);
        let fill = |r, c| {
            SetDCBrushColor(dc, color(c));
            FillRect(dc, &bounds(r), brush) != 0
        };
        let title = font(dpi, 21, 700);
        let body = font(dpi, 14, 500);
        let label = |f, r, s: &str, fg, align| {
            let text = wide(s);
            let old = SelectObject(dc, f);
            if old.is_null() {
                return false;
            }
            SetTextColor(dc, fg);
            let result = DrawTextW(
                dc,
                text.as_ptr(),
                -1,
                &mut bounds(r),
                align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, old);
            result != 0
        };
        let ink = GetSysColor(COLOR_WINDOWTEXT);
        let line = [220, 226, 234];
        let ok = !title.is_null()
            && !body.is_null()
            && !brush.is_null()
            && SetBkMode(dc, TRANSPARENT as i32) != 0
            && FillRect(
                dc,
                &bounds([0, 0, width, height]),
                GetSysColorBrush(COLOR_WINDOW),
            ) != 0
            && fill([0, 0, width, 80], [20, 32, 50])
            && label(
                title,
                [26, 10, 300, 30],
                match view.mode {
                    Mode::Pilot => "K100 밝기 조절",
                    Mode::Resident => "K100 키보드 조명",
                    _ => "Glance",
                },
                color([242, 248, 255]),
                DT_LEFT,
            )
            && label(
                body,
                [26, 41, if compact { width - 52 } else { 382 }, 25],
                subtitle,
                color([188, 211, 238]),
                DT_LEFT,
            );
        let ok = if compact {
            ok && (!matches!(view.mode, Mode::Resident) || fill([26, 182, width - 52, 1], line))
                && label(
                    body,
                    [26, height - 104, width - 52, 38],
                    view.error.unwrap_or(steps),
                    if view.error.is_some() {
                        color([163, 25, 30])
                    } else {
                        ink
                    },
                    DT_LEFT,
                )
                && fill([0, height - 64, width, 64], [240, 245, 252])
                && label(
                    body,
                    [26, height - 59, 218, 54],
                    note,
                    color([47, 71, 110]),
                    DT_LEFT,
                )
        } else {
            ok && label(title, [26, 87, 274, 36], "키보드 조명", ink, DT_LEFT)
                && label(title, [366, 87, 280, 36], "일반 G키", ink, DT_LEFT)
                && fill([338, 98, 1, 251], line)
                && fill([26, 363, 628, 1], line)
                && label(body, [26, 367, 628, 36], steps, ink, DT_CENTER)
                && fill([0, 404, WIDTH, 64], [240, 245, 252])
                && label(
                    body,
                    [26, 408, 408, 54],
                    view.error.unwrap_or(note),
                    color(if view.error.is_some() {
                        [163, 25, 30]
                    } else {
                        [47, 71, 110]
                    }),
                    DT_LEFT,
                )
                && ["한글", "영문", "미할당"].iter().enumerate().all(|(i, s)| {
                    let x = 425 + i as i32 * 80;
                    let shade = view.colors.map_or([51, 66, 86], |palette| palette[i]);
                    fill([x, 16, 64, 20], [96, 116, 139])
                        && fill([x + 1, 17, 62, 18], shade)
                        && label(body, [x, 40, 64, 24], s, color([225, 233, 247]), DT_CENTER)
                })
        };
        for f in [title, body] {
            if !f.is_null() {
                DeleteObject(f);
            }
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_before_open_never_launches_or_polls() {
        let unexpected = || panic!("interrupted editor polled for requests");
        assert_eq!(
            instance(|| true, || panic!("launched a second process"), unexpected),
            Ok(false)
        );
        let base = Config::default();
        for index in [1, CYCLES] {
            assert_eq!(
                cycle(
                    index,
                    &base,
                    || true,
                    || panic!("launched helper"),
                    unexpected
                ),
                Ok(false)
            );
        }
        for index in [0, CYCLES + 1] {
            assert_eq!(
                cycle(
                    index,
                    &base,
                    || false,
                    || panic!("launched helper"),
                    unexpected
                ),
                Err(ERROR_INVALID_PARAMETER)
            );
        }
        assert!(matches!(
            edit(
                &Config::default(),
                || true,
                |_| panic!("saved settings"),
                unexpected
            ),
            Ok(Outcome::Interrupted)
        ));
        assert!(matches!(
            pilot(&base, || true, |_| panic!("applied brightness")),
            Ok(Outcome::Interrupted)
        ));
        for mode in [LightingMode::Trial, LightingMode::Resident] {
            assert!(matches!(
                lighting(
                    mode,
                    &base,
                    || true,
                    |_| panic!("saved settings"),
                    unexpected
                ),
                Ok(Outcome::Interrupted)
            ));
        }
    }

    #[test]
    fn pilot_accepts_the_full_brightness_range_and_preserves_other_values() {
        let mut base = Config::default();
        base.lights.unassigned_white_pct = 17;
        base.lights.idle_enabled = !base.lights.idle_enabled;
        base.devices.transport = "bluetooth_le".into();
        let original = Draft::from_config(&base);
        for pct in 0..=100 {
            let draft = pilot_draft(&original, pct.to_string());
            let mut expected = base.clone();
            expected.lights.brightness_pct = pct;
            assert_eq!(draft.apply(&base), Ok(expected));
        }
        for text in ["", "-1", "+4", "101", "30%", "1.5", " 80"] {
            assert!(pilot_draft(&original, text.into()).apply(&base).is_err());
        }
        assert!(original == Draft::from_config(&base));
    }

    #[test]
    fn pilot_presets_do_not_submit_or_override_cancellation() {
        for pct in [30, 80] {
            let action = shortcut(VK_RETURN, pct, false).unwrap();
            assert!(action == Action::Preset(pct as u8));
            signal(action);
            signal(shortcut(VK_ESCAPE, pct, false).unwrap());
            signal(action);
            assert!(EVENT.replace(Action::Idle) == Action::Cancel);
        }
        assert!(shortcut(VK_RETURN, IDOK, false) == Some(Action::Save));
    }

    #[test]
    fn automatic_windows_ignore_submit_and_accept_cancel() {
        for mode in [
            Mode::Instance { received: false },
            Mode::Cycle { index: CYCLES },
        ] {
            VIEW.set(View {
                mode,
                ..View::default()
            });
            EVENT.set(Action::Idle);
            signal(shortcut(VK_RETURN, FIRST, false).unwrap());
            assert!(EVENT.get() == Action::Idle);
            signal(shortcut(VK_ESCAPE, FIRST, false).unwrap());
            assert!(EVENT.replace(Action::Idle) == Action::Cancel);
        }
        VIEW.set(View::default());
    }

    #[test]
    fn pending_save_yields_to_close_and_interruption() {
        EVENT.set(Action::Idle);
        signal(Action::Refresh);
        signal(Action::Save);
        signal(Action::Refresh);
        assert!(EVENT.get() == Action::Save);
        signal(Action::Cancel);
        signal(Action::Save);
        assert!(EVENT.get() == Action::Cancel);
        signal(Action::Stop);
        signal(Action::Cancel);
        assert!(EVENT.replace(Action::Idle) == Action::Stop);
    }

    #[test]
    fn drop_down_owns_enter_and_escape() {
        assert!(shortcut(VK_RETURN, G1, true).is_none());
        assert!(shortcut(VK_ESCAPE, G1, true).is_none());
        assert!(shortcut(VK_ESCAPE, FIRST, false) == Some(Action::Cancel));
        assert!(shortcut(VK_RETURN, IDCANCEL, false) == Some(Action::Cancel));
        assert!(shortcut(VK_RETURN, FIRST, false) == Some(Action::Save));
    }

    #[test]
    fn palette_and_layout_scale_in_native_units() {
        assert_eq!(color([255, 128, 1]), 0x0180ff);
        assert_eq!(scale(96, WIDTH), WIDTH);
        assert_eq!(scale(120, 38), 48);
        assert_eq!(scale(144, HEIGHT), 702);
    }
}

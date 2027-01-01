//! One on-demand settings form. All controls and GDI resources belong to
//! this thread. Window messages never carry Rust references or run file I/O.
use crate::{
    config::Config,
    settings_trial::{ACTIONS, Draft},
};
use std::{
    cell::Cell,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_GEN_FAILURE, GetLastError, HWND, LPARAM, LRESULT, RECT, WAIT_FAILED, WPARAM,
        },
        Graphics::Gdi::*,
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

pub(super) enum Outcome {
    Saved,
    Cancelled { changed: bool },
    Interrupted,
}

#[derive(Default, Clone, Copy)]
enum Mode {
    #[default]
    Preview,
    Tune,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Action {
    #[default]
    Idle,
    Refresh,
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
            let dpi = (dpi as i32)
                .min((width - dw) * 96 / WIDTH)
                .min((height - dh) * 96 / HEIGHT);
            if dpi <= 0 {
                return Err(ERROR_GEN_FAILURE);
            }
            let (w, h) = (scale(dpi, WIDTH) + dw, scale(dpi, HEIGHT) + dh);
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
                colors: draft.preview(config),
                error: None,
            });
            window.hwnd = CreateWindowExW(
                EX,
                window.class.lpszClassName,
                match mode {
                    Mode::Preview => w!("Glance  ·  설정 미리보기"),
                    Mode::Tune => w!("Glance  ·  K100 밝기 조절"),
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
            window.controls(draft, dpi)?;
            ShowWindow(window.hwnd, SW_SHOW);
            SetForegroundWindow(window.hwnd);
            SetFocus(GetDlgItem(window.hwnd, FIRST));
            UpdateWindow(window.hwnd);
            Ok(window)
        }
    }

    fn controls(&self, draft: &Draft, dpi: i32) -> Result<(), u32> {
        // SAFETY: each child is owned by this form. Input strings remain
        // valid for the synchronous call. The form font outlives all controls.
        unsafe {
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
            for (i, (name, value, unit)) in [
                ("전체 밝기", draft.brightness.as_str(), "%"),
                ("미할당 백색 강도", &draft.white, "%"),
                ("유휴 시 조명 절전", "", ""),
                ("감광 시작 시간", &draft.dim_seconds, "초"),
                ("감광 시 상대 밝기", &draft.dim_factor, "%"),
                ("소등 시작 시간", &draft.off_seconds, "초"),
            ]
            .into_iter()
            .enumerate()
            {
                let id = FIRST + i as i32;
                let y = 132 + 38 * i as i32;
                if id == IDLE {
                    let check = child(
                        w!("BUTTON"),
                        name,
                        WS_TABSTOP | BS_AUTOCHECKBOX as u32,
                        id,
                        [26, y, 270, 26],
                    )?;
                    SendMessageW(check, BM_SETCHECK, usize::from(draft.idle), 0);
                } else {
                    child(w!("STATIC"), name, 0, 0, [26, y + 3, 162, 24])?;
                    let field = child(
                        w!("EDIT"),
                        value,
                        WS_TABSTOP | (ES_NUMBER | ES_RIGHT | ES_AUTOHSCROLL) as u32,
                        id,
                        [196, y, 86, 26],
                    )?;
                    SendMessageW(field, LIMIT_TEXT, 24, 0);
                    child(w!("STATIC"), unit, 0, 0, [292, y + 3, 28, 24])?;
                }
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
                    WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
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
        Ok(())
    }

    fn read(&self) -> Result<Draft, u32> {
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
            let mut normal = [0; 6];
            for (i, selection) in normal.iter_mut().enumerate() {
                *selection = SendMessageW(control(G1 + i as i32)?, CB_GETCURSEL, 0, 0) as usize;
                if *selection >= ACTIONS.len() {
                    return Err(ERROR_GEN_FAILURE);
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

    fn wait(&self) -> Result<Action, u32> {
        // SAFETY: dispatch only our UI thread's messages. The timeout is
        // solely for the tray shutdown flag and the overall test deadline.
        unsafe {
            if EVENT.get() == Action::Idle
                && MsgWaitForMultipleObjectsEx(0, null(), 500, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
                    == WAIT_FAILED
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
}

pub(super) fn edit(
    config: &Config,
    stop: impl Fn() -> bool,
    save: impl FnMut(Config) -> Result<(), &'static str>,
) -> Result<Outcome, u32> {
    show(Mode::Preview, config, stop, save)
}

pub(super) fn tune(
    config: &Config,
    stop: impl Fn() -> bool,
    save: impl FnMut(Config) -> Result<(), &'static str>,
) -> Result<Outcome, u32> {
    show(Mode::Tune, config, stop, save)
}

fn show(
    mode: Mode,
    config: &Config,
    stop: impl Fn() -> bool,
    mut save: impl FnMut(Config) -> Result<(), &'static str>,
) -> Result<Outcome, u32> {
    if stop() {
        return Ok(Outcome::Interrupted);
    }
    // SAFETY: context change is confined to this thread and scoped to one form.
    let old = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE) };
    if old.is_null() {
        return Err(unsafe { GetLastError() });
    }
    let _awareness = Awareness(old);
    let original = Draft::from_config(config);
    let window = Window::create(mode, config, &original)?;
    while !stop() {
        let action = window.wait()?;
        if action == Action::Stop || stop() {
            return Ok(Outcome::Interrupted);
        }
        if action == Action::Idle {
            continue;
        }
        let draft = window.read()?;
        if action == Action::Cancel {
            return Ok(Outcome::Cancelled {
                changed: draft != original,
            });
        }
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
        let colors = draft.preview(config);
        let old = VIEW.get();
        if old.colors != colors || old.error != error {
            VIEW.set(View {
                colors,
                error,
                ..old
            });
            // SAFETY: queue a repaint on a visible change only.
            if unsafe { InvalidateRect(window.hwnd, null(), 0) } == 0 {
                return Err(ERROR_GEN_FAILURE);
            }
        }
    }
    Ok(Outcome::Interrupted)
}

fn color([r, g, b]: [u8; 3]) -> u32 {
    u32::from_le_bytes([r, g, b, 0])
}

fn draw(dc: HDC, view: View) -> bool {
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
    };
    let dpi = view.dpi;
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
                &bounds([0, 0, WIDTH, HEIGHT]),
                GetSysColorBrush(COLOR_WINDOW),
            ) != 0
            && fill([0, 0, WIDTH, 80], [20, 32, 50])
            && label(
                title,
                [26, 10, 300, 30],
                "Glance",
                color([242, 248, 255]),
                DT_LEFT,
            )
            && label(
                body,
                [26, 41, 382, 25],
                subtitle,
                color([188, 211, 238]),
                DT_LEFT,
            )
            && label(title, [26, 87, 274, 36], "키보드 조명", ink, DT_LEFT)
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
            });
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

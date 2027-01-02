//! Session-local, opt-in comparison of the two labels selected by the user.
//! Only the worker touches the accessibility provider and selected icon.
use super::{Focus, Language};
use crate::{
    focus_trial::Glyph,
    windows::{
        focus_guide::Dpi,
        tray_access::{self, Info},
        tray_pixels::{self, Tray},
    },
};
use std::{
    cell::Cell,
    ptr::{null, null_mut},
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::{COLOR_WINDOW, GetSysColorBrush},
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
            LibraryLoader::GetModuleHandleW,
        },
        UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::*},
    },
    w,
};

const IDLE: u8 = 0;
const SETUP: u8 = 1;
const ACTIVE: u8 = 2;
const STOP: u8 = 3;
static STATE: AtomicU8 = AtomicU8::new(IDLE);
static LATEST: Mutex<Option<Reading>> = Mutex::new(None);

struct Reading {
    at: Instant,
    focus: (usize, usize, u32, u32, usize),
    mode: Language,
}

fn identity(focus: Focus) -> (usize, usize, u32, u32, usize) {
    (
        focus.active as usize,
        focus.input as usize,
        focus.thread,
        focus.process,
        focus.layout,
    )
}

// No COM call, allocation, image data or blocking lock on the device owner.
pub(super) fn current(focus: Focus) -> Option<Language> {
    if STATE.load(Ordering::Acquire) != ACTIVE {
        return None;
    }
    let mode = LATEST.try_lock().ok().and_then(|item| {
        item.as_ref()
            .filter(|r| r.focus == identity(focus) && r.at.elapsed() <= Duration::from_millis(420))
            .map(|r| r.mode)
    });
    Some(mode.unwrap_or_default())
}

pub(in crate::windows::resident) fn stop_calibration() {
    let _ = STATE.try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
        matches!(state, SETUP | ACTIVE).then_some(STOP)
    });
}

struct Worker;
impl Drop for Worker {
    fn drop(&mut self) {
        publish(None);
        STATE.store(IDLE, Ordering::Release);
    }
}

fn publish(reading: Option<Reading>) {
    *LATEST
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = reading;
}

pub(in crate::windows::resident) fn calibrate() {
    if STATE
        .compare_exchange(IDLE, SETUP, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        stop_calibration();
        return;
    }
    // At most one worker, even when the shell provider is unresponsive.
    let worker = Worker;
    let _ = thread::Builder::new().spawn(move || {
        let _worker = worker;
        if run().is_err() && STATE.load(Ordering::Acquire) == SETUP {
            super::super::message(
                "한글과 영문 표시를 구분할 수 없습니다. 기본 모니터의 한영 아이콘과 입력창을 확인해 주세요. 아이콘 비교를 중단했습니다.",
                MB_ICONWARNING | MB_OK,
            );
        }
    });
}

fn running() -> bool {
    matches!(STATE.load(Ordering::Acquire), SETUP | ACTIVE)
}

struct Icon {
    tray: Tray,
    info: Info,
    inspect: Inspect,
}

// Keep UIA in one windowless apartment even while the worker shows the
// selection guide. The outer worker holds the single-worker slot until this
// one returns, so repeated calibrations cannot accumulate stalled threads.
struct Inspect {
    request: Option<SyncSender<()>>,
    response: Receiver<Option<Info>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Inspect {
    fn start(tray: &Tray) -> Result<Self, ()> {
        let point = tray.point();
        let pid = tray.pid();
        let (tx, rx) = sync_channel(1);
        let (reply, response) = sync_channel(1);
        let worker = thread::Builder::new()
            .spawn(move || {
                let Ok(_dpi) = Dpi::enter() else { return };
                // SAFETY: fresh worker without UI handles. Balance this MTA on
                // the same thread, after individual inspections leave their scope.
                if unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED as u32) } < 0 {
                    return;
                }
                while rx.recv().is_ok() && running() {
                    if reply.send(tray_access::inspect(point, pid).ok()).is_err() {
                        break;
                    }
                }
                unsafe {
                    CoUninitialize();
                }
            })
            .map_err(|_| ())?;
        Ok(Self {
            request: Some(tx),
            response,
            worker: Some(worker),
        })
    }

    fn get(&self) -> Result<Info, ()> {
        self.request
            .as_ref()
            .ok_or(())?
            .try_send(())
            .map_err(|_| ())?;
        self.response
            .recv_timeout(Duration::from_millis(350))
            .ok()
            .flatten()
            .ok_or(())
    }
}

impl Drop for Inspect {
    fn drop(&mut self) {
        drop(self.request.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Icon {
    fn locate() -> Result<Self, ()> {
        let tray = Tray::locate().map_err(|_| ())?;
        let inspect = Inspect::start(&tray)?;
        let info = inspect.get()?;
        if !tray.valid() {
            return Err(());
        }
        Ok(Self {
            tray,
            info,
            inspect,
        })
    }

    fn read(&self, known: Option<[u64; 2]>) -> Result<Option<Template>, ()> {
        if !running() || !self.tray.valid() {
            return Err(());
        }
        let at = Instant::now();
        let info = self.inspect.get()?;
        let bounds = |i: Info| {
            let r = i.bounds;
            (r.left, r.top, r.right, r.bottom)
        };
        let token = info.token.ok_or(())?;
        if !running()
            || at.elapsed() > Duration::from_millis(350)
            || bounds(info) != bounds(self.info)
            || known.is_some_and(|pair| !pair.contains(&token))
        {
            return Err(());
        }
        let pixels = match self.tray.sample(info.bounds) {
            Ok(data) => data,
            Err(tray_pixels::Failure::Hover) => return Ok(None),
            Err(_) => return Err(()),
        };
        Ok(Glyph::from_luma(pixels).map(|glyph| Template {
            glyph,
            token,
            label: info.label,
        }))
    }

    fn teach(&self, mode: Language, focus: Focus) -> Result<Template, ()> {
        let first = self.read(None)?.ok_or(())?;
        thread::sleep(Duration::from_millis(90));
        let next = self.read(Some([first.token; 2]))?.ok_or(())?;
        if !first.matches(&next, mode) || Focus::current() != Some(focus) {
            return Err(());
        }
        Ok(first)
    }
}

struct Template {
    glyph: Glyph,
    token: u64,
    label: Language,
}

impl Template {
    fn matches(&self, other: &Self, mode: Language) -> bool {
        self.token == other.token
            && self.glyph.same(other.glyph)
            && [self.label, other.label]
                .iter()
                .all(|&v| v == Language::Unknown || v == mode)
    }
}

fn run() -> Result<(), ()> {
    let _dpi = Dpi::enter().map_err(|_| ())?;
    if !running()
        || super::super::message(
            "이번 실행에서 날개셋 한글·영문 두 표시를 조명에 연결할까요?\r\n\r\n직접 지정한 기본 작업 표시줄 아이콘의 작은 중앙 영역과 접근성 정보만 주기적으로 비교합니다. 파일로 저장하거나 전송하지 않습니다.\r\n\r\n같은 메뉴를 다시 누르거나 일시 중지하면 해제됩니다.",
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        ) != IDYES
    {
        return Ok(());
    }
    if !running()
        || super::super::message(
            "기본 모니터 하단 작업 표시줄의 한·가 또는 A 글자 한가운데에 포인터를 올리고 클릭 없이 Enter를 누르세요.\r\n\r\n이후 포인터를 작업 표시줄 밖으로 옮기고 메모장 등 입력창에서 두 표시를 확인합니다.",
            MB_OKCANCEL | MB_ICONINFORMATION,
        ) != IDOK
        || !running()
    {
        return Ok(());
    }
    let icon = Icon::locate()?;
    let guide = Guide::open()?;
    let deadline = Instant::now() + Duration::from_secs(90);
    if !guide.confirm(deadline) {
        return Ok(());
    }
    let focus = korean_focus().ok_or(())?;
    let korean = icon.teach(Language::Korean, focus)?;
    guide.next()?;
    if !guide.confirm(deadline) {
        return Ok(());
    }
    if korean_focus() != Some(focus) {
        return Err(());
    }
    let english = icon.teach(Language::English, focus)?;
    if korean.token == english.token || !korean.glyph.distinct(english.glyph) {
        return Err(());
    }
    drop(guide);
    STATE
        .compare_exchange(SETUP, ACTIVE, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| ())?;
    while running() {
        let at = Instant::now();
        let mut reading = None;
        if let Some(focus) = korean_focus()
            && let Some(next) = icon.read(Some([korean.token, english.token]))?
            && korean_focus() == Some(focus)
        {
            let mode = if korean.matches(&next, Language::Korean) {
                Language::Korean
            } else if english.matches(&next, Language::English) {
                Language::English
            } else {
                Language::Unknown
            };
            reading = Some(Reading {
                at,
                focus: identity(focus),
                mode,
            });
        }
        publish(reading);
        thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

fn korean_focus() -> Option<Focus> {
    Focus::current().filter(|f| f.layout as u16 == 0x0412)
}

thread_local! {
    static CHOICE: Cell<usize> = const { Cell::new(0) };
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: notifications are accepted only from this window's own controls.
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
            WM_CLOSE | WM_ENDSESSION => CHOICE.set(2),
            WM_COMMAND
                if matches!(wp, 1 | 2) && lp != 0 && GetDlgItem(hwnd, wp as i32) == lp as HWND =>
            {
                CHOICE.set(wp)
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    0
}

struct Guide {
    class: WNDCLASSW,
    window: HWND,
}

impl Drop for Guide {
    fn drop(&mut self) {
        // SAFETY: called only by the creating worker.
        unsafe {
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
            UnregisterClassW(self.class.lpszClassName, self.class.hInstance);
        }
    }
}

impl Guide {
    fn open() -> Result<Self, ()> {
        // SAFETY: static UTF-16 strings, no pointer payloads. The tool window
        // stays inactive so clicking a label cannot switch the focused IME.
        unsafe {
            let class = WNDCLASSW {
                hInstance: GetModuleHandleW(null()),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpfnWndProc: Some(procedure),
                hbrBackground: GetSysColorBrush(COLOR_WINDOW),
                lpszClassName: w!("GlanceImeSelection"),
                ..Default::default()
            };
            if class.hInstance.is_null() || RegisterClassW(&class) == 0 {
                return Err(());
            }
            let mut guide = Self {
                class,
                window: null_mut(),
            };
            let dpi = GetDpiForSystem() as i32;
            let scale = |v| v * dpi / 96;
            guide.window = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                guide.class.lpszClassName,
                w!("Glance · 한영 표시 연결"),
                WS_POPUP | WS_BORDER,
                scale(24),
                scale(24),
                scale(555),
                scale(112),
                null_mut(),
                null_mut(),
                guide.class.hInstance,
                null(),
            );
            if guide.window.is_null() {
                return Err(());
            }
            // SS_NOTIFY | SS_CENTER | SS_CENTERIMAGE from WinUser.h.
            // Static controls do not call SetFocus on button down.
            let add = |title, id, x, y, width, height| {
                let style = if id == 3 {
                    0
                } else {
                    WS_BORDER | 0x100 | 1 | 0x200
                };
                !CreateWindowExW(
                    0,
                    w!("STATIC"),
                    title,
                    WS_CHILD | WS_VISIBLE | style,
                    scale(x),
                    scale(y),
                    scale(width),
                    scale(height),
                    guide.window,
                    id as HMENU,
                    guide.class.hInstance,
                    null(),
                )
                .is_null()
            };
            if !add(
                w!("Glance  ·  메모장 등에서 한글(한·가)로 바꾼 뒤 아래를 누르세요."),
                3,
                16,
                15,
                522,
                32,
            ) || !add(w!("한글 확인"), 1, 16, 58, 346, 36)
                || !add(w!("취소"), 2, 378, 58, 155, 36)
            {
                return Err(());
            }
            ShowWindow(guide.window, SW_SHOWNOACTIVATE);
            Ok(guide)
        }
    }

    fn next(&self) -> Result<(), ()> {
        // SAFETY: update the two controls created in open on this thread.
        unsafe {
            if SetDlgItemTextW(
                self.window,
                3,
                w!("Glance  ·  같은 입력창에서 한/영 키로 A로 바꾼 뒤 아래를 누르세요."),
            ) == 0
                || SetDlgItemTextW(self.window, 1, w!("영문 확인")) == 0
            {
                return Err(());
            }
        }
        Ok(())
    }

    fn confirm(&self, deadline: Instant) -> bool {
        CHOICE.set(0);
        while running() && Instant::now() < deadline {
            // SAFETY: pump only worker messages, without reading any user keys.
            unsafe {
                let mut msg = MSG::default();
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    thread::sleep(Duration::from_millis(20));
                    continue;
                }
                if msg.message == WM_QUIT {
                    return false;
                }
                DispatchMessageW(&msg);
            }
            if CHOICE.get() != 0 {
                return CHOICE.get() == 1;
            }
        }
        false
    }
}

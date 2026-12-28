//! Temporary foreground guides. Only the IME trial has a local edit control.
use super::ime_guide;
use crate::events::{LEFT_MS, WINDOW_MS};
use crate::light_trial::STATIC_MS;
use crate::lights::Language;
use std::ptr::{null, null_mut};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
    mpsc::{RecvTimeoutError, sync_channel},
};
use std::time::{Duration, Instant};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_GEN_FAILURE, ERROR_NOT_READY, ERROR_TIMEOUT, GetLastError, HWND, LPARAM, LRESULT,
            WPARAM,
        },
        Graphics::Gdi::{COLOR_BTNFACE, CreateFontW, DeleteObject, HFONT, UpdateWindow},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    w,
};

const LEFT_SECONDS: u64 = LEFT_MS / 1000;
const EVENT_SECONDS: u64 = WINDOW_MS / 1000;
const HOLD_SECONDS: u64 = STATIC_MS / 1000;

enum Trial {
    Events,
    Hold,
    Ime(Arc<ime_guide::Observer>),
}

impl Trial {
    fn duration_secs(&self) -> u64 {
        match self {
            Self::Events => EVENT_SECONDS,
            Self::Hold => HOLD_SECONDS,
            Self::Ime(_) => crate::ime_trial::WINDOW_MS / 1_000,
        }
    }
}

#[derive(Default)]
struct Signals {
    start: OnceLock<Instant>,
    closed: AtomicBool,
}

pub(super) struct Guide {
    window: usize,
    signals: Arc<Signals>,
}

impl Guide {
    pub(super) fn start() -> Result<Self, u32> {
        Self::launch(Trial::Events)
    }

    pub(super) fn start_hold() -> Result<Self, u32> {
        Self::launch(Trial::Hold)
    }

    pub(super) fn start_ime(observer: Arc<ime_guide::Observer>) -> Result<Self, u32> {
        Self::launch(Trial::Ime(observer))
    }

    fn launch(trial: Trial) -> Result<Self, u32> {
        let signals = Arc::new(Signals::default());
        let ui = signals.clone();
        // A rendezvous means the UI cannot be left waiting for begin() if
        // window creation outlives the caller's startup timeout.
        let (ready, receive) = sync_channel(0);
        std::thread::Builder::new()
            .spawn(move || match Window::open(&trial) {
                Ok(window) => {
                    if ready.send(Ok(window.hwnd as usize)).is_ok() {
                        window.run(&ui, &trial);
                    }
                    ui.closed.store(true, Ordering::Release);
                    if let Trial::Ime(observer) = trial {
                        observer.wake();
                    }
                }
                Err(code) => {
                    let _ = ready.send(Err(code));
                }
            })
            .map_err(|_| ERROR_GEN_FAILURE)?;
        let window =
            receive
                .recv_timeout(Duration::from_millis(1500))
                .map_err(|err| match err {
                    RecvTimeoutError::Timeout => ERROR_TIMEOUT,
                    RecvTimeoutError::Disconnected => ERROR_GEN_FAILURE,
                })??;
        Ok(Self { window, signals })
    }

    pub(super) fn begin(&self) -> Option<Instant> {
        if self.cancelled() {
            return None;
        }
        let start = Instant::now();
        self.signals.start.set(start).ok()?;
        self.wake().then_some(start)
    }

    pub(super) fn cancelled(&self) -> bool {
        // SAFETY: compare handles only. Never steal focus back from another app.
        self.signals.closed.load(Ordering::Acquire)
            || unsafe { GetForegroundWindow() } != self.window as HWND
    }

    fn wake(&self) -> bool {
        // SAFETY: no pointer or action crosses threads, only a no-op wakeup.
        unsafe { PostMessageW(self.window as HWND, WM_NULL, 0, 0) != 0 }
    }
}

impl Drop for Guide {
    fn drop(&mut self) {
        if !self.signals.closed.swap(true, Ordering::AcqRel) {
            self.wake();
        }
    }
}

fn instructions(trial: &Trial, seconds: u64, language: Language) -> String {
    match (trial, seconds) {
        (Trial::Events, 0..LEFT_SECONDS) => format!(
            "1 / 2     G키와 왼쪽 다이얼     ·     이 단계 {}초 남음\r\n\r\n\
             1.  왼쪽 Shift 키를 한 번 누르고 떼세요. (준비)\r\n\
             2.  G1부터 G6까지 순서대로 한 번씩 누르고 떼세요.\r\n\
             3.  왼쪽 다이얼 가운데를 한 번 클릭하세요.\r\n\
             4.  시계 방향 한 칸, 반시계 방향 한 칸 돌리세요.",
            LEFT_SECONDS - seconds
        ),
        (Trial::Events, LEFT_SECONDS..EVENT_SECONDS) => format!(
            "2 / 2     오른쪽 볼륨 롤러     ·     {}초 남음\r\n\r\n\
             음량이 튄 적이 있으면 롤러를 건드리지 말고\r\n\
             그대로 기다리세요.\r\n\r\n\
             정상일 때만 위아래로 한 칸씩 돌려 보세요.",
            EVENT_SECONDS - seconds
        ),
        (Trial::Hold, 0..HOLD_SECONDS) => format!(
            "G1 파란색     ·     {seconds}초 경과     ·     {}초 남음\r\n\r\n\
             조명 신호를 한 번만 보냈습니다.\r\n\
             키를 누르지 말고 G1이 계속 파란색인지 보세요.\r\n\
             불이 일찍 꺼지거나 색이 바뀌면\r\n\
             그때의 경과 시간을 기억해 주세요.",
            HOLD_SECONDS - seconds
        ),
        (Trial::Ime(_), elapsed) if elapsed < trial.duration_secs() => {
            ime_guide::instructions(trial.duration_secs() - elapsed, language)
        }
        _ => "복귀 중 · 키보드가 원래 모드로 돌아갈 때까지 기다려 주세요.".into(),
    }
}

// The UI thread owns all windows and their shared font through teardown.
struct Window {
    class: WNDCLASSW,
    hwnd: HWND,
    label: HWND,
    font: HFONT,
    edit: Option<ime_guide::Edit>,
    // Last field so the control's DLL and COM apartment outlive Edit.
    _ime_host: Option<ime_guide::Host>,
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: only Windows invokes this callback. PostQuitMessage returns
    // ownership to the message loop; Drop destroys the window exactly once.
    unsafe {
        match msg {
            WM_CLOSE | WM_DESTROY => PostQuitMessage(0),
            WM_COMMAND if wp == 1 => PostQuitMessage(0),
            WM_ACTIVATE if wp as u16 == 0 => PostQuitMessage(0),
            WM_POWERBROADCAST if wp == PBT_APMSUSPEND as usize => {
                PostQuitMessage(0);
                return 1;
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    0
}

impl Window {
    fn open(trial: &Trial) -> Result<Self, u32> {
        let host = if matches!(trial, Trial::Ime(_)) {
            Some(ime_guide::Host::load()?)
        } else {
            None
        };
        // SAFETY: class, procedure and UTF-16 literals live for the process.
        // Windows and font are created and freed only on this thread.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_BTNFACE + 1) as _,
                lpszClassName: w!("GlanceK100EventGuide"),
                ..Default::default()
            };
            if class.hInstance.is_null() || RegisterClassW(&class) == 0 {
                return Err(GetLastError());
            }
            let mut view = Self {
                class,
                hwnd: null_mut(),
                label: null_mut(),
                font: null_mut(),
                edit: None,
                _ime_host: host,
            };
            let instance = view.class.hInstance;
            view.hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                view.class.lpszClassName,
                match trial {
                    Trial::Events => w!("Glance  ·  K100 입력 시험"),
                    Trial::Hold => w!("Glance  ·  K100 조명 유지 시험"),
                    Trial::Ime(_) => w!("Glance  ·  K100 한영 조명 시험 (입력기 표시 비교)"),
                },
                WS_POPUP | WS_CAPTION | WS_SYSMENU,
                (GetSystemMetrics(SM_CXSCREEN) - 600) / 2,
                (GetSystemMetrics(SM_CYSCREEN) - 340) / 2,
                600,
                340,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if view.hwnd.is_null() {
                return Err(GetLastError());
            }
            view.label = CreateWindowExW(
                0,
                w!("STATIC"),
                w!("준비 중 · 아직 키를 누르지 마세요."),
                WS_CHILD | WS_VISIBLE,
                26,
                22,
                530,
                if matches!(trial, Trial::Ime(_)) {
                    145
                } else {
                    194
                },
                view.hwnd,
                null_mut(),
                instance,
                null(),
            );
            if view.label.is_null() {
                return Err(GetLastError());
            }
            let stop = CreateWindowExW(
                0,
                w!("BUTTON"),
                w!("시험 중단"),
                WS_CHILD | WS_VISIBLE,
                207,
                231,
                170,
                44,
                view.hwnd,
                1usize as HMENU,
                instance,
                null(),
            );
            if stop.is_null() {
                return Err(GetLastError());
            }
            view.font = CreateFontW(
                -19,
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
            for child in [view.label, stop] {
                SendMessageW(child, WM_SETFONT, view.font as usize, 0);
            }
            ShowWindow(view.hwnd, SW_SHOW);
            SetForegroundWindow(view.hwnd);
            UpdateWindow(view.hwnd);
            if GetForegroundWindow() != view.hwnd {
                return Err(ERROR_NOT_READY);
            }
            if let Trial::Ime(observer) = trial {
                view.edit = Some(ime_guide::Edit::open(
                    view.hwnd,
                    instance,
                    view.font,
                    observer.clone(),
                )?);
            }
            Ok(view)
        }
    }

    fn run(&self, signals: &Signals, trial: &Trial) {
        let duration = trial.duration_secs();
        let mut msg = MSG::default();
        let mut shown = None;
        // SAFETY: all handles belong to this window thread. SetWindowTextW
        // synchronously copies the terminated string into our static control.
        unsafe {
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                if signals.closed.load(Ordering::Acquire) || GetForegroundWindow() != self.hwnd {
                    break;
                }
                if self.edit.is_some() {
                    TranslateMessage(&msg);
                }
                DispatchMessageW(&msg);
                let language = if let Some(edit) = &self.edit {
                    let Some(language) = edit.refresh(msg.message) else {
                        break;
                    };
                    language
                } else {
                    Language::Unknown
                };
                let Some(start) = signals.start.get() else {
                    continue;
                };
                // Compute from begin(), never count timer ticks or extend the
                // observation window if a timer was delayed.
                let elapsed = start.elapsed();
                let second = elapsed.as_secs().min(duration);
                if shown != Some((second, language)) {
                    shown = Some((second, language));
                    let text: Vec<u16> = instructions(trial, second, language)
                        .encode_utf16()
                        .chain([0])
                        .collect();
                    if SetWindowTextW(self.label, text.as_ptr()) == 0 {
                        break;
                    }
                } else if msg.message != WM_TIMER {
                    continue;
                }
                if second == duration {
                    KillTimer(self.hwnd, 1);
                } else if self.edit.is_none()
                    && SetTimer(self.hwnd, 1, 1000 - elapsed.subsec_millis(), None) == 0
                {
                    break;
                }
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: destroy children before freeing the font they reference.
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

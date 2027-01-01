//! Temporary foreground guides. Only the IME trial has a local edit control.
mod live;

use super::ime_guide;
use crate::apply_trial;
use crate::config::Lights;
use crate::events::{LEFT_MS, WINDOW_MS};
use crate::light_trial::STATIC_MS;
use crate::lights::{Language, Locks};
use crate::live_trial::Stage;
use std::ptr::{null, null_mut};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, RecvTimeoutError, sync_channel},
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
        UI::{
            Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL, VK_ESCAPE, VK_NUMLOCK, VK_SCROLL},
            WindowsAndMessaging::*,
        },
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
    Status,
    Live,
    Apply(Lights),
}

impl Trial {
    fn duration_secs(&self) -> u64 {
        match self {
            Self::Events => EVENT_SECONDS,
            Self::Hold => HOLD_SECONDS,
            Self::Ime(_) => crate::ime_trial::WINDOW_MS / 1_000,
            Self::Status => crate::status_trial::WINDOW_MS / 1_000,
            Self::Live => crate::live_trial::WINDOW_MS / 1_000,
            Self::Apply(_) => apply_trial::WINDOW_MS / 1_000,
        }
    }

    fn supports_escape(&self) -> bool {
        matches!(self, Self::Status | Self::Live | Self::Apply(_))
    }
}

#[derive(Default)]
struct Signals {
    start: OnceLock<Instant>,
    closed: AtomicBool,
    live: Option<live::Shared>,
}

pub(super) struct Guide {
    window: usize,
    signals: Arc<Signals>,
    locks: Locks,
    changed: Option<Receiver<()>>,
}

impl Guide {
    pub(super) fn start() -> Result<Self, u32> {
        Self::launch(Trial::Events)
    }

    pub(super) fn start_hold() -> Result<Self, u32> {
        Self::launch(Trial::Hold)
    }

    pub(super) fn start_status() -> Result<Self, u32> {
        Self::launch(Trial::Status)
    }

    pub(super) fn start_apply(lights: Lights) -> Result<Self, u32> {
        Self::launch(Trial::Apply(lights))
    }

    pub(super) fn start_live() -> Result<Self, u32> {
        Self::launch(Trial::Live)
    }

    pub(super) fn live_locks(&self) -> Locks {
        self.signals
            .live
            .as_ref()
            .map_or(self.locks, live::Shared::locks)
    }

    pub(super) fn show_live(&self, stage: Stage) {
        if let Some(live) = &self.signals.live
            && live.change_stage(stage)
            && !self.wake()
        {
            self.signals.closed.store(true, Ordering::Release);
            live.notify();
        }
    }

    pub(super) fn wait_live(&self, ms: u64) {
        if let Some(changed) = &self.changed {
            let _ = changed.recv_timeout(Duration::from_millis(ms));
        }
    }

    pub(super) fn locks(&self) -> Locks {
        self.locks
    }

    pub(super) fn start_ime(observer: Arc<ime_guide::Observer>) -> Result<Self, u32> {
        Self::launch(Trial::Ime(observer))
    }

    fn launch(trial: Trial) -> Result<Self, u32> {
        let (live, changed) = matches!(trial, Trial::Live).then(live::Shared::new).unzip();
        let signals = Arc::new(Signals {
            live,
            ..Default::default()
        });
        let ui = signals.clone();
        // A rendezvous means the UI cannot be left waiting for begin() if
        // window creation outlives the caller's startup timeout.
        let (ready, receive) = sync_channel(0);
        std::thread::Builder::new()
            .spawn(move || match Window::open(&trial) {
                Ok(window) => {
                    let locks = if matches!(trial, Trial::Status | Trial::Live | Trial::Apply(_)) {
                        window.lock_snapshot()
                    } else {
                        Locks::default()
                    };
                    if let Some(live) = &ui.live {
                        live.initial(locks);
                    }
                    if ready.send(Ok((window.hwnd as usize, locks))).is_ok() {
                        window.run(&ui, &trial);
                    }
                    ui.closed.store(true, Ordering::Release);
                    if let Some(live) = &ui.live {
                        live.notify();
                    }
                    if let Trial::Ime(observer) = trial {
                        observer.wake();
                    }
                }
                Err(code) => {
                    let _ = ready.send(Err(code));
                }
            })
            .map_err(|_| ERROR_GEN_FAILURE)?;
        let (window, locks) =
            receive
                .recv_timeout(Duration::from_millis(1500))
                .map_err(|err| match err {
                    RecvTimeoutError::Timeout => ERROR_TIMEOUT,
                    RecvTimeoutError::Disconnected => ERROR_GEN_FAILURE,
                })??;
        Ok(Self {
            window,
            signals,
            locks,
            changed,
        })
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

fn instructions(trial: &Trial, seconds: u64, language: Language, stage: Stage) -> String {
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
        (Trial::Live, elapsed) if elapsed < trial.duration_secs() => {
            live::instructions(stage, trial.duration_secs() - elapsed)
        }
        (Trial::Apply(lights), elapsed) if elapsed < trial.duration_secs() => {
            let ms = elapsed * 1_000;
            let (title, detail) = if ms >= apply_trial::ENGLISH {
                (
                    "영문 예시",
                    "알파벳과 스페이스바의 색이 바뀌고\r\n위쪽 숫자 줄이 꺼지는지 보세요.".into(),
                )
            } else if !lights.idle_enabled {
                (
                    "한글 예시",
                    "유휴 조명이 꺼져 있어 감광과 소등을 건너뜁니다.".into(),
                )
            } else if ms >= apply_trial::WAKE {
                ("한글 예시 · 복귀", "처음 밝기로 돌아오는지 보세요.".into())
            } else if ms >= apply_trial::DARK {
                ("소등", "조명이 모두 꺼지는 구간입니다.".into())
            } else if ms >= apply_trial::DIM {
                (
                    "한글 예시 · 감광",
                    format!("저장 밝기의 {}%를 표시합니다.", lights.dim_factor_pct),
                )
            } else {
                ("한글 예시", "알파벳과 위쪽 숫자 줄을 함께 보세요.".into())
            };
            format!(
                "저장 밝기 {}%     ·     {title}     ·     {}초 남음\r\n\r\n\
                 {detail}\r\n\r\n키를 누르거나 다른 창으로 이동하지 마세요.",
                lights.brightness_pct,
                trial.duration_secs() - elapsed
            )
        }
        (Trial::Status, elapsed) if elapsed < trial.duration_secs() => {
            let (title, detail) = match elapsed {
                0..=4 => (
                    "1 / 5     시작 시점의 상태   ·   밝기 80%",
                    "숫자패드     잔량 한 자리 또는 충전 점멸\r\n\
                     F1~4  CPU   ·   F5~8  RAM   ·   F9~12  GPU\r\n\
                     Caps · Num · Scroll     켜짐 빨강   ·   꺼짐 초록",
                ),
                5..=7 => (
                    "2 / 5     충전 표시 미리 보기",
                    "숫자패드 0~9가 함께 초록색으로 깜빡입니다.\r\n\
                     충전 케이블은 그대로 두세요.",
                ),
                8..=9 => (
                    "3 / 5     유휴 상태 미리 보기",
                    "조명 밝기가 낮아지는지 보세요.",
                ),
                10 => ("4 / 5     소등", "조명이 1초 동안 꺼집니다."),
                _ => (
                    "5 / 5     시작 시점의 상태   ·   밝기 80%",
                    "처음 조명이 돌아왔는지 보세요.\r\n\
                     시험이 끝나면 원래 키보드 모드로 돌아갑니다.",
                ),
            };
            format!(
                "{title}     ·     {}초 남음\r\n\r\n{detail}\r\n\r\n\
                 키를 누르거나 다른 창으로 이동하지 마세요.",
                trial.duration_secs() - elapsed
            )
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
    // GetKeyState reflects the calling thread's input queue. Sample the
    // three toggle bits on the foreground UI thread, never from HID code.
    fn lock_snapshot(&self) -> Locks {
        // SAFETY: handle comparison and read-only queries of fixed key IDs.
        unsafe {
            if GetForegroundWindow() != self.hwnd {
                return Locks::default();
            }
            let toggle = |vk: u16| Some(GetKeyState(i32::from(vk)) & 1 != 0);
            Locks {
                caps: toggle(VK_CAPITAL),
                num: toggle(VK_NUMLOCK),
                scroll: toggle(VK_SCROLL),
            }
        }
    }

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
                    Trial::Ime(_) => w!("Glance  ·  K100 날개셋 영문 복귀 시험"),
                    Trial::Status => w!("Glance  ·  K100과 MX Master 3S 상태 조명 시험"),
                    Trial::Live => w!("Glance  ·  K100 잠금 키와 유휴 조명 시험"),
                    Trial::Apply(_) => w!("Glance  ·  K100 저장 밝기 시험"),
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
                if trial.supports_escape() {
                    w!("시험 중단  (Esc)")
                } else {
                    w!("시험 중단")
                },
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
                if trial.supports_escape()
                    && msg.message == WM_KEYDOWN
                    && msg.wParam == usize::from(VK_ESCAPE)
                {
                    break;
                }
                if let Some(live) = &signals.live
                    && matches!(
                        msg.message,
                        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP
                    )
                    && matches!(msg.wParam as u16, VK_CAPITAL | VK_NUMLOCK | VK_SCROLL)
                {
                    live.update(self.lock_snapshot());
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
                let stage = signals
                    .live
                    .as_ref()
                    .map_or(Stage::Flip, live::Shared::stage);
                if shown != Some((second, language, stage)) {
                    shown = Some((second, language, stage));
                    let text: Vec<u16> = instructions(trial, second, language, stage)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_guide_tracks_saved_values_and_automatic_transitions() {
        let mut lights = crate::config::Config::default().lights;
        lights.brightness_pct = 73;
        lights.idle_enabled = true;
        lights.dim_factor_pct = 27;
        let render = |lights, second| {
            instructions(
                &Trial::Apply(lights),
                second,
                Language::Unknown,
                Stage::Flip,
            )
        };
        assert!(Trial::Apply(lights).supports_escape());
        for second in 0..15 {
            let text = render(lights, second);
            assert!(text.contains("저장 밝기 73%"));
            assert!(text.contains(&format!("{}초 남음", 15 - second)));
            assert!(text.lines().count() <= 7);
            let expected = match second {
                0..=3 => "알파벳과 위쪽 숫자 줄",
                4..=6 => "저장 밝기의 27%",
                7..=8 => "소등",
                9..=11 => "처음 밝기",
                _ => "영문 예시",
            };
            assert!(text.contains(expected));
        }
        assert!(render(lights, 15).starts_with("복귀 중"));
        lights.idle_enabled = false;
        for second in 0..12 {
            assert!(render(lights, second).contains("건너뜁니다"));
        }
        assert!(render(lights, 12).contains("영문 예시"));
    }

    #[test]
    fn status_guide_counts_down_without_asking_for_input() {
        let trial = Trial::Status;
        assert_eq!(trial.duration_secs(), 15);
        for (phase, elapsed) in [(1, 0..5), (2, 5..8), (3, 8..10), (4, 10..11), (5, 11..15)] {
            for second in elapsed {
                let text = instructions(&trial, second, Language::Unknown, Stage::Flip);
                assert!(text.starts_with(&format!("{phase} / 5")));
                assert!(text.contains(&format!("{}초 남음", 15 - second)));
                assert!(text.contains("키를 누르거나 다른 창으로 이동하지 마세요."));
                assert!(text.lines().count() <= 7);
            }
        }
        assert!(instructions(&trial, 15, Language::Unknown, Stage::Flip).starts_with("복귀 중"));
    }
}

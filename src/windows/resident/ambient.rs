//! Read-only lighting inputs. Never attach input queues or inspect typed
//! data. Window identities are compared locally and never logged.
#[path = "indicator.rs"]
mod indicator;
pub(super) use indicator::{calibrate, stop_calibration};

use crate::{
    desk_trial::Desktop,
    lights::{Language, Locks},
};
use std::{
    cell::Cell,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::{SystemInformation::GetTickCount, Threading::GetCurrentProcessId},
    UI::{
        Input::{
            Ime::{IME_CMODE_NATIVE, ImmGetDefaultIMEWnd},
            KeyboardAndMouse::{
                GetKeyState, GetKeyboardLayout, GetLastInputInfo, LASTINPUTINFO, VK_CAPITAL,
                VK_NUMLOCK, VK_SCROLL,
            },
        },
        WindowsAndMessaging::{
            GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE, GUITHREADINFO,
            GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, HWND_BROADCAST, MSG,
            PM_NOREMOVE, PeekMessageW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT,
            SendMessageTimeoutW, WM_IME_CONTROL, WM_QUIT,
        },
    },
};

fn age_ms(now: u32, input: u32) -> u64 {
    let elapsed = now.wrapping_sub(input);
    // Reject apparent future events while allowing normal tick rollover.
    if elapsed > i32::MAX as u32 {
        0
    } else {
        u64::from(elapsed)
    }
}

fn idle_ms() -> u64 {
    let mut input = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: fixed-size session-local output. Both ticks use the same clock.
    unsafe {
        if GetLastInputInfo(&mut input) == 0 {
            return 0;
        }
        age_ms(GetTickCount(), input.dwTime)
    }
}

fn locks() -> Locks {
    // SAFETY: touch only this thread's queue without consuming messages.
    // Toggle bits are best effort, as a background queue can lag the UI.
    unsafe {
        let mut msg = MSG::default();
        if PeekMessageW(&mut msg, null_mut(), WM_QUIT, WM_QUIT, PM_NOREMOVE) != 0
            || GetForegroundWindow().is_null()
        {
            return Locks::default();
        }
        let toggle = |key: u16| Some(GetKeyState(i32::from(key)) & 1 != 0);
        Locks {
            caps: toggle(VK_CAPITAL),
            num: toggle(VK_NUMLOCK),
            scroll: toggle(VK_SCROLL),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Focus {
    active: HWND,
    input: HWND,
    thread: u32,
    process: u32,
    layout: usize,
}

impl Focus {
    fn current() -> Option<Self> {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let mut process = 0;
        // SAFETY: only use borrowed handles from a current foreground query.
        unsafe {
            if GetGUIThreadInfo(0, &mut info) == 0
                || info.hwndActive.is_null()
                || info.hwndActive != GetForegroundWindow()
                || info.hwndFocus.is_null()
                || info.flags
                    & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE | GUI_INMOVESIZE)
                    != 0
            {
                return None;
            }
            let thread = GetWindowThreadProcessId(info.hwndFocus, &mut process);
            if thread == 0
                || process == 0
                || process == GetCurrentProcessId()
                || GetWindowThreadProcessId(info.hwndActive, null_mut()) != thread
            {
                return None;
            }
            Some(Self {
                active: info.hwndActive,
                input: info.hwndFocus,
                thread,
                process,
                layout: GetKeyboardLayout(thread) as usize,
            })
        }
    }

    fn ime(self) -> Option<HWND> {
        let mut process = 0;
        // SAFETY: only query the focused thread's own default IME window.
        unsafe {
            let hwnd = ImmGetDefaultIMEWnd(self.input);
            (!hwnd.is_null()
                && hwnd != HWND_BROADCAST
                && GetWindowThreadProcessId(hwnd, &mut process) == self.thread
                && process == self.process)
                .then_some(hwnd)
        }
    }
}

// These two legacy IME queries have no compatibility guarantee on modern
// TSF providers. See docs/WINDOWS-INTEGRATION.md and the P3 focus trials.
enum Query {
    Open = 5,
    Conversion = 1,
}

fn korean(focus: Focus, ime: HWND) -> Option<Language> {
    let start = Instant::now();
    let get = |query: Query| {
        if Focus::current() != Some(focus) || focus.ime() != Some(ime) {
            return None;
        }
        let remaining = Duration::from_millis(10).checked_sub(start.elapsed())?;
        let timeout = remaining.as_millis().min(3) as u32;
        if timeout == 0 {
            return None;
        }
        let mut result = 0;
        // SAFETY: fixed GET only, no pointer payload. The receiver is a
        // single foreign thread, never our own UI or a broadcast target.
        let sent = unsafe {
            SendMessageTimeoutW(
                ime,
                WM_IME_CONTROL,
                query as usize,
                0,
                SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                timeout,
                &mut result,
            )
        };
        (sent != 0).then_some(result)
    };
    if get(Query::Open)? != 1 {
        return None;
    }
    let mode = u32::try_from(get(Query::Conversion)?).ok()?;
    if get(Query::Open)? != 1
        || focus.ime() != Some(ime)
        || Focus::current() != Some(focus)
        || start.elapsed() > Duration::from_millis(10)
    {
        return None;
    }
    match mode {
        IME_CMODE_NATIVE => Some(Language::Korean),
        0 => Some(Language::English),
        _ => None,
    }
}

// The tested third-party IME returned OpenNative even in English mode.
// Require evidence that this same focused IME can report both modes.
#[derive(Clone, Copy)]
struct Modes {
    focus: Focus,
    ime: HWND,
    last: Instant,
    korean: bool,
    english: bool,
}

thread_local! {
    static MODES: Cell<Option<Modes>> = const { Cell::new(None) };
}

fn language() -> Option<Language> {
    let previous = MODES.take();
    let focus = Focus::current()?;
    match focus.layout as u16 {
        0x0409 => return (Focus::current() == Some(focus)).then_some(Language::English),
        0x0412 => {}
        _ => return None,
    }
    if let Some(language) = indicator::current(focus) {
        return Some(language);
    }
    let ime = focus.ime()?;
    let mode = korean(focus, ime)?;
    let modes = observe(previous, focus, ime, mode, Instant::now());
    MODES.set(Some(modes));
    (modes.korean && modes.english).then_some(mode)
}

fn observe(
    previous: Option<Modes>,
    focus: Focus,
    ime: HWND,
    mode: Language,
    now: Instant,
) -> Modes {
    let prior = previous.filter(|p| {
        p.focus == focus && p.ime == ime && now.duration_since(p.last) < Duration::from_secs(1)
    });
    Modes {
        focus,
        ime,
        last: now,
        korean: mode == Language::Korean || prior.is_some_and(|p| p.korean),
        english: mode == Language::English || prior.is_some_and(|p| p.english),
    }
}

pub(in crate::windows) fn desktop() -> Desktop {
    Desktop {
        idle_ms: idle_ms(),
        locks: locks(),
        language: language().unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_tick_handles_rollover_and_future_input() {
        assert_eq!(age_ms(1000, 125), 875);
        assert_eq!(age_ms(5, u32::MAX - 4), 10);
        assert_eq!(age_ms(100, 101), 0);
    }

    #[test]
    fn fixed_ime_flags_and_focus_or_time_gaps_never_prove_a_mode_change() {
        // Only compare identity in this test, no Win32 calls or live handles.
        let focus = Focus {
            active: null_mut(),
            input: null_mut(),
            thread: 1,
            process: 2,
            layout: 0x0412,
        };
        let at = Instant::now();
        let mut seen = None;
        for _ in 0..94 {
            let sample = observe(seen, focus, null_mut(), Language::Korean, at);
            assert!(sample.korean && !sample.english);
            seen = Some(sample);
        }
        let fresh = observe(seen, focus, null_mut(), Language::English, at);
        assert!(fresh.korean && fresh.english);
        let other = Focus { thread: 2, ..focus };
        for (target, now) in [(other, at), (focus, at + Duration::from_secs(1))] {
            let next = observe(Some(fresh), target, null_mut(), Language::English, now);
            assert!(next.english && !next.korean);
        }
    }
}

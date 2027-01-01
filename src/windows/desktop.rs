//! One Win+D chord per confirmed thumb click. Delivery to the input queue
//! does not prove that the shell showed the desktop or restored the guide.
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::HWND,
        System::Threading::GetCurrentProcessId,
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
                KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_D,
                VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
            },
            WindowsAndMessaging::{
                FindWindowExW, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE,
                GUI_SYSTEMMENUMODE, GUITHREADINFO, GetClassNameW, GetForegroundWindow,
                GetGUIThreadInfo, GetShellWindow, GetWindowThreadProcessId,
            },
        },
    },
    w,
};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Foreground,
    KeysHeld,
    Blocked,
    Partial,
    ReleaseFailed,
}

fn owner(hwnd: HWND) -> Option<u32> {
    if hwnd.is_null() {
        return None;
    }
    let mut pid = 0;
    // SAFETY: the out parameter lives through the call. Reject stale handles.
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    (thread != 0 && pid != 0).then_some(pid)
}

pub(super) fn desktop_foreground() -> Option<HWND> {
    // SAFETY: these are borrowed window handles. No window text is read.
    // Explorer's class names are conventions, so fail closed on other shells.
    unsafe {
        let foreground = GetForegroundWindow();
        let shell = GetShellWindow();
        let pid = owner(shell)?;
        if owner(foreground)? != pid {
            return None;
        }
        let mut class = [0u16; 32];
        let len = GetClassNameW(foreground, class.as_mut_ptr(), class.len() as i32);
        let name = class[..len as usize].iter().copied();
        let desktop = if name.clone().eq("Progman".encode_utf16()) {
            foreground == shell
        } else if name.eq("WorkerW".encode_utf16()) {
            // Explorer uses WorkerW for other surfaces too.
            let view = FindWindowExW(foreground, null_mut(), w!("SHELLDLL_DefView"), null());
            owner(view)? == pid
        } else {
            false
        };
        (desktop && GetForegroundWindow() == foreground).then_some(foreground)
    }
}

pub(super) fn toggle(expected: HWND) -> Result<(), Error> {
    // SAFETY: the caller supplies the guide or the previously observed desktop.
    // Recheck focus immediately before sending. Windows has no atomic way to
    // bind SendInput to a foreground window.
    unsafe {
        if expected.is_null()
            || GetForegroundWindow() != expected
            || (owner(expected) != Some(GetCurrentProcessId())
                && desktop_foreground() != Some(expected))
        {
            return Err(Error::Foreground);
        }
    }
    send(expected, || true)
}

/// A short-lived comparison token for the opt-in tray pilot only. It owns
/// no HWND, carries no window text and never leaves the process.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Foreground {
    window: usize,
    pid: u32,
}

impl Foreground {
    pub(super) fn window(self) -> usize {
        self.window
    }

    pub(super) fn capture() -> Option<Self> {
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: all handles are borrowed. Query only the current GUI
        // thread and reject menu loops, drags and transient foregrounds.
        unsafe {
            let current = GetForegroundWindow();
            let pid = owner(current)?;
            (GetGUIThreadInfo(0, &mut gui) != 0
                && gui.hwndActive == current
                && gui.hwndCapture.is_null()
                && gui.flags
                    & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)
                    == 0
                && keys_up()
                && GetForegroundWindow() == current)
                .then_some(Self {
                    window: current as usize,
                    pid,
                })
        }
    }

    pub(super) fn toggle(self, live: impl FnOnce() -> bool) -> Result<(), Error> {
        if Self::capture() != Some(self) {
            return Err(Error::Foreground);
        }
        send(self.window as HWND, live)
    }
}

fn keys_up() -> bool {
    // SAFETY: inspect only the current down bit of the chord and modifiers.
    [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_D]
        .into_iter()
        .all(|key| unsafe { GetAsyncKeyState(key.into()) >= 0 })
}

fn send(expected: HWND, live: impl FnOnce() -> bool) -> Result<(), Error> {
    if !keys_up() {
        return Err(Error::KeysHeld);
    }
    // SAFETY: each slice contains initialized inputs valid for this call.
    // Windows cannot bind a SendInput batch atomically to the checked HWND.
    unsafe {
        if GetForegroundWindow() != expected || !live() {
            return Err(Error::Foreground);
        }
        dispatch(|keys| SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32))
    }
}

fn key(code: VIRTUAL_KEY, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn dispatch(mut send: impl FnMut(&[INPUT]) -> u32) -> Result<(), Error> {
    let chord = [
        key(VK_LWIN, KEYEVENTF_EXTENDEDKEY),
        key(VK_D, 0),
        key(VK_D, KEYEVENTF_KEYUP),
        key(VK_LWIN, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
    ];
    // Never retry the chord. Release only keys left down by a partial batch.
    let release = match send(&chord) {
        4 => return Ok(()),
        1 | 3 => &chord[3..],
        2 => &chord[2..],
        _ => return Err(Error::Blocked),
    };
    if send(release) == release.len() as u32 {
        Err(Error::Partial)
    } else {
        Err(Error::ReleaseFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_chord_then_only_necessary_releases() {
        for (sent, releases, result) in [
            (0, 0, Err(Error::Blocked)),
            (1, 1, Err(Error::Partial)),
            (2, 2, Err(Error::Partial)),
            (3, 1, Err(Error::Partial)),
            (4, 0, Ok(())),
        ] {
            let mut calls = 0;
            let actual = dispatch(|keys| {
                calls += 1;
                let expected = [
                    (VK_LWIN, KEYEVENTF_EXTENDEDKEY),
                    (VK_D, 0),
                    (VK_D, KEYEVENTF_KEYUP),
                    (VK_LWIN, KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY),
                ];
                let count = if calls == 1 { 4 } else { releases };
                assert_eq!(keys.len(), count);
                for (input, &pair) in keys.iter().zip(&expected[4 - count..]) {
                    assert_eq!(input.r#type, INPUT_KEYBOARD);
                    // SAFETY: key() initializes the keyboard member.
                    let keyboard = unsafe { input.Anonymous.ki };
                    assert_eq!((keyboard.wVk, keyboard.dwFlags), pair);
                }
                if calls == 1 { sent } else { releases as u32 }
            });
            assert_eq!(actual, result);
            assert_eq!(calls, if releases == 0 { 1 } else { 2 });
        }
    }

    #[test]
    fn failed_release_is_reported_without_retry() {
        let mut responses = [2, 0].into_iter();
        assert_eq!(
            dispatch(|_| responses.next().unwrap()),
            Err(Error::ReleaseFailed)
        );
    }
}

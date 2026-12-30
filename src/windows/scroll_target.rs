//! Both trials require the foreground browser to display the local fixture.
//! Only the scroll trial can dispatch input. No title, path or pointer data
//! is logged.
mod focus;
pub(super) use focus::FocusTarget;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT, WAIT_TIMEOUT},
    Graphics::Gdi::{PtInRect, ScreenToClient},
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        QueryFullProcessImageNameW, WaitForSingleObject,
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_HWHEEL, MOUSEINPUT,
            SendInput, VK_CONTROL, VK_ESCAPE, VK_LBUTTON, VK_LWIN, VK_MBUTTON, VK_MENU, VK_RBUTTON,
            VK_RWIN, VK_SHIFT, VK_XBUTTON1, VK_XBUTTON2,
        },
        WindowsAndMessaging::{
            GA_ROOT, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE,
            GUITHREADINFO, GetAncestor, GetClassNameW, GetClientRect, GetCursorPos,
            GetForegroundWindow, GetGUIThreadInfo, GetWindowTextW, GetWindowThreadProcessId,
            IsIconic, IsWindowVisible, WindowFromPoint,
        },
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Foreground,
    Browser,
    Cancelled,
    Inactive,
    KoreanLayoutRequired,
    KeysHeld,
    PointerOutside,
    BadDelta,
    Blocked,
    Stale,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Browser {
    Chromium,
    Firefox,
}

impl Browser {
    fn class(name: &[u16]) -> Option<Self> {
        if name.iter().copied().eq("Chrome_WidgetWin_1".encode_utf16()) {
            Some(Self::Chromium)
        } else if name.iter().copied().eq("MozillaWindowClass".encode_utf16()) {
            Some(Self::Firefox)
        } else {
            None
        }
    }

    fn accepts(self, path: &[u16]) -> bool {
        let Some((_, name)) = path.rsplit_once(|c| *c == b'\\' as u16) else {
            return false;
        };
        let names: &[&str] = match self {
            Self::Chromium => &[
                "chrome.exe",
                "msedge.exe",
                "whale.exe",
                "brave.exe",
                "vivaldi.exe",
                "opera.exe",
            ],
            Self::Firefox => &["firefox.exe"],
        };
        names.iter().any(|expected| {
            name.len() == expected.len()
                && name
                    .iter()
                    .zip(expected.bytes())
                    .all(|(&unit, b)| u8::try_from(unit).is_ok_and(|a| a.eq_ignore_ascii_case(&b)))
        })
    }

    fn verify(self, pid: u32) -> Result<OwnedHandle, Error> {
        // SAFETY: the owned handle pins the original process for the whole
        // trial. Query its image once, only after the fixture marker matches.
        unsafe {
            let raw = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            );
            if raw.is_null() {
                return Err(Error::Browser);
            }
            let process = OwnedHandle::from_raw_handle(raw);
            let mut image = [0u16; 1024];
            let mut len = image.len() as u32;
            if QueryFullProcessImageNameW(raw, 0, image.as_mut_ptr(), &mut len) == 0
                || !self.accepts(&image[..len as usize])
            {
                return Err(Error::Browser);
            }
            Ok(process)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Window {
    hwnd: HWND,
    pid: u32,
    thread: u32,
    browser: Browser,
}

type MarkerParser = fn(&str, &[u16]) -> Option<(u8, u8)>;

impl Window {
    fn foreground() -> Option<Self> {
        // SAFETY: only borrowed window handles and local output buffers.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null()
                || IsWindowVisible(hwnd) == 0
                || IsIconic(hwnd) != 0
                || GetAncestor(hwnd, GA_ROOT) != hwnd
            {
                return None;
            }
            let mut pid = 0;
            let thread = GetWindowThreadProcessId(hwnd, &mut pid);
            if thread == 0 || pid == 0 || pid == std::process::id() {
                return None;
            }
            let mut class = [0u16; 32];
            let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
            let browser = Browser::class(&class[..len as usize])?;
            Some(Self {
                hwnd,
                pid,
                thread,
                browser,
            })
        }
    }

    fn marker(self, nonce: &str, parse: MarkerParser) -> Option<(u8, u8)> {
        // The foreground browser is in another process. Read only enough
        // for "Glance-" + 32 hex digits + "-A0 " and the terminator.
        let mut prefix = [0u16; 44];
        // SAFETY: the buffer's size is in UTF-16 units, including the NUL.
        let len = unsafe { GetWindowTextW(self.hwnd, prefix.as_mut_ptr(), prefix.len() as i32) };
        parse(nonce, &prefix[..len as usize])
    }

    fn gui(self) -> Result<GUITHREADINFO, Error> {
        // SAFETY: local output only. Refuse modal menus or focus outside
        // the foreground window's own tree.
        unsafe {
            let mut ui = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if GetGUIThreadInfo(self.thread, &mut ui) == 0
                || ui.hwndActive != self.hwnd
                || ui.hwndFocus.is_null()
                || GetAncestor(ui.hwndFocus, GA_ROOT) != self.hwnd
                || ui.flags
                    & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)
                    != 0
            {
                return Err(Error::Inactive);
            }
            Ok(ui)
        }
    }

    fn ready(self) -> Result<(), Error> {
        if !self.gui()?.hwndCapture.is_null() {
            return Err(Error::Inactive);
        }
        // SAFETY: use only local outputs, no retained coordinates. Refuse
        // overlays and non-client / outside points before wheel dispatch.
        unsafe {
            for key in [
                VK_CONTROL,
                VK_SHIFT,
                VK_MENU,
                VK_LWIN,
                VK_RWIN,
                VK_LBUTTON,
                VK_RBUTTON,
                VK_MBUTTON,
                VK_XBUTTON1,
                VK_XBUTTON2,
            ] {
                if GetAsyncKeyState(key.into()) < 0 {
                    return Err(Error::KeysHeld);
                }
            }
            let mut pt = POINT::default();
            let mut area = RECT::default();
            if GetCursorPos(&mut pt) == 0
                || GetAncestor(WindowFromPoint(pt), GA_ROOT) != self.hwnd
                || ScreenToClient(self.hwnd, &mut pt) == 0
                || GetClientRect(self.hwnd, &mut area) == 0
                || PtInRect(&area, pt) == 0
            {
                return Err(Error::PointerOutside);
            }
            if GetForegroundWindow() != self.hwnd {
                return Err(Error::Foreground);
            }
        }
        Ok(())
    }
}

pub(super) struct Target {
    nonce: String,
    pinned: Option<(Window, OwnedHandle)>,
    active: Option<u8>,
    sent: u8,
    stopped: Option<Error>,
}

impl Target {
    pub(super) fn new(nonce: &str) -> Self {
        Self {
            nonce: nonce.to_owned(),
            pinned: None,
            active: None,
            sent: 0,
            stopped: None,
        }
    }

    fn check(&mut self) -> Result<Option<u8>, Error> {
        if let Some(e) = self.stopped {
            return Err(e);
        }
        // SAFETY: query current key state only, no input history.
        if unsafe { GetAsyncKeyState(VK_ESCAPE.into()) } < 0 {
            return Err(Error::Cancelled);
        }
        let window = Window::foreground();
        if let Some((pinned, process)) = &self.pinned {
            // SAFETY: the process handle is live and the wait is non-blocking.
            if window != Some(*pinned)
                || unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } != WAIT_TIMEOUT
            {
                return Err(Error::Foreground);
            }
        }
        let Some(window) = window else {
            return Ok(None);
        };
        let Some((state, mask)) = window.marker(&self.nonce, crate::mx_scroll::title) else {
            return if self.pinned.is_some() {
                Err(Error::Inactive)
            } else {
                Ok(None)
            };
        };
        if state == b'X' {
            return Err(Error::Cancelled);
        }
        if self.pinned.is_none() {
            self.pinned = Some((window, window.browser.verify(window.pid)?));
        }
        match state {
            b'W' if self.active.is_none() => Ok(None),
            b'A' => {
                window.ready()?;
                self.active = Some(mask);
                Ok(self.active)
            }
            _ => Err(Error::Inactive),
        }
    }

    pub(super) fn poll(&mut self) -> Result<Option<u8>, Error> {
        self.check().inspect_err(|&e| self.stopped = Some(e))
    }

    pub(super) fn send(&mut self, delta: i32, current: &dyn Fn() -> bool) -> Result<(), Error> {
        let previous = self.active;
        let result = dispatch(
            delta,
            previous,
            self.sent,
            || self.check(),
            current,
            |input| {
                // SAFETY: one fully initialized horizontal mouse input. SendInput
                // cannot bind to a window atomically. Never retry even on failure.
                unsafe { SendInput(1, input, size_of::<INPUT>() as i32) }
            },
        );
        match result {
            Ok(bit) => {
                self.sent |= bit;
                Ok(())
            }
            Err(e) => Err(*self.stopped.get_or_insert(e)),
        }
    }
}

fn dispatch(
    delta: i32,
    previous: Option<u8>,
    sent: u8,
    recheck: impl FnOnce() -> Result<Option<u8>, Error>,
    current: &dyn Fn() -> bool,
    send: impl FnOnce(&INPUT) -> u32,
) -> Result<u8, Error> {
    let bit = match delta {
        -120 => 1,
        120 => 2,
        _ => return Err(Error::BadDelta),
    };
    let mask = previous.ok_or(Error::Inactive)?;
    if (mask | sent) & bit != 0 {
        return Err(Error::Stale);
    }
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                mouseData: delta as u32,
                dwFlags: MOUSEEVENTF_HWHEEL,
                ..Default::default()
            },
        },
    };
    if recheck()? != previous || !current() {
        return Err(Error::Stale);
    }
    if send(&input) != 1 {
        return Err(Error::Blocked);
    }
    Ok(bit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_requires_exact_window_class_and_matching_basename() {
        let wide = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        let chrome = Browser::class(&wide("Chrome_WidgetWin_1")).unwrap();
        let firefox = Browser::class(&wide("MozillaWindowClass")).unwrap();
        assert!(chrome.accepts(&wide(r"C:\예시\Chrome.EXE")));
        assert!(chrome.accepts(&wide(r"C:\Browser\msedge.exe")));
        assert!(chrome.accepts(&wide(r"C:\Browser\whale.exe")));
        assert!(firefox.accepts(&wide(r"C:\Browser\firefox.exe")));
        assert!(Browser::class(&wide("Chrome_WidgetWin_10")).is_none());
        assert!(Browser::class(&wide("MozillaWindowClass ")).is_none());
        assert!(!firefox.accepts(&wide(r"C:\Browser\chrome.exe")));
        for name in [
            "chrome.exe",
            r"C:\Browser\firefox.exe",
            r"C:\Browser\notchrome.exe",
            r"C:\chrome.exe\Browser.exe",
            r"C:\Browser\chrome.exe.bak",
            r"C:\Browser\chrōme.exe",
        ] {
            assert!(!chrome.accepts(&wide(name)));
        }
    }

    #[test]
    fn only_one_signed_horizontal_step_per_direction_is_allowed() {
        for (delta, bit) in [(-120, 1), (120, 2)] {
            let sent = dispatch(
                delta,
                Some(0),
                0,
                || Ok(Some(0)),
                &|| true,
                |input| {
                    assert_eq!(input.r#type, INPUT_MOUSE);
                    // SAFETY: dispatch initializes only the mouse member.
                    let mouse = unsafe { input.Anonymous.mi };
                    assert_eq!(mouse.dwFlags, MOUSEEVENTF_HWHEEL);
                    assert_eq!(mouse.mouseData as i32, delta);
                    assert_eq!(
                        (mouse.dx, mouse.dy, mouse.time, mouse.dwExtraInfo),
                        (0, 0, 0, 0)
                    );
                    1
                },
            );
            assert_eq!(sent, Ok(bit));
            for (previous, sent) in [(Some(0), bit), (Some(bit), 0), (Some(7), 3)] {
                assert_eq!(
                    dispatch(
                        delta,
                        previous,
                        sent,
                        || panic!(),
                        &|| panic!(),
                        |_| panic!()
                    ),
                    Err(Error::Stale)
                );
            }
        }
        for delta in [i32::MIN, -121, -119, 0, 1, 119, 121, i32::MAX] {
            assert_eq!(
                dispatch(delta, Some(0), 0, || panic!(), &|| panic!(), |_| panic!()),
                Err(Error::BadDelta)
            );
        }
    }

    #[test]
    fn recheck_before_final_guard_and_no_retry_if_blocked() {
        for (previous, next, expected) in [
            (None, Ok(Some(0)), Error::Inactive),
            (Some(0), Ok(None), Error::Stale),
            (Some(0), Ok(Some(1)), Error::Stale),
            (Some(0), Err(Error::Foreground), Error::Foreground),
            (Some(0), Err(Error::KeysHeld), Error::KeysHeld),
            (Some(0), Err(Error::PointerOutside), Error::PointerOutside),
            (Some(0), Err(Error::Cancelled), Error::Cancelled),
        ] {
            assert_eq!(
                dispatch(120, previous, 0, || next, &|| panic!(), |_| panic!()),
                Err(expected)
            );
        }
        for pending in [false, true] {
            let checked = std::cell::Cell::new(false);
            let mut calls = 0;
            let result = dispatch(
                120,
                Some(1),
                1,
                || {
                    checked.set(true);
                    Ok(Some(1))
                },
                &|| {
                    assert!(checked.get());
                    !pending
                },
                |_| {
                    calls += 1;
                    0
                },
            );
            assert_eq!(calls, usize::from(!pending));
            assert_eq!(
                result,
                Err(if pending {
                    Error::Stale
                } else {
                    Error::Blocked
                })
            );
        }
    }
}

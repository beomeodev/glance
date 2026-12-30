//! Bounded compatibility probe for the browser's focused input thread.
//! The fixture stage controls prompts only. No key events enter this probe.
use super::{Error, Window};
use crate::{
    focus_trial::{Observation, Query, Reading, korean, marker},
    lights::Language,
};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{HWND, WAIT_TIMEOUT},
    System::Threading::WaitForSingleObject,
    UI::{
        Input::{Ime::ImmGetDefaultIMEWnd, KeyboardAndMouse::GetKeyboardLayout},
        WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, HWND_BROADCAST, SMTO_ABORTIFHUNG,
            SMTO_BLOCK, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_IME_CONTROL,
        },
    },
};

pub(in crate::windows) struct FocusTarget {
    window: Window,
    process: OwnedHandle,
    focus: HWND,
    layout: isize,
    declaration: u8,
}

impl FocusTarget {
    pub(in crate::windows) fn bind(nonce: &str) -> Result<Option<Self>, Error> {
        let Some(window) = Window::foreground() else {
            return Ok(None);
        };
        let declaration = match window.marker(nonce, marker) {
            None | Some((b'W', 0)) => return Ok(None),
            Some((b'X', _)) => return Err(Error::Cancelled),
            Some((mode @ (b'H' | b'E'), 0)) => mode,
            _ => return Err(Error::Stale),
        };
        let target = Self {
            declaration,
            window,
            process: window.browser.verify(window.pid)?,
            focus: window.gui()?.hwndFocus,
            // SAFETY: only obtain the layout identifier for this window thread.
            layout: unsafe { GetKeyboardLayout(window.thread) } as isize,
        };
        if target.phase(nonce) != Some(0) {
            return Err(Error::Inactive);
        }
        if target.layout as u16 != 0x0412 {
            return Err(Error::KoreanLayoutRequired);
        }
        Ok(Some(target))
    }

    pub(in crate::windows) fn initial(&self) -> Language {
        if self.declaration == b'H' {
            Language::Korean
        } else {
            Language::English
        }
    }

    fn same_thread(&self, hwnd: HWND) -> bool {
        let mut pid = 0;
        // SAFETY: the borrowed HWND is queried using only a local output.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        thread == self.window.thread && pid == self.window.pid
    }

    pub(in crate::windows) fn phase(&self, nonce: &str) -> Option<u8> {
        // SAFETY: the owned handle pins the browser. The wait never blocks.
        if unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } != WAIT_TIMEOUT
            || Window::foreground() != Some(self.window)
            || self.window.gui().ok()?.hwndFocus != self.focus
            || !self.same_thread(self.focus)
        {
            return None;
        }
        let (initial, phase) = self.window.marker(nonce, marker)?;
        if initial != self.declaration {
            return None;
        };
        // SAFETY: compare borrowed handles again after the marker read.
        (unsafe {
            GetForegroundWindow() == self.window.hwnd
                && GetKeyboardLayout(self.window.thread) as isize == self.layout
        })
        .then_some(phase)
    }

    fn ime(&self) -> Option<HWND> {
        // SAFETY: query the default IME window for the verified focus only.
        let ime = unsafe { ImmGetDefaultIMEWnd(self.focus) };
        (!ime.is_null() && ime != HWND_BROADCAST && self.same_thread(ime)).then_some(ime)
    }

    pub(in crate::windows) fn read(&self, nonce: &str) -> Option<Observation> {
        let start = self.phase(nonce)?;
        if start == 6 {
            return Some(Observation {
                step: start,
                ..Default::default()
            });
        }
        let mut current = Some(start);
        let mut conversion = None;
        let sample = if let Some(ime) = self.ime() {
            let reading = korean(|query| {
                current = self.phase(nonce);
                if current != Some(start) || self.ime() != Some(ime) {
                    return None;
                }
                let value = query.get(ime);
                if query == Query::Conversion {
                    conversion = value;
                }
                value
            });
            current?;
            if self.ime() != Some(ime) {
                Reading::NoIme
            } else {
                reading
            }
        } else {
            Reading::NoIme
        };
        let end = self.phase(nonce)?;
        // A timer transition can land inside the bounded GETs. Discard that
        // sample without counting an ordinary stage change as a focus loss.
        if end != start {
            return Some(Observation {
                step: end,
                ..Default::default()
            });
        }
        if !matches!(sample, Reading::Mode(_)) {
            conversion = None;
        }
        Some(Observation {
            step: end,
            reading: sample,
            conversion,
            ..Default::default()
        })
    }
}

impl Query {
    fn get(self, hwnd: HWND) -> Option<u32> {
        let mut reply = 0usize;
        // SAFETY: a single verified IME HWND on another process's thread,
        // one of two fixed GETs, no pointer payload. The output is local.
        let ok = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_IME_CONTROL,
                self as usize,
                0,
                SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                40,
                &mut reply,
            )
        };
        // A successful reply of zero is valid for both queries.
        if ok == 0 {
            return None;
        }
        u32::try_from(reply).ok()
    }
}

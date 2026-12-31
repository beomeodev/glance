//! Restrict the trial to the selected local browser field and keyboard
//! layout. Never ask the browser for IMM flags or input.
use super::{Error, Window};
use crate::{focus_trial::marker, lights::Language};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{HWND, WAIT_TIMEOUT},
    System::Threading::WaitForSingleObject,
    UI::{
        Input::KeyboardAndMouse::GetKeyboardLayout,
        WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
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
}

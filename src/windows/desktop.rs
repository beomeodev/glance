//! Ask Explorer to show or restore the desktop without synthesizing any keys.
//! A successful request does not prove that the shell changed the foreground.
mod explorer;
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::{HWND, S_OK},
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            Threading::GetCurrentProcessId,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, VK_CONTROL, VK_D, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
            },
            WindowsAndMessaging::{
                FindWindowExW, FindWindowW, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE,
                GUI_SYSTEMMENUMODE, GUITHREADINFO, GetClassNameW, GetForegroundWindow,
                GetGUIThreadInfo, GetShellWindow, GetWindowThreadProcessId, IsWindowVisible,
            },
        },
    },
    core::HRESULT,
    w,
};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Foreground,
    KeysHeld,
    Initialize(HRESULT),
    Explorer(&'static str, HRESULT),
    ShellChanged,
    Toggle(HRESULT),
    Taskbar(&'static str),
    Invoke(HRESULT),
}

pub(super) fn owner(hwnd: HWND) -> Option<u32> {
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

// Borrowed identities only. No COM pointers or owned UI objects cross threads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Taskbar {
    pub(super) shell: usize,
    pub(super) window: usize,
    pub(super) pid: u32,
}

impl Taskbar {
    pub(super) fn capture() -> Option<Self> {
        // SAFETY: query only the primary taskbar of the current shell.
        let (shell, window) =
            unsafe { (GetShellWindow(), FindWindowW(w!("Shell_TrayWnd"), null())) };
        let pid = owner(shell)?;
        (owner(window)? == pid && unsafe { IsWindowVisible(window) } != 0).then_some(Self {
            shell: shell as usize,
            window: window as usize,
            pid,
        })
    }
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: one successful initialization on this thread, including S_FALSE.
        unsafe { CoUninitialize() }
    }
}

pub(super) struct Desktop {
    shell: explorer::Automation,
    window: HWND,
    process: u32,
    // Drop all interface references before leaving the STA.
    _apartment: Apartment,
}

impl Desktop {
    pub(super) fn open() -> Result<Self, Error> {
        let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        // SAFETY: balance every successful initialization with the guard.
        let hr = unsafe { CoInitializeEx(null(), flags) };
        if hr < 0 {
            return Err(Error::Initialize(hr));
        }
        let apartment = Apartment;
        // SAFETY: this is a borrowed handle. Recheck it before every request.
        let window = unsafe { GetShellWindow() };
        let process = owner(window).ok_or(Error::ShellChanged)?;
        Ok(Self {
            shell: explorer::Automation::bind()?,
            window,
            process,
            _apartment: apartment,
        })
    }

    pub(super) fn same_shell(&self) -> bool {
        // SAFETY: no ownership transfer or cross-process memory access.
        unsafe { GetShellWindow() == self.window && owner(self.window) == Some(self.process) }
    }

    pub(super) fn toggle_guide(&self, expected: HWND) -> Result<(), Error> {
        // SAFETY: the caller supplies the guide or the observed desktop.
        if expected.is_null()
            || (owner(expected) != Some(unsafe { GetCurrentProcessId() })
                && desktop_foreground() != Some(expected))
        {
            return Err(Error::Foreground);
        }
        if !self.same_shell() {
            return Err(Error::ShellChanged);
        }
        if !keys_up() {
            return Err(Error::KeysHeld);
        }
        // SAFETY: compare the borrowed HWND right before the single request.
        if unsafe { GetForegroundWindow() } != expected {
            return Err(Error::Foreground);
        }
        // The shell may have acted even if a call fails. Never retry.
        let hr = self.shell.toggle();
        if hr != S_OK {
            return Err(Error::Toggle(hr));
        }
        Ok(())
    }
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
}

/// Only a set high bit is positive evidence. Zero can also mean the input
/// desktop is inaccessible. Never synthesize a release for the user's keys.
pub(super) fn win_down_detected() -> bool {
    [VK_LWIN, VK_RWIN]
        .into_iter()
        .any(|key| unsafe { GetAsyncKeyState(key.into()) < 0 })
}

pub(super) fn keys_up() -> bool {
    // SAFETY: check only the current down bit for the existing interlock.
    !win_down_detected()
        && [VK_CONTROL, VK_MENU, VK_SHIFT, VK_D]
            .into_iter()
            .all(|key| unsafe { GetAsyncKeyState(key.into()) >= 0 })
}

//! Ask Explorer to show or restore the desktop without synthesizing any keys.
//! A successful request does not prove that the shell changed the foreground.
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, S_OK},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
                CoCreateInstance, CoInitializeEx, CoUninitialize,
            },
            Threading::GetCurrentProcessId,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, VK_CONTROL, VK_D, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
            },
            Shell::Shell,
            WindowsAndMessaging::{
                FindWindowExW, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE,
                GUI_SYSTEMMENUMODE, GUITHREADINFO, GetClassNameW, GetForegroundWindow,
                GetGUIThreadInfo, GetShellWindow, GetWindowThreadProcessId,
            },
        },
    },
    core::{GUID, HRESULT, IUnknown_Vtbl},
    w,
};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Foreground,
    KeysHeld,
    Initialize(HRESULT),
    CreateShell(HRESULT),
    Toggle(HRESULT),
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

// shldisp.h: IShellDispatch4 inherits the methods below in order.
// windows-sys supplies CLSID_Shell but not the interface definition.
const IID_SHELL_DISPATCH_4: GUID = GUID::from_u128(0xefd84b2d_4bcf_4298_be25_eb542a59fbda);

#[repr(C)]
struct ShellDispatch4 {
    base: IUnknown_Vtbl,
    _dispatch: [usize; 4],
    _shell_dispatch: [usize; 23],
    _shell_dispatch_2: [usize; 9],
    _add_to_recent: usize,
    _windows_security: usize,
    toggle_desktop: unsafe extern "system" fn(*mut c_void) -> HRESULT,
}
const _: () =
    assert!(std::mem::offset_of!(ShellDispatch4, toggle_desktop) == 41 * size_of::<usize>());

/// One reference on the calling STA. Acquire before arming any clicks so
/// activating the COM object cannot delay a pending desktop request.
pub(super) struct Desktop(*mut c_void);

impl Desktop {
    pub(super) fn open() -> Result<Self, Error> {
        let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        // SAFETY: balance both S_OK and S_FALSE here or in Drop. The raw
        // interface pointer keeps this owner on the initializing thread.
        unsafe {
            let init = CoInitializeEx(null(), flags);
            if init < 0 {
                return Err(Error::Initialize(init));
            }
            let mut ptr = null_mut();
            let hr = CoCreateInstance(
                &Shell,
                null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_SHELL_DISPATCH_4,
                &mut ptr,
            );
            if hr != S_OK || ptr.is_null() {
                CoUninitialize();
                return Err(Error::CreateShell(hr));
            }
            Ok(Self(ptr))
        }
    }

    fn table(&self) -> &ShellDispatch4 {
        // SAFETY: open obtained an owned reference to this exact interface.
        unsafe { &**self.0.cast::<*const ShellDispatch4>() }
    }

    pub(super) fn toggle_guide(&self, expected: HWND) -> Result<(), Error> {
        // SAFETY: the caller supplies the guide or the observed desktop.
        if expected.is_null()
            || (owner(expected) != Some(unsafe { GetCurrentProcessId() })
                && desktop_foreground() != Some(expected))
        {
            return Err(Error::Foreground);
        }
        self.toggle(expected, || true)
    }

    pub(super) fn toggle_pilot(
        &self,
        target: Foreground,
        live: impl FnOnce() -> bool,
    ) -> Result<(), Error> {
        if Foreground::capture() != Some(target) {
            return Err(Error::Foreground);
        }
        self.toggle(target.window as HWND, live)
    }

    fn toggle(&self, expected: HWND, live: impl FnOnce() -> bool) -> Result<(), Error> {
        if !keys_up() {
            return Err(Error::KeysHeld);
        }
        // SAFETY: compare the borrowed HWND right before the single request.
        if unsafe { GetForegroundWindow() } != expected || !live() {
            return Err(Error::Foreground);
        }
        // SAFETY: the method takes only the live IShellDispatch4 pointer.
        // The shell may have acted even if a call fails. Never retry.
        let hr = unsafe { (self.table().toggle_desktop)(self.0) };
        if hr != S_OK {
            return Err(Error::Toggle(hr));
        }
        Ok(())
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: release the owned interface before leaving this STA.
        unsafe {
            (self.table().base.Release)(self.0);
            CoUninitialize();
        }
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

fn keys_up() -> bool {
    // SAFETY: check only the current down bit for the existing interlock.
    !win_down_detected()
        && [VK_CONTROL, VK_MENU, VK_SHIFT, VK_D]
            .into_iter()
            .all(|key| unsafe { GetAsyncKeyState(key.into()) >= 0 })
}

//! One local test document, one identified foreground browser tab, two
//! possible horizontal wheel dispatches. No network server or browser hooks.
use super::{
    bolt_probe::{BoltError, check_controller},
    console, events,
    scroll_target::Target,
};
use crate::mx_scroll::{SECONDS, Trial};
use std::{
    fs::{File, OpenOptions, remove_file},
    io::{Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::OwnedHandle},
    path::PathBuf,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Storage::FileSystem::{FILE_SHARE_READ, GetDriveTypeW},
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateGuid, CoInitializeEx,
                CoUninitialize,
            },
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
    core::GUID,
    w,
};

const PAGE: &str = include_str!("../../tests/fixtures/mx-scroll.html");

struct Fixture {
    path: PathBuf,
    lock: Option<File>,
}

impl Fixture {
    fn open(nonce: &str) -> Result<Self, BoltError> {
        let path = std::env::temp_dir().join(format!("Glance-Scroll-{nonce}.html"));
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // Only a local fixed drive; never open a UNC or URL from the environment.
        if !path.is_absolute() || wide.len() < 4 || wide[1..3] != [58, 92] {
            return Err(BoltError::Fixture);
        }
        let root = [wide[0], 58, 92, 0];
        // SAFETY: root and the path passed to ShellExecuteW are NUL terminated.
        if unsafe { GetDriveTypeW(root.as_ptr()) } != 3
        /* DRIVE_FIXED */
        {
            return Err(BoltError::Fixture);
        }
        let body = PAGE.replace("__GLANCE_NONCE__", nonce);
        let mut writer = File::create_new(&path).map_err(|_| BoltError::Fixture)?;
        let mut page = Self { path, lock: None };
        let written = writer.write_all(body.as_bytes());
        drop(writer);
        written.map_err(|_| BoltError::Fixture)?;
        // Deny replacement while the browser opens it. Verify the bytes after
        // acquiring the lock. Do not execute a file from the release directory.
        let mut reader = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&page.path)
            .map_err(|_| BoltError::Fixture)?;
        let mut check = Vec::new();
        (&mut reader)
            .take(body.len() as u64 + 1)
            .read_to_end(&mut check)
            .map_err(|_| BoltError::Fixture)?;
        if check != body.as_bytes() {
            return Err(BoltError::Fixture);
        }
        page.lock = Some(reader);
        // SAFETY: STA is initialized. Pass only a local HTML filename to
        // the default open verb, with no parameters or command interpreter.
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                w!("open"),
                wide.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
        if result as isize <= 32 {
            return Err(BoltError::OpenPage);
        }
        Ok(page)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.lock.take());
        if remove_file(&self.path).is_err() {
            eprintln!("Glance could not remove the temporary scroll test page.");
        }
    }
}

struct Apartment;
impl Apartment {
    fn start() -> Result<Self, BoltError> {
        let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        // SAFETY: no reserved context. Drop balances success on this thread.
        if unsafe { CoInitializeEx(null(), flags) } < 0 {
            return Err(BoltError::OpenPage);
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this thread successfully initialized the apartment.
        unsafe { CoUninitialize() }
    }
}

fn nonce() -> Result<String, BoltError> {
    let mut id = GUID::default();
    // SAFETY: caller owns a writable GUID. Used solely as a per-run page tag.
    if unsafe { CoCreateGuid(&mut id) } < 0 {
        return Err(BoltError::Fixture);
    }
    Ok(format!(
        "{:08x}{:04x}{:04x}{:016x}",
        id.data1,
        id.data2,
        id.data3,
        u64::from_be_bytes(id.data4)
    ))
}

// A hidden top-level window receives broadcast power and session changes
// even while the foreground belongs to the browser. Never use it for input.
unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_WTSSESSION_CHANGE | WM_CLOSE | WM_QUERYENDSESSION | WM_ENDSESSION => {}
        WM_POWERBROADCAST if wp == PBT_APMSUSPEND as usize => {}
        // SAFETY: forward unchanged native arguments.
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    // SAFETY: user data is a latched flag, never a pointer.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
    }
    1
}

struct Session {
    class: WNDCLASSW,
    hwnd: HWND,
}
impl Session {
    fn new() -> Result<Self, BoltError> {
        // SAFETY: thread-local hidden window, static callback and name.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: w!("GlanceScrollSession"),
                ..Default::default()
            };
            if class.hInstance.is_null() || RegisterClassW(&class) == 0 {
                return Err(BoltError::ScrollSession);
            }
            let hwnd = CreateWindowExW(
                0,
                class.lpszClassName,
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                class.hInstance,
                null(),
            );
            let session = Self { class, hwnd };
            if hwnd.is_null() || WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) == 0
            {
                return Err(BoltError::ScrollSession);
            }
            Ok(session)
        }
    }

    fn ready(&self) -> bool {
        // SAFETY: drain this window only, and reject a sustained backlog.
        unsafe {
            let mut msg = MSG::default();
            for _ in 0..32 {
                if PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_REMOVE) == 0 {
                    return GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) == 0;
                }
                if msg.message == WM_QUIT {
                    return false;
                }
                DispatchMessageW(&msg);
            }
        }
        false
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: release only the private class and its window on the owning thread.
        unsafe {
            if !self.hwnd.is_null() {
                WTSUnRegisterSessionNotification(self.hwnd);
                DestroyWindow(self.hwnd);
            }
            UnregisterClassW(self.class.lpszClassName, self.class.hInstance);
        }
    }
}

pub(super) fn run(handle: &OwnedHandle, trial: &mut Trial) -> Result<(), BoltError> {
    check_controller()?;
    if console::interrupted() {
        return Err(BoltError::Cancelled);
    }
    let _com = Apartment::start()?;
    let session = Session::new()?;
    let tag = nonce()?;
    let mut target = Target::new(&tag);
    let start = Instant::now();
    let _page = Fixture::open(&tag)?;
    let mut failure = None;
    let result = events::watch_scheduled::<20>(
        handle,
        start,
        Duration::from_secs(SECONDS),
        |_| false,
        |packet, current| {
            let arrived = Instant::now();
            let mut step = || -> Result<bool, BoltError> {
                if !session.ready() {
                    return Err(BoltError::ScrollSession);
                }
                let mask = target.poll().map_err(BoltError::ScrollTarget)?;
                let elapsed = start.elapsed().as_millis() as u64;
                trial.advance(elapsed, packet, mask, current(), |delta| {
                    check_controller()?;
                    let fresh = || {
                        session.ready()
                            && arrived.elapsed() < Duration::from_millis(100)
                            && current()
                    };
                    target.send(delta, &fresh).map_err(BoltError::ScrollTarget)
                })
            };
            match step() {
                Ok(true) => Some(Instant::now() + Duration::from_millis(40)),
                Ok(false) => None,
                Err(e) => {
                    failure = Some(e);
                    None
                }
            }
        },
    );
    if let Some(e) = failure {
        return Err(e);
    }
    result.map_err(BoltError::Capture)?;
    trial.timeout();
    check_controller()
}

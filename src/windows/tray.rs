//! One native notification icon. Its owner thread also owns the modal menu,
//! so a menu left open or an unresponsive Explorer cannot delay HID cleanup.
pub(super) use crate::tray_trial::Event;
use std::{
    cell::{Cell, OnceCell},
    ffi::c_void,
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicPtr, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, ERROR_GEN_FAILURE, ERROR_TIMEOUT, GetLastError, HWND, LPARAM,
            LRESULT, POINT, SetLastError, WPARAM,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
            Threading::{CreateMutexW, GetCurrentProcessId},
        },
        UI::{
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    w,
};

pub(super) fn single_instance() -> Result<OwnedHandle, u32> {
    // SAFETY: session-local name, default ACL, no inherited handle or mutex
    // ownership. Keep the object alive by holding this reference until exit.
    unsafe {
        SetLastError(0);
        let raw = CreateMutexW(null(), 0, w!("Local\\Glance.Tray"));
        let error = GetLastError();
        if raw.is_null() {
            return Err(error);
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        if error == ERROR_ALREADY_EXISTS {
            return Err(error);
        }
        Ok(handle)
    }
}

const ICON: u32 = WM_APP + 1;
const STATUS: u32 = WM_APP + 2;
const STOP: u32 = WM_APP + 3;
const EDITING: u32 = WM_APP + 4;
static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

fn post(message: u32, value: usize) -> Result<(), u32> {
    let hwnd = WINDOW.load(Ordering::Acquire);
    let mut pid = 0;
    // SAFETY: use a private message, no pointer payload. Only target this
    // process. A null HWND would post to the caller's own queue.
    unsafe {
        if hwnd.is_null()
            || GetWindowThreadProcessId(hwnd, &mut pid) == 0
            || pid != GetCurrentProcessId()
            || PostMessageW(hwnd, message, value, 0) == 0
        {
            return Err(ERROR_GEN_FAILURE);
        }
    }
    Ok(())
}

/// Called from the console control handler. No allocation, wait or UI work.
pub(super) fn interrupt() {
    let _ = post(STOP, 0);
}

pub(super) struct Tray {
    events: Receiver<Event>,
    stopped: Arc<AtomicBool>,
    closed: Receiver<()>,
}

impl Tray {
    pub(super) fn open() -> Result<Self, u32> {
        Self::start(Panel::Hardware(None))
    }

    pub(super) fn open_settings() -> Result<Self, u32> {
        Self::start(Panel::Settings { editing: true })
    }

    fn start(initial: Panel) -> Result<Self, u32> {
        let (ready, opened) = sync_channel(0);
        let (tx, events) = sync_channel(1);
        let (done, closed) = sync_channel(1);
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        std::thread::Builder::new()
            .spawn(move || {
                match Window::new(tx, stop.clone(), initial) {
                    Ok(window) => {
                        WINDOW.store(window.hwnd, Ordering::Release);
                        if ready.send(Ok(())).is_ok() {
                            // SAFETY: the queue and hidden window belong to this thread.
                            unsafe {
                                let mut msg = MSG::default();
                                while !stop.load(Ordering::Acquire)
                                    && GetMessageW(&mut msg, null_mut(), 0, 0) > 0
                                {
                                    DispatchMessageW(&msg);
                                }
                            }
                        }
                        WINDOW.store(null_mut(), Ordering::Release);
                        UI.with(|ui| {
                            if let Some(ui) = ui.get() {
                                ui.interrupt();
                            }
                        });
                        drop(window);
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
                let _ = done.try_send(());
            })
            .map_err(|_| ERROR_GEN_FAILURE)?;
        opened
            .recv_timeout(Duration::from_secs(3))
            .map_err(|err| match err {
                RecvTimeoutError::Timeout => ERROR_TIMEOUT,
                RecvTimeoutError::Disconnected => ERROR_GEN_FAILURE,
            })??;
        Ok(Self {
            events,
            stopped,
            closed,
        })
    }

    pub(super) fn set_active(&self, active: bool) -> Result<(), u32> {
        post(STATUS, usize::from(active))
    }

    pub(super) fn set_editing(&self, editing: bool) -> Result<(), u32> {
        post(EDITING, usize::from(editing))
    }

    pub(super) fn interrupted(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    pub(super) fn wait(&self, timeout: Duration) -> Result<Event, u32> {
        if self.interrupted() {
            return Ok(Event::Interrupted);
        }
        let event = self.events.recv_timeout(timeout);
        // A queued pause/resume can never mask an observed interruption.
        if self.interrupted() {
            return Ok(Event::Interrupted);
        }
        match event {
            Ok(event) => Ok(event),
            Err(RecvTimeoutError::Timeout) => Ok(Event::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(ERROR_GEN_FAILURE),
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        interrupt();
        // Bound shutdown even if Explorer has stopped answering.
        let _ = self.closed.recv_timeout(Duration::from_millis(300));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Panel {
    // Hold back the hardware menu until the owner acknowledges the transition.
    Hardware(Option<bool>),
    Settings { editing: bool },
    Closing,
}

impl Panel {
    fn action(self) -> Option<Event> {
        match self {
            Self::Hardware(Some(true)) => Some(Event::Pause),
            Self::Hardware(Some(false)) => Some(Event::Resume),
            Self::Settings { editing: false } => Some(Event::Settings),
            _ => None,
        }
    }

    // The modal menu can dispatch a state change. Discard stale actions,
    // but let Exit reach the editor even while the main thread is busy.
    fn select(self, opened: Self, command: i32) -> Result<Option<Event>, ()> {
        match command {
            0 => Ok(None),
            1 if self != opened => Ok(None),
            1 => Ok(self.action()),
            2 if matches!(self, Self::Settings { editing: true }) => Ok(Some(Event::Interrupted)),
            2 => Ok(Some(Event::Exit)),
            _ => Err(()),
        }
    }
}

struct Ui {
    tx: SyncSender<Event>,
    stop: Arc<AtomicBool>,
    restarted: u32,
    panel: Cell<Panel>,
    menu: Cell<bool>,
}

thread_local! {
    static UI: OnceCell<Ui> = const { OnceCell::new() };
}

impl Ui {
    fn interrupt(&self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.tx.try_send(Event::Interrupted);
        // SAFETY: called only by the owner thread, including during a menu.
        unsafe {
            if self.menu.get() {
                EndMenu();
            }
            PostQuitMessage(0);
        }
    }

    fn popup(&self, hwnd: HWND) {
        let panel = self.panel.get();
        if matches!(panel, Panel::Hardware(None) | Panel::Closing)
            || self.stop.load(Ordering::Acquire)
            || self.menu.replace(true)
        {
            return;
        }
        let result = menu(hwnd, panel);
        self.menu.set(false);
        if self.stop.load(Ordering::Acquire) {
            return;
        }
        match result.and_then(|command| self.panel.get().select(panel, command)) {
            Ok(Some(Event::Interrupted)) | Err(()) => self.interrupt(),
            Ok(Some(event)) => {
                // Reserve the editor before publishing the request. Exit
                // remains available even before the window finishes opening.
                self.panel.set(match event {
                    Event::Settings => Panel::Settings { editing: true },
                    Event::Exit => Panel::Closing,
                    _ => Panel::Hardware(None),
                });
                if self.tx.try_send(event).is_err() {
                    self.interrupt();
                }
            }
            Ok(None) => {}
        }
    }
}

fn menu(hwnd: HWND, panel: Panel) -> Result<i32, ()> {
    let (title, label) = match panel {
        Panel::Hardware(Some(true)) => (w!("Glance  ·  제어 중"), w!("일시 중지")),
        Panel::Hardware(Some(false)) => (w!("Glance  ·  일시 중지됨"), w!("재개")),
        Panel::Settings { .. } => (w!("Glance  ·  설정 시험"), w!("설정 열기")),
        _ => return Ok(0),
    };
    let flags = if panel.action().is_some() {
        MF_STRING
    } else {
        MF_STRING | MF_GRAYED
    };
    // SAFETY: static strings and owned menu. Only a command returned from
    // TrackPopupMenu is accepted. No WM_COMMAND path to resume the device.
    unsafe {
        let popup = CreatePopupMenu();
        if popup.is_null() {
            return Err(());
        }
        let mut at = POINT::default();
        let result = if GetCursorPos(&mut at) != 0
            && AppendMenuW(popup, MF_STRING | MF_GRAYED, 0, title) != 0
            && AppendMenuW(popup, MF_SEPARATOR, 0, null()) != 0
            && AppendMenuW(popup, flags, 1, label) != 0
            && AppendMenuW(popup, MF_STRING, 2, w!("종료")) != 0
        {
            SetForegroundWindow(hwnd);
            let command = TrackPopupMenu(
                popup,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_WORKAREA,
                at.x,
                at.y,
                0,
                hwnd,
                null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            Ok(command)
        } else {
            Err(())
        };
        DestroyMenu(popup);
        result
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    UI.with(|ui| {
        // SAFETY: UI is initialized on this thread before CreateWindowExW.
        // Unknown messages go to the default procedure unchanged.
        unsafe {
            if let Some(ui) = ui.get() {
                match msg {
                    STOP | WM_CLOSE | WM_DESTROY | WM_WTSSESSION_CHANGE | WM_QUERYENDSESSION => {
                        ui.interrupt();
                        return 1;
                    }
                    WM_ENDSESSION if wp != 0 => ui.interrupt(),
                    WM_POWERBROADCAST if wp == PBT_APMSUSPEND as usize => {
                        ui.interrupt();
                        return 1;
                    }
                    _ if msg == ui.restarted => ui.interrupt(),
                    STATUS if matches!(ui.panel.get(), Panel::Hardware(_)) => {
                        let panel = Panel::Hardware(Some(wp != 0));
                        let data = notification(hwnd, panel);
                        if Shell_NotifyIconW(NIM_MODIFY, &data) == 0 {
                            ui.interrupt();
                        } else {
                            ui.panel.set(panel);
                        }
                    }
                    EDITING if matches!(ui.panel.get(), Panel::Settings { .. }) => {
                        ui.panel.set(Panel::Settings { editing: wp != 0 });
                    }
                    // The legacy callback format uses wParam = icon ID and
                    // lParam = mouse message. React only to a button release.
                    ICON if wp == 1 && matches!(lp as u32, WM_LBUTTONUP | WM_RBUTTONUP) => {
                        ui.popup(hwnd)
                    }
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                }
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
    })
}

fn notification(hwnd: HWND, panel: Panel) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_TIP,
        ..Default::default()
    };
    let text = match panel {
        Panel::Hardware(Some(true)) => "Glance · 제어 중",
        Panel::Hardware(_) => "Glance · 일시 중지됨",
        Panel::Settings { .. } => "Glance · 설정 시험",
        Panel::Closing => "",
    };
    data.szTip
        .iter_mut()
        .zip(text.encode_utf16())
        .for_each(|(to, ch)| *to = ch);
    data
}

// 32px white G on blue, rasterized once. The masks have whole DWORD rows.
fn mark(instance: *mut c_void) -> HICON {
    let mut pixels = [0_u32; 32 * 32];
    let mut mask = [0_u32; 32];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = ((i % 32) as i32, (i / 32) as i32);
        let d = (2 * x - 31).pow(2) + (2 * y - 31).pow(2);
        if d > 32 * 32 {
            mask[i / 32] |= (0x80000000u32 >> x).to_be();
        } else if ((12 * 12..=22 * 22).contains(&d) && !(x >= 16 && (8..15).contains(&y)))
            || ((16..26).contains(&x) && (15..19).contains(&y))
        {
            *pixel = 0xffff_ffff;
        } else {
            *pixel = 0xff22_60ca;
        }
    }
    // SAFETY: 32 rows of 1bpp AND and 32bpp BGRA XOR. CreateIcon copies both.
    unsafe {
        CreateIcon(
            instance,
            32,
            32,
            1,
            32,
            mask.as_ptr().cast(),
            pixels.as_ptr().cast(),
        )
    }
}

struct Window {
    class: WNDCLASSW,
    hwnd: HWND,
    icon: HICON,
    registered: bool,
    added: bool,
}

impl Window {
    fn new(tx: SyncSender<Event>, stop: Arc<AtomicBool>, initial: Panel) -> Result<Self, u32> {
        // SAFETY: static class and callbacks. The invisible top-level window
        // receives power and session broadcasts. Release each step in Drop.
        unsafe {
            let restarted = RegisterWindowMessageW(w!("TaskbarCreated"));
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: w!("GlanceTray"),
                ..Default::default()
            };
            if restarted == 0 || class.hInstance.is_null() || RegisterClassW(&class) == 0 {
                return Err(GetLastError());
            }
            let mut window = Self {
                class,
                hwnd: null_mut(),
                icon: null_mut(),
                registered: false,
                added: false,
            };
            UI.with(|ui| {
                ui.set(Ui {
                    tx,
                    stop,
                    restarted,
                    menu: Cell::new(false),
                    panel: Cell::new(initial),
                })
            })
            .map_err(|_| ERROR_GEN_FAILURE)?;
            window.hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.lpszClassName,
                w!("Glance"),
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
            if window.hwnd.is_null()
                || WTSRegisterSessionNotification(window.hwnd, NOTIFY_FOR_THIS_SESSION) == 0
            {
                return Err(GetLastError());
            }
            window.registered = true;
            window.icon = mark(class.hInstance);
            if window.icon.is_null() {
                return Err(GetLastError());
            }
            let mut data = notification(window.hwnd, initial);
            data.uFlags |= NIF_MESSAGE | NIF_ICON;
            data.hIcon = window.icon;
            data.uCallbackMessage = ICON;
            if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
                return Err(ERROR_GEN_FAILURE);
            }
            window.added = true;
            Ok(window)
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: all resources were acquired and used only on this thread.
        unsafe {
            if self.added {
                Shell_NotifyIconW(NIM_DELETE, &notification(self.hwnd, Panel::Closing));
            }
            if !self.icon.is_null() {
                DestroyIcon(self.icon);
            }
            if self.registered {
                WTSUnRegisterSessionNotification(self.hwnd);
            }
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            UnregisterClassW(self.class.lpszClassName, self.class.hInstance);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_wait_does_not_lose_a_click_and_stop_wins_over_resume() {
        // No UI thread, window, icon, named object or device.
        let (send, events) = sync_channel(1);
        let (done, closed) = sync_channel(1);
        let tray = Tray {
            events,
            stopped: Arc::new(AtomicBool::new(false)),
            closed,
        };
        done.try_send(()).unwrap();
        assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Timeout));
        send.try_send(Event::Pause).unwrap();
        assert!(!tray.interrupted());
        assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Pause));
        send.try_send(Event::Resume).unwrap();
        tray.stopped.store(true, Ordering::Release);
        assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Interrupted));
        assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Interrupted));
    }

    #[test]
    fn one_icon_keeps_its_identity_across_status_changes() {
        let owner = std::ptr::dangling_mut();
        let tip = |status| {
            let data = notification(owner, status);
            assert_eq!(data.hWnd, owner);
            assert_eq!(data.uID, 1);
            assert_eq!(data.uFlags, NIF_TIP);
            let end = data.szTip.iter().position(|&c| c == 0).unwrap();
            String::from_utf16(&data.szTip[..end]).unwrap()
        };
        assert_eq!(tip(Panel::Hardware(Some(true))), "Glance · 제어 중");
        assert_eq!(tip(Panel::Hardware(Some(false))), "Glance · 일시 중지됨");
        for editing in [true, false] {
            assert_eq!(tip(Panel::Settings { editing }), "Glance · 설정 시험");
        }
    }

    #[test]
    fn editing_disables_only_open_and_keeps_device_commands_separate() {
        let idle = Panel::Settings { editing: false };
        let editing = Panel::Settings { editing: true };
        assert_eq!(idle.select(idle, 1), Ok(Some(Event::Settings)));
        assert_eq!(editing.select(editing, 1), Ok(None));
        for panel in [idle, editing] {
            assert_eq!(panel.select(panel, 0), Ok(None));
            assert_eq!(idle.select(panel, 2), Ok(Some(Event::Exit)));
            assert_eq!(editing.select(panel, 2), Ok(Some(Event::Interrupted)));
            assert!(panel.select(panel, 3).is_err());
        }
        assert_eq!(idle.select(editing, 1), Ok(None));
        assert_eq!(editing.select(idle, 1), Ok(None));
        let active = Panel::Hardware(Some(true));
        let paused = Panel::Hardware(Some(false));
        assert_eq!(active.select(active, 1), Ok(Some(Event::Pause)));
        assert_eq!(paused.select(paused, 1), Ok(Some(Event::Resume)));
    }
}

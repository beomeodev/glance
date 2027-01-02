//! One native notification icon. Its owner thread also owns the modal menu,
//! so a menu left open or an unresponsive Explorer cannot delay HID cleanup.
use super::instance_gate::Requests;
use super::tray_panel::{Change, Cycle, Panel, Pilot, PilotSessions, Tune};
pub(super) use crate::tray_trial::Event;
use std::{
    cell::{Cell, OnceCell},
    ffi::c_void,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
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
            ERROR_ALREADY_EXISTS, ERROR_CANCELLED, ERROR_GEN_FAILURE, ERROR_TIMEOUT, GetLastError,
            HWND, LPARAM, LRESULT, POINT, SetLastError, WAIT_OBJECT_0, WPARAM,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
            Threading::{CreateMutexW, GetCurrentProcessId, INFINITE},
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
    editor: SyncSender<Event>,
    stopped: Arc<AtomicBool>,
    pilot: PilotSessions,
    closed: Option<Receiver<()>>,
}

impl Tray {
    pub(super) fn open() -> Result<Self, u32> {
        Self::start(Panel::Hardware(None))
    }

    pub(super) fn open_settings(requests: Requests) -> Result<Self, u32> {
        Self::start_with_requests(Panel::Settings { editing: true }, Some(requests))
    }

    pub(super) fn open_tuning() -> Result<Self, u32> {
        Self::start(Panel::Tuning(Tune::Starting))
    }

    pub(super) fn open_pilot() -> Result<Self, u32> {
        Self::start(Panel::Pilot(Pilot::Starting))
    }

    pub(super) fn open_stability() -> Result<Self, u32> {
        Self::start(Panel::Stability)
    }

    pub(super) fn open_mix() -> Result<Self, u32> {
        Self::start(Panel::Mix)
    }

    pub(super) fn open_desk() -> Result<Self, u32> {
        // No modal editor on startup. The first acknowledged frame enables
        // the same controls as a successful resume.
        Self::start(Panel::Tuning(Tune::Resuming))
    }

    // The owner and its editor share a bounded queue. Editor results contain
    // no HWND or pointer and never arrive via an external window message.
    pub(super) fn editor_channel(&self) -> (SyncSender<Event>, Arc<AtomicBool>) {
        (self.editor.clone(), self.stopped.clone())
    }

    // The pilot has a separate stop flag for each active interval. Pausing
    // disables its workers but leaves the tray able to receive Resume or Exit.
    pub(super) fn pilot_channel(&self) -> Result<(SyncSender<Event>, Arc<AtomicBool>), ()> {
        Ok((self.editor.clone(), self.pilot.bind()?))
    }

    fn start(initial: Panel) -> Result<Self, u32> {
        Self::start_with_requests(initial, None)
    }

    fn start_with_requests(initial: Panel, requests: Option<Requests>) -> Result<Self, u32> {
        let (ready, opened) = sync_channel(0);
        // Leave room for sparse battery notices alongside an editor/menu
        // result. A full queue interrupts the trial instead of blocking I/O.
        let capacity = if matches!(
            initial,
            Panel::Tuning(Tune::Resuming) | Panel::Mix | Panel::Pilot(_) | Panel::Stability
        ) {
            8
        } else {
            1
        };
        let (tx, events) = sync_channel(capacity);
        let editor = tx.clone();
        let (done, closed) = sync_channel(1);
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let pilot = PilotSessions::new(initial);
        let sessions = pilot.clone();
        std::thread::Builder::new()
            .spawn(move || {
                match Window::new(tx, stop.clone(), initial, sessions) {
                    Ok(window) => {
                        WINDOW.store(window.hwnd, Ordering::Release);
                        if ready.send(Ok(())).is_ok() {
                            if let Some(listener) = &requests {
                                receive_settings(listener, &stop);
                            } else {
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
                drop(requests);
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
            editor,
            stopped,
            pilot,
            closed: Some(closed),
        })
    }

    pub(super) fn set_active(&self, active: bool) -> Result<(), u32> {
        if self.pilot.progress().is_some() {
            return self.cycle(if active {
                Cycle::Frame
            } else {
                Cycle::Released
            });
        }
        post(STATUS, usize::from(active))
    }

    pub(super) fn cycle_pause(&self) -> Result<(), u32> {
        self.cycle(Cycle::Pause)
    }

    pub(super) fn cycle_resume(&self) -> Result<(), u32> {
        self.cycle(Cycle::Resume)
    }

    fn cycle(&self, step: Cycle) -> Result<(), u32> {
        if self.interrupted() {
            return Err(ERROR_CANCELLED);
        }
        self.pilot.advance(step).map_err(|_| ERROR_CANCELLED)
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

    // The settings editor owns the queue while its form is visible.
    pub(super) fn show_requested(&self) -> Result<bool, u32> {
        match self.wait(Duration::ZERO)? {
            Event::Settings => Ok(true),
            Event::Timeout => Ok(false),
            Event::Interrupted | Event::Exit => Err(ERROR_CANCELLED),
            _ => Err(ERROR_GEN_FAILURE),
        }
    }

    pub(super) fn finish(mut self) -> Result<(), u32> {
        self.shutdown(Duration::from_secs(2))
    }

    fn shutdown(&mut self, timeout: Duration) -> Result<(), u32> {
        let Some(closed) = self.closed.take() else {
            return Ok(());
        };
        let _ = self.pilot.transition(Event::Interrupted);
        self.stopped.store(true, Ordering::Release);
        interrupt();
        closed.recv_timeout(timeout).map_err(|e| match e {
            RecvTimeoutError::Timeout => ERROR_TIMEOUT,
            RecvTimeoutError::Disconnected => ERROR_GEN_FAILURE,
        })
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // Bound shutdown even if Explorer has stopped answering.
        let _ = self.shutdown(Duration::from_millis(300));
    }
}

// Only the consenting settings owner listens. Wait for the one-bit event
// alongside Explorer messages, with no idle polling or caller-supplied data.
fn receive_settings(listener: &Requests, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        // SAFETY: listener owns the auto-reset event throughout the wait.
        // Peek and dispatch only our own messages, prioritizing shutdown.
        unsafe {
            let wake = MsgWaitForMultipleObjectsEx(
                1,
                &listener.as_raw_handle(),
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
            if wake != WAIT_OBJECT_0 && wake != WAIT_OBJECT_0 + 1 {
                return;
            }
            let mut msg = MSG::default();
            for _ in 0..64 {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if msg.message == WM_QUIT {
                    return;
                }
                DispatchMessageW(&msg);
            }
            if wake == WAIT_OBJECT_0 && !stop.load(Ordering::Acquire) {
                UI.with(|ui| {
                    if let Some(ui) = ui.get() {
                        match ui.panel.get().request_settings(&ui.tx) {
                            Ok(panel) => ui.panel.set(panel),
                            Err(()) => ui.interrupt(),
                        }
                    }
                });
            }
        }
    }
}

struct Ui {
    tx: SyncSender<Event>,
    stop: Arc<AtomicBool>,
    pilot: PilotSessions,
    restarted: u32,
    panel: Cell<Panel>,
    menu: Cell<bool>,
}

thread_local! {
    static UI: OnceCell<Ui> = const { OnceCell::new() };
}

impl Drop for Ui {
    fn drop(&mut self) {
        // An editor may still own a queue sender if this thread exits
        // unexpectedly. Do not depend on channel disconnection to wake HID.
        self.notify_stop();
    }
}

impl Ui {
    fn notify_stop(&self) {
        let _ = self.pilot.transition(Event::Interrupted);
        self.stop.store(true, Ordering::Release);
        let _ = self.tx.try_send(Event::Interrupted);
    }

    fn publish(&self, event: Event) -> Result<(), ()> {
        let current = self.panel.get();
        if current == Panel::Stability {
            // The only selectable command interrupts directly in popup().
            return Err(());
        }
        let reserved = current.reserve(event);
        if matches!(current, Panel::Pilot(_)) {
            // A duplicate editor request or a pause during editing must not
            // reach either the active input binding or the owner's queue.
            if reserved == current
                && matches!(event, Event::Settings | Event::Pause | Event::Resume)
            {
                return Ok(());
            }
            // Revoke the worker flag before the owner can see Pause or Exit.
            self.pilot.transition(event)?;
        }
        self.panel.set(reserved);
        self.tx.try_send(event).map_err(|_| ())
    }

    fn interrupt(&self) {
        self.notify_stop();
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
        let result = menu(hwnd, panel, &self.pilot);
        self.menu.set(false);
        if self.stop.load(Ordering::Acquire) {
            return;
        }
        match result.and_then(|command| self.panel.get().select(panel, command)) {
            Ok(Some(Event::Interrupted)) | Err(()) => self.interrupt(),
            Ok(Some(event)) => {
                if self.publish(event).is_err() {
                    self.interrupt();
                }
            }
            Ok(None) => {}
        }
    }
}

fn menu(hwnd: HWND, panel: Panel, pilot: &PilotSessions) -> Result<i32, ()> {
    let progress;
    let (title, label) = match panel {
        Panel::Stability => {
            // Copy the current progress before entering Explorer's modal
            // menu. No lock or UI acknowledgement can delay device return.
            progress = pilot
                .progress()
                .ok_or(())?
                .label()
                .encode_utf16()
                .chain([0])
                .collect::<Vec<_>>();
            (w!("Glance  ·  K100과 MX 안정성 시험"), progress.as_ptr())
        }
        Panel::Pilot(state) => (
            w!("Glance  ·  K100과 MX  ·  최대 2분"),
            match state {
                Pilot::Starting => w!("준비 중"),
                Pilot::Active | Pilot::OpeningEditor | Pilot::Editing => w!("일시 중지"),
                Pilot::Pausing => w!("제어 반환 중"),
                Pilot::Paused => w!("재개"),
                Pilot::Resuming => w!("재개 중"),
            },
        ),
        Panel::Mix => (
            w!("Glance  ·  K100 조명과 MX 음량"),
            w!("뒤로 한 번 → 음량 표시 → 앞으로 한 번"),
        ),
        Panel::Hardware(Some(true)) => (w!("Glance  ·  제어 중"), w!("일시 중지")),
        Panel::Hardware(Some(false)) | Panel::Tuning(Tune::Paused) => {
            (w!("Glance  ·  일시 중지됨"), w!("재개"))
        }
        Panel::Settings { .. } => (w!("Glance  ·  설정 시험"), w!("설정 열기")),
        Panel::Tuning(Tune::Starting) => (w!("Glance  ·  K100 조명"), w!("준비 중")),
        Panel::Tuning(Tune::Pausing) => (w!("Glance  ·  K100 조명"), w!("제어 반환 중")),
        Panel::Tuning(Tune::Resuming) => (w!("Glance  ·  K100 조명"), w!("재개 중")),
        Panel::Tuning(Tune::Editing | Tune::Active) => {
            (w!("Glance  ·  K100 조명"), w!("설정 열기"))
        }
        _ => return Ok(0),
    };
    let flags = if panel.action().is_some() {
        MF_STRING
    } else {
        MF_STRING | MF_GRAYED
    };
    // SAFETY: NUL-terminated strings live through the owned menu. Only a
    // TrackPopupMenu result is accepted. No WM_COMMAND path can resume.
    unsafe {
        let popup = CreatePopupMenu();
        if popup.is_null() {
            return Err(());
        }
        let mut at = POINT::default();
        let result = if GetCursorPos(&mut at) != 0
            && AppendMenuW(popup, MF_STRING | MF_GRAYED, 0, title) != 0
            && AppendMenuW(popup, MF_SEPARATOR, 0, null()) != 0
            && (panel != Panel::Pilot(Pilot::Active)
                || AppendMenuW(popup, MF_STRING, 4, w!("밝기 조절")) != 0)
            && AppendMenuW(popup, flags, 1, label) != 0
            && (panel != Panel::Tuning(Tune::Active)
                || AppendMenuW(popup, MF_STRING, 3, w!("일시 중지")) != 0)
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
                    STATUS | EDITING => {
                        let change = if msg == STATUS {
                            Change::Active(wp != 0)
                        } else {
                            Change::Editing(wp != 0)
                        };
                        let Some(panel) = ui.panel.get().acknowledged(change) else {
                            return 0;
                        };
                        // Commit before calling Explorer, which can dispatch
                        // another message while the notification is pending.
                        ui.panel.set(panel);
                        if msg == STATUS
                            && Shell_NotifyIconW(NIM_MODIFY, &notification(hwnd, panel)) == 0
                        {
                            ui.interrupt();
                        }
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
        Panel::Hardware(_) | Panel::Tuning(Tune::Paused) => "Glance · 일시 중지됨",
        Panel::Settings { .. } => "Glance · 설정 시험",
        Panel::Stability => "Glance · K100과 MX 안정성 시험",
        Panel::Tuning(_) => "Glance · K100 조명",
        Panel::Pilot(Pilot::Starting) => "Glance · K100과 MX 준비 중",
        Panel::Pilot(Pilot::Active | Pilot::OpeningEditor | Pilot::Editing) => {
            "Glance · K100과 MX 통합 실행"
        }
        Panel::Pilot(Pilot::Pausing) => "Glance · K100과 MX 제어 반환 중",
        Panel::Pilot(Pilot::Paused) => "Glance · K100과 MX 일시 중지됨",
        Panel::Pilot(Pilot::Resuming) => "Glance · K100과 MX 재개 중",
        Panel::Mix => "Glance · K100 조명과 MX 음량",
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
    fn new(
        tx: SyncSender<Event>,
        stop: Arc<AtomicBool>,
        initial: Panel,
        pilot: PilotSessions,
    ) -> Result<Self, u32> {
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
                    pilot,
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
            editor: send.clone(),
            stopped: Arc::new(AtomicBool::new(false)),
            pilot: PilotSessions::new(Panel::Hardware(None)),
            closed: Some(closed),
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
    fn editor_results_share_the_queue_and_icon_thread_shutdown_wins() {
        let (tx, events) = sync_channel(1);
        let (done, closed) = sync_channel(1);
        let tray = Tray {
            events,
            editor: tx.clone(),
            stopped: Arc::new(AtomicBool::new(false)),
            pilot: PilotSessions::new(Panel::Tuning(Tune::Editing)),
            closed: Some(closed),
        };
        done.try_send(()).unwrap();
        let (editor, stop) = tray.editor_channel();
        let ui = Ui {
            tx,
            stop: tray.stopped.clone(),
            pilot: tray.pilot.clone(),
            restarted: 0,
            panel: Cell::new(Panel::Tuning(Tune::Editing)),
            menu: Cell::new(false),
        };
        editor.try_send(Event::Discarded).unwrap();
        assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Discarded));
        assert!(!stop.load(Ordering::Acquire));
        editor.try_send(Event::Discarded).unwrap();
        drop(ui);
        assert!(stop.load(Ordering::Acquire));
        assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Interrupted));
    }

    #[test]
    fn stability_actions_never_queue_commands_and_exit_overrides_a_full_queue() {
        let (tx, events) = sync_channel(1);
        let tray = Tray {
            events,
            editor: tx.clone(),
            stopped: Arc::new(AtomicBool::new(false)),
            pilot: PilotSessions::new(Panel::Stability),
            closed: None,
        };
        let ui = Ui {
            tx,
            stop: tray.stopped.clone(),
            pilot: tray.pilot.clone(),
            restarted: 0,
            panel: Cell::new(Panel::Stability),
            menu: Cell::new(false),
        };
        let (_, first) = tray.pilot_channel().unwrap();
        assert!(tray.cycle_pause().is_err());
        tray.set_active(true).unwrap();
        assert!(ui.publish(Event::Pause).is_err());
        assert!(!first.load(Ordering::Acquire));
        tray.cycle_pause().unwrap();
        assert!(first.load(Ordering::Acquire));
        assert!(tray.cycle_resume().is_err());
        tray.set_active(false).unwrap();
        tray.cycle_resume().unwrap();
        let (_, second) = tray.pilot_channel().unwrap();
        tray.set_active(true).unwrap();
        assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Timeout));
        ui.tx.try_send(Event::Discarded).unwrap();
        ui.notify_stop();
        assert!(second.load(Ordering::Acquire));
        assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Interrupted));
        assert!(tray.cycle_pause().is_err());
        assert!(tray.set_active(false).is_err());
        assert!(tray.cycle_resume().is_err());
        assert!(tray.pilot_channel().is_err());
    }

    #[test]
    fn pilot_menu_revokes_only_the_bound_interval_before_normal_pause_or_exit() {
        for exit in [Pilot::Active, Pilot::Pausing, Pilot::Paused] {
            let initial = Panel::Pilot(Pilot::Starting);
            let (tx, events) = sync_channel(1);
            let (done, closed) = sync_channel(1);
            done.try_send(()).unwrap();
            let tray = Tray {
                events,
                editor: tx.clone(),
                stopped: Arc::new(AtomicBool::new(false)),
                pilot: PilotSessions::new(initial),
                closed: Some(closed),
            };
            let ui = Ui {
                tx,
                stop: tray.stopped.clone(),
                pilot: tray.pilot.clone(),
                restarted: 0,
                panel: Cell::new(initial),
                menu: Cell::new(false),
            };
            let ack = |active| {
                ui.panel
                    .set(ui.panel.get().acknowledged(Change::Active(active)).unwrap());
            };
            let (_, first) = tray.pilot_channel().unwrap();
            ack(true);
            ui.publish(Event::Pause).unwrap();
            assert!(first.load(Ordering::Acquire));
            assert!(!tray.interrupted());
            assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Pause));
            assert!(tray.pilot_channel().is_err());
            if exit != Pilot::Pausing {
                ack(false);
            }
            let second = if exit == Pilot::Active {
                ui.publish(Event::Resume).unwrap();
                assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Resume));
                let (_, stop) = tray.pilot_channel().unwrap();
                assert!(!stop.load(Ordering::Acquire));
                ack(true);
                Some(stop)
            } else {
                None
            };
            assert_eq!(ui.panel.get(), Panel::Pilot(exit));
            ui.publish(Event::Exit).unwrap();
            assert!(first.load(Ordering::Acquire));
            assert!(second.is_none_or(|flag| flag.load(Ordering::Acquire)));
            assert!(!tray.interrupted());
            assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Exit));
            assert!(tray.pilot_channel().is_err());
            assert_eq!(ui.panel.get(), Panel::Closing);
        }
    }

    #[test]
    fn pilot_editor_blocks_duplicate_commands_and_exit_wins_over_a_queued_result() {
        for acknowledged in [false, true] {
            let initial = Panel::Pilot(Pilot::Starting);
            let (tx, events) = sync_channel(1);
            let tray = Tray {
                events,
                editor: tx.clone(),
                stopped: Arc::new(AtomicBool::new(false)),
                pilot: PilotSessions::new(initial),
                closed: None,
            };
            let ui = Ui {
                tx,
                stop: tray.stopped.clone(),
                pilot: tray.pilot.clone(),
                restarted: 0,
                panel: Cell::new(initial),
                menu: Cell::new(false),
            };
            let (_, input) = tray.pilot_channel().unwrap();
            let (editor, stop) = tray.editor_channel();
            let ack = |change| ui.panel.set(ui.panel.get().acknowledged(change).unwrap());
            ack(Change::Active(true));
            ui.publish(Event::Settings).unwrap();
            assert_eq!(ui.panel.get(), Panel::Pilot(Pilot::OpeningEditor));
            if acknowledged {
                assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Settings));
                ack(Change::Editing(true));
                assert_eq!(ui.panel.get(), Panel::Pilot(Pilot::Editing));
                editor.try_send(Event::Discarded).unwrap();
            }
            // One-slot queue still contains the original request or result.
            ui.publish(Event::Settings).unwrap();
            ui.publish(Event::Pause).unwrap();
            assert!(!input.load(Ordering::Acquire));
            assert!(!stop.load(Ordering::Acquire));
            assert!(tray.pilot_channel().is_err());
            let panel = ui.panel.get();
            assert_eq!(panel.select(panel, 2), Ok(Some(Event::Interrupted)));
            ui.notify_stop();
            assert!(input.load(Ordering::Acquire));
            assert!(stop.load(Ordering::Acquire));
            assert_eq!(tray.wait(Duration::ZERO), Ok(Event::Interrupted));
            assert!(tray.pilot_channel().is_err());
        }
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
        assert_eq!(tip(Panel::Tuning(Tune::Active)), "Glance · K100 조명");
        assert_eq!(tip(Panel::Tuning(Tune::Paused)), "Glance · 일시 중지됨");
        for state in [Pilot::Active, Pilot::OpeningEditor, Pilot::Editing] {
            assert_eq!(tip(Panel::Pilot(state)), "Glance · K100과 MX 통합 실행");
        }
        assert_eq!(
            tip(Panel::Pilot(Pilot::Paused)),
            "Glance · K100과 MX 일시 중지됨"
        );
    }
}

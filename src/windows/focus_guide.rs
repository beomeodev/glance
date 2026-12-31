//! No HID handle is acquired while waiting for explicit icon selection.
//! Slow Explorer accessibility calls never run on the device thread.
use super::{
    browser_page::{Kind, Page},
    console,
    query::ProbeError,
    scroll_target::FocusTarget,
    tray_access::{self, Info},
    tray_pixels::{self, Tray},
};
use crate::{
    focus_trial::{Glyph, Observation, Observer, Wake},
    light_trial::HoldGuide,
    lights::Language,
};
use std::{
    cell::{Cell, RefCell},
    sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::RECT,
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    System::SystemInformation::GetTickCount,
    UI::{
        HiDpi::{
            DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            SetThreadDpiAwarenessContext,
        },
        Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
        WindowsAndMessaging::GetPhysicalCursorPos,
    },
};

struct Dpi(DPI_AWARENESS_CONTEXT);
impl Dpi {
    fn enter() -> Result<Self, ProbeError> {
        // SAFETY: adjust only the caller thread and restore on every exit.
        let old =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if old.is_null() {
            return Err(ProbeError::Tray(tray_pixels::Failure::Dpi));
        }
        Ok(Self(old))
    }
}

impl Drop for Dpi {
    fn drop(&mut self) {
        // SAFETY: the guard stays on its original thread.
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

struct Monitor {
    request: SyncSender<()>,
    answers: Receiver<Result<Info, tray_access::Failure>>,
    sent: Option<Instant>,
    latest: Option<(Info, Instant)>,
    bounds: Option<[i32; 4]>,
}

impl Monitor {
    fn start(tray: &Tray) -> Result<Self, ProbeError> {
        let point = tray.point();
        let pid = tray.pid();
        let (request, work) = sync_channel(1);
        let (tx, answers) = sync_channel(1);
        // One request at a time. Disconnect on drop, never wait for a
        // blocked COM provider to release the keyboard or terminate.
        std::thread::Builder::new()
            .spawn(move || {
                // DPI awareness is thread-local. UIA and GDI must both
                // interpret the selected point as physical screen pixels.
                let Ok(_dpi) = Dpi::enter() else {
                    return;
                };
                // SAFETY: fresh non-UI thread. Keep the apartment alive between
                // inspections. Each successful initialization is balanced.
                if unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) } < 0 {
                    return;
                }
                while work.recv().is_ok() {
                    if tx.send(tray_access::inspect(point, pid)).is_err() {
                        break;
                    }
                }
                unsafe {
                    CoUninitialize();
                }
            })
            .map_err(|_| ProbeError::IconTimeout)?;
        Ok(Self {
            request,
            answers,
            sent: None,
            latest: None,
            bounds: None,
        })
    }

    fn current(&mut self, refresh: bool) -> Result<Option<Info>, ProbeError> {
        if let Some(sent) = self.sent {
            if sent.elapsed() > Duration::from_millis(900) {
                return Err(ProbeError::IconTimeout);
            }
            match self.answers.try_recv() {
                Ok(reply) => {
                    self.sent = None;
                    let item = reply.map_err(ProbeError::Accessibility)?;
                    let RECT {
                        left,
                        top,
                        right,
                        bottom,
                    } = item.bounds;
                    let rect = [left, top, right, bottom];
                    if *self.bounds.get_or_insert(rect) != rect {
                        return Err(ProbeError::IconChanged);
                    }
                    self.latest = Some((item, sent));
                }
                Err(TryRecvError::Disconnected) => return Err(ProbeError::IconTimeout),
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.sent.is_none()
            && self.latest.is_none_or(|(_, at)| {
                at.elapsed() >= Duration::from_millis(if refresh { 100 } else { 450 })
            })
        {
            self.request
                .try_send(())
                .map_err(|_| ProbeError::IconTimeout)?;
            self.sent = Some(Instant::now());
        }
        Ok(self
            .latest
            .filter(|(_, at)| at.elapsed() <= Duration::from_millis(900))
            .map(|(info, _)| info))
    }
}

// The clock is used only as a hint to recheck the icon. It contains
// neither a key code nor the kind of input that last reached this session.
fn last_input() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: local, sized output for this synchronous call.
    (unsafe { GetLastInputInfo(&mut info) } != 0).then_some(info.dwTime)
}

// Keep subscription registration and removal on one MTA worker. The
// existing metadata checker remains independent if the provider stalls.
struct Notices {
    wake: Receiver<Instant>,
    _keep_alive: SyncSender<Instant>,
    stop: SyncSender<()>,
    stopped: Receiver<()>,
    registered: Arc<AtomicBool>,
}

impl Notices {
    fn start(tray: &Tray) -> Self {
        let point = tray.point();
        let pid = tray.pid();
        let (tx, wake) = sync_channel(1);
        let (stop, done) = sync_channel(1);
        let (exit, stopped) = sync_channel(1);
        let registered = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&registered);
        let sender = tx.clone();
        // A missing subscription only disables the event-driven shortcut.
        let _ = std::thread::Builder::new().spawn(move || {
            let Ok(_dpi) = Dpi::enter() else {
                return;
            };
            let subscription: Option<tray_access::Subscription> =
                tray_access::subscribe(point, pid, sender);
            if let Some(active) = subscription {
                flag.store(true, Ordering::Release);
                let _ = done.recv();
                drop(active);
            }
            let _ = exit.try_send(());
        });
        Self {
            wake,
            _keep_alive: tx,
            stop,
            stopped,
            registered,
        }
    }
}

impl Drop for Notices {
    fn drop(&mut self) {
        // The owning guide is dropped only after the hardware cleanup.
        let _ = self.stop.try_send(());
        let _ = self.stopped.recv_timeout(Duration::from_millis(120));
    }
}

pub(super) struct Guide {
    notices: Option<Notices>,
    first_read: Cell<bool>,
    last_input: Cell<Option<u32>>,
    refresh: Cell<bool>,
    page: Page,
    target: FocusTarget,
    start: Instant,
    tray: Tray,
    monitor: RefCell<Monitor>,
    _dpi: Dpi,
    fault: RefCell<Option<ProbeError>>,
}

impl Guide {
    pub(super) fn open() -> Result<Self, ProbeError> {
        let dpi = Dpi::enter()?;
        let page = Page::open(Kind::Focus).map_err(ProbeError::Page)?;
        let waiting = Instant::now();
        while waiting.elapsed() < Duration::from_secs(120)
            && page.ready()
            && !console::interrupted()
        {
            if let Some(target) = FocusTarget::bind(page.tag()).map_err(ProbeError::Browser)? {
                let start = Instant::now();
                let tray = Tray::locate().map_err(ProbeError::Tray)?;
                let mut guide = Self {
                    notices: None,
                    first_read: Cell::new(true),
                    last_input: Cell::new(None),
                    refresh: Cell::new(false),
                    monitor: RefCell::new(Monitor::start(&tray)?),
                    tray,
                    page,
                    target,
                    start,
                    _dpi: dpi,
                    fault: RefCell::new(None),
                };
                guide.prepare()?;
                guide.notices = Some(Notices::start(&guide.tray));
                guide.last_input.set(last_input());
                return Ok(guide);
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        Err(ProbeError::Cancelled)
    }

    pub(super) fn fault(&self) -> Option<ProbeError> {
        self.fault.take()
    }

    fn prepare(&self) -> Result<(), ProbeError> {
        let point = self.tray.point();
        let mut failed = ProbeError::IconTimeout;
        let mut clear_since = None;
        while self.elapsed_ms() < 40_000 {
            match self.phase() {
                Some(0) => {
                    let mut cursor = point;
                    // SAFETY: local output only. Briefly require a stationary
                    // designation to reject a cursor crossing the taskbar.
                    if self.elapsed_ms() < 700
                        && (unsafe { GetPhysicalCursorPos(&mut cursor) } == 0
                            || cursor.x.abs_diff(point.x) > 4
                            || cursor.y.abs_diff(point.y) > 4)
                    {
                        return Err(ProbeError::Tray(tray_pixels::Failure::Pointer));
                    }
                }
                Some(1) => {
                    // Wait for the user to move away and the hover effect
                    // to end. No icon reads before this page transition.
                    match self.icon() {
                        Ok(Some((_, Some(_)))) if self.phase() == Some(1) => {
                            if clear_since.get_or_insert_with(Instant::now).elapsed()
                                >= Duration::from_millis(250)
                            {
                                return Ok(());
                            }
                        }
                        Ok(Some(_)) => {
                            clear_since = None;
                            failed = ProbeError::IconUnclear;
                        }
                        Ok(None) => {}
                        Err(ProbeError::Accessibility(e)) => {
                            clear_since = None;
                            failed = ProbeError::Accessibility(e);
                        }
                        Err(e @ ProbeError::Tray(tray_pixels::Failure::Hover)) => {
                            clear_since = None;
                            failed = e;
                        }
                        Err(e) => return Err(e),
                    }
                }
                _ => return Err(ProbeError::Cancelled),
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(failed)
    }

    fn icon(&self) -> Result<Option<(Info, Option<Glyph>)>, ProbeError> {
        let Some(info) = self
            .monitor
            .borrow_mut()
            .current(self.refresh.replace(false))?
        else {
            return Ok(None);
        };
        let image = self.tray.sample(info.bounds).map_err(ProbeError::Tray)?;
        Ok(Some((info, Glyph::from_luma(image))))
    }
}

impl HoldGuide for Guide {
    fn begin(&self) -> bool {
        self.elapsed_ms() < 42_000 && self.phase() == Some(1)
    }
    fn cancelled(&self) -> bool {
        !self.begin()
    }
}

impl Observer for Guide {
    fn initial(&self) -> Language {
        self.target.initial()
    }
    fn elapsed_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn phase(&self) -> Option<u8> {
        if console::interrupted() || !self.page.ready() || !self.tray.valid() {
            return None;
        }
        self.target.phase(self.page.tag())
    }

    fn subscribed(&self) -> bool {
        self.notices
            .as_ref()
            .is_some_and(|n| n.registered.load(Ordering::Acquire))
    }

    fn read(&self) -> Option<Observation> {
        let before = self.phase()?;
        if !matches!(before, 1 | 6) {
            return None;
        }
        // Device discovery can outlast the preparation sample. Allow a
        // bounded refresh before the first frame without using stale bounds.
        let first = self.first_read.replace(false);
        let until = Instant::now() + Duration::from_millis(240);
        let (info, glyph) = loop {
            if let Some(pair) = self
                .icon()
                .map_err(|error| self.fault.replace(Some(error)))
                .ok()?
            {
                break pair;
            }
            if !first || Instant::now() >= until {
                self.fault.replace(Some(ProbeError::IconTimeout));
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
            if self.phase()? != 1 {
                return None;
            }
        };
        let after = self.phase()?;
        if after < before {
            return None;
        }
        // SAFETY: same wrapping millisecond domain as LASTINPUTINFO.
        let tick = unsafe { GetTickCount() };
        let age = last_input().map(|stamp| u64::from(tick.wrapping_sub(stamp)));
        Some(Observation {
            finish: after == 6,
            glyph,
            label: info.label,
            token: info.token,
            activity_age: age,
        })
    }

    fn wait(&self, ms: u64) -> Wake {
        let mut wake = Wake::default();
        let start = Instant::now();
        let deadline = start + Duration::from_millis(ms);
        let earliest = start + Duration::from_millis(ms.min(16));
        let Some(notices) = self.notices.as_ref() else {
            std::thread::sleep(Duration::from_millis(ms));
            return wake;
        };
        while Instant::now() < deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            // Wait on the selected element's notification. The only fallback
            // between slow samples is a session last-input tick, no HID I/O.
            if let Ok(at) = notices
                .wake
                .recv_timeout(left.min(Duration::from_millis(40)))
            {
                wake.notice = at.elapsed() <= Duration::from_millis(300);
            }
            let stamp = last_input();
            if let (Some(prev), Some(current)) = (self.last_input.replace(stamp), stamp) {
                wake.activity = prev != current;
            }
            if wake.notice || wake.activity {
                if let Some(delay) = earliest.checked_duration_since(Instant::now()) {
                    std::thread::sleep(delay);
                }
                self.refresh.set(true);
                break;
            }
        }
        wake
    }
}

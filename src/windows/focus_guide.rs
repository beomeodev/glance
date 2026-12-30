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
    focus_trial::{Glyph, Observation, Observer},
    light_trial::HoldGuide,
    lights::Language,
};
use std::{
    cell::RefCell,
    sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::RECT,
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    UI::{
        HiDpi::{
            DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            SetThreadDpiAwarenessContext,
        },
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

    fn current(&mut self) -> Result<Option<Info>, ProbeError> {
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
            && self
                .latest
                .is_none_or(|(_, at)| at.elapsed() >= Duration::from_millis(450))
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

pub(super) struct Guide {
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
        while waiting.elapsed() < Duration::from_secs(60) && page.ready() && !console::interrupted()
        {
            if let Some(target) = FocusTarget::bind(page.tag()).map_err(ProbeError::Browser)? {
                let start = Instant::now();
                let tray = Tray::locate().map_err(ProbeError::Tray)?;
                let guide = Self {
                    monitor: RefCell::new(Monitor::start(&tray)?),
                    tray,
                    page,
                    target,
                    start,
                    _dpi: dpi,
                    fault: RefCell::new(None),
                };
                guide.prepare()?;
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
        while self.elapsed_ms() < 6_000 {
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
                        Ok(Some((_, Some(_)))) if self.phase() == Some(1) => return Ok(()),
                        Ok(Some(_)) => failed = ProbeError::IconUnclear,
                        Ok(None) => {}
                        Err(ProbeError::Accessibility(e)) => failed = ProbeError::Accessibility(e),
                        Err(e @ ProbeError::Tray(tray_pixels::Failure::Hover)) => failed = e,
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
        let Some(info) = self.monitor.borrow_mut().current()? else {
            return Ok(None);
        };
        let image = self.tray.sample(info.bounds).map_err(ProbeError::Tray)?;
        Ok(Some((info, Glyph::from_luma(image))))
    }
}

impl HoldGuide for Guide {
    fn begin(&self) -> bool {
        self.elapsed_ms() < 6_500 && self.phase() == Some(1)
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

    fn read(&self) -> Option<Observation> {
        self.phase()?;
        let mut observation = self.target.read(self.page.tag())?;
        if observation.step == 6 {
            return Some(observation);
        }
        let step = self.phase()?;
        if step != observation.step {
            return Some(Observation {
                step,
                ..Default::default()
            });
        }
        if let Some((info, glyph)) = self
            .icon()
            .map_err(|error| self.fault.replace(Some(error)))
            .ok()?
        {
            observation.glyph = glyph;
            observation.label = info.label;
            observation.token = info.token;
        }
        let step = self.phase()?;
        if step != observation.step {
            return Some(Observation {
                step,
                ..Default::default()
            });
        }
        Some(observation)
    }
}

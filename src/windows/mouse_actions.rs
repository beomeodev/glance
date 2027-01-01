//! Windows half of the optional four-click trial. All effects run on the
//! guide thread. The worker can only read the verified long HID collection.
use super::{
    bolt_probe::{BoltError, check_controller},
    console, desktop, events,
    mouse_guide::MouseGuide,
    volume::EndpointVolume,
    volume_osd::VolumeOsd,
};
use crate::mx_actions::{Focus, GuideState, Output, SECONDS, Trial};
use crate::volume_feedback::Feedback;
use std::{
    cell::{Cell, RefCell},
    os::windows::io::OwnedHandle,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindowVisible};

const DURATION: Duration = Duration::from_secs(SECONDS);

struct Host {
    guide: MouseGuide,
    volume: EndpointVolume,
    desktop: desktop::Desktop,
    bar: Feedback<VolumeOsd>,
    bar_error: Cell<Option<u32>>,
    start: Instant,
}

impl Host {
    fn indicate(&self, reading: u8) {
        let now = self.start.elapsed().as_millis() as u64;
        // Keep the explicit restore click available even if drawing failed.
        // Report the display error after the trial, never repeat the write.
        if let Err(error) = self.bar.confirmed(now, reading, self.volume.muted()) {
            self.bar_error.set(Some(error));
        }
    }

    fn snapshot(&self) -> (Focus, GuideState) {
        // SAFETY: borrowed HWNDs, no window content is queried.
        unsafe {
            let current = GetForegroundWindow();
            let hwnd = self.guide.hwnd();
            let guide = if IsIconic(hwnd) != 0 {
                GuideState::Minimized
            } else if IsWindowVisible(hwnd) != 0 {
                GuideState::Open
            } else {
                GuideState::Hidden
            };
            let focus = if current.is_null() {
                Focus::Transient
            } else if current == hwnd {
                if guide == GuideState::Open {
                    Focus::Guide
                } else {
                    Focus::Transient
                }
            } else if desktop::desktop_foreground() == Some(current) {
                Focus::Desktop
            } else {
                Focus::Other
            };
            let focus = if GetForegroundWindow() == current {
                focus
            } else {
                Focus::Transient
            };
            (focus, guide)
        }
    }

    fn ready(&self, from: Focus) -> bool {
        self.guide.pump()
            && self.snapshot().0 == from
            && self.start.elapsed() < DURATION
            && !console::interrupted()
    }
}

impl Output for Host {
    type Error = BoltError;

    fn lower(&self, target: u8) -> Result<u8, BoltError> {
        check_controller()?;
        self.volume
            .set(target, || self.ready(Focus::Guide))
            .inspect(|&reading| self.indicate(reading))
            .map_err(BoltError::Audio)
    }

    fn restore(&self) -> Result<u8, BoltError> {
        check_controller()?;
        self.volume
            .restore(|| self.ready(Focus::Guide))
            .inspect(|&reading| self.indicate(reading))
            .map_err(BoltError::Audio)
    }

    fn toggle(&self, from: Focus) -> Result<(), BoltError> {
        self.bar.dismiss();
        check_controller()?;
        self.volume.read().map_err(BoltError::Audio)?;
        if !self.ready(from) {
            return Err(BoltError::Cancelled);
        }
        let expected = match from {
            Focus::Guide if self.guide.arm_desktop() => self.guide.hwnd(),
            Focus::Desktop => desktop::desktop_foreground().ok_or(BoltError::Cancelled)?,
            _ => return Err(BoltError::Cancelled),
        };
        self.desktop
            .toggle_guide(expected)
            .map_err(BoltError::Desktop)
    }
}

pub(super) fn run(
    handle: &OwnedHandle,
    slot: u8,
    index: u8,
    report: &mut Option<Trial>,
) -> Result<(), BoltError> {
    check_controller()?;
    if console::interrupted() {
        return Err(BoltError::Cancelled);
    }
    let volume = EndpointVolume::open().map_err(BoltError::Audio)?;
    let initial = volume.read().map_err(BoltError::Audio)?;
    let trial = report.insert(Trial::new(slot, index, initial));
    if initial == 0 {
        return Ok(());
    }
    let desktop = desktop::Desktop::open().map_err(BoltError::Desktop)?;
    let bar = Feedback::new(VolumeOsd::new().map_err(BoltError::VolumeBar)?);
    let guide = MouseGuide::open(Some(initial)).map_err(BoltError::Guide)?;
    let start = Instant::now();
    let host = Host {
        guide,
        volume,
        desktop,
        bar,
        bar_error: Cell::new(None),
        start,
    };
    // watch calls the two callbacks sequentially on this thread. Keep
    // pumping after the fourth release until the guide is foreground again.
    let trial = RefCell::new(trial);
    let mut output_error = None;
    let mut finished = false;
    let result = events::watch::<20>(
        handle,
        start,
        DURATION,
        Duration::from_millis(50),
        || {
            let mut state = trial.borrow_mut();
            let now = start.elapsed().as_millis() as u64;
            host.bar.update(now);
            if !host
                .guide
                .update(now, state.completed(), Some(state.level()))
            {
                return true;
            }
            let (focus, guide) = host.snapshot();
            finished = !state.poll(start.elapsed().as_millis() as u64, focus, guide);
            finished
        },
        |packet, now| match trial.borrow_mut().feed(packet, now, &host) {
            Ok(keep) => keep,
            Err(err) => {
                output_error = Some(err);
                false
            }
        },
    );
    host.bar.dismiss();
    if let Some(err) = output_error {
        return Err(err);
    }
    match result {
        Err(events::Error::Cancelled) if finished && !console::interrupted() => {}
        Err(err) => return Err(BoltError::Capture(err)),
        Ok(()) => {}
    }
    check_controller()?;
    if trial.into_inner().passed() {
        host.volume.read().map_err(BoltError::Audio)?;
    }
    if let Some(error) = host.bar_error.get() {
        return Err(BoltError::VolumeBar(error));
    }
    Ok(())
}

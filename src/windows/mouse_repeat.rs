//! Bounded side-button repeat. Only the guide thread can change audio. A
//! pending input report or terminal read failure invalidates a pending write.
use super::{
    bolt_probe::{BoltError, check_controller},
    console, events,
    mouse_guide::MouseGuide,
    volume::EndpointVolume,
    volume_osd::VolumeOsd,
};
use crate::{
    mx_repeat::{Output, SECONDS, Trial},
    mx_reports::Reports,
    volume_feedback::Feedback,
};
use std::{
    os::windows::io::OwnedHandle,
    sync::Arc,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindowVisible};

struct Host {
    guide: MouseGuide,
    volume: EndpointVolume,
    bar: Feedback<VolumeOsd>,
    start: Instant,
}

impl Host {
    fn live(&self) -> bool {
        // SAFETY: the guide and its message pump belong to this thread.
        let hwnd = self.guide.hwnd();
        self.guide.pump()
            && unsafe {
                GetForegroundWindow() == hwnd && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0
            }
            && !console::interrupted()
    }

    fn elapsed(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn advance(
        &self,
        trial: &mut Trial,
        packet: Option<&[u8; 20]>,
        current: &dyn Fn() -> bool,
    ) -> Result<Option<Instant>, BoltError> {
        self.bar.update(self.elapsed());
        if !self.live() {
            return Err(BoltError::Cancelled);
        }
        let now = self.elapsed();
        let output = Checked {
            host: self,
            current,
            limit: trial.write_limit_ms(now),
        };
        let keep = trial.step(now, packet.map(|v| &v[..]), &output)?;
        if !self
            .guide
            .update_repeat(self.elapsed(), trial.level(), trial.stage())
        {
            return Err(BoltError::Cancelled);
        }
        if !keep {
            return Ok(None);
        }
        // The 50ms wakeup is only for pumping this short-lived guide. P1
        // supplies an absolute repeat deadline independent of that cadence.
        let ui = Instant::now() + Duration::from_millis(50);
        let next = trial
            .deadline_ms()
            .into_iter()
            .chain(self.bar.deadline_ms())
            .map(|ms| self.start + Duration::from_millis(ms))
            .fold(ui, Instant::min);
        Ok(Some(next))
    }
}

struct Checked<'a> {
    host: &'a Host,
    current: &'a dyn Fn() -> bool,
    limit: u64,
}

impl Output for Checked<'_> {
    type Error = BoltError;

    fn set(&self, target: u8) -> Result<u8, BoltError> {
        check_controller()?;
        let h = self.host;
        let value = h
            .volume
            .set(target, || {
                h.live() && h.elapsed() < self.limit && (self.current)()
            })
            .map_err(BoltError::Audio)?;
        h.bar
            .confirmed(h.elapsed(), value, h.volume.muted())
            .map_err(BoltError::VolumeBar)?;
        Ok(value)
    }

    fn read(&self) -> Result<u8, BoltError> {
        check_controller()?;
        let value = self.host.volume.read().map_err(BoltError::Audio)?;
        if !self.host.live() || !(self.current)() {
            return Err(BoltError::Cancelled);
        }
        Ok(value)
    }
}

pub(super) fn run(
    handle: &OwnedHandle,
    reports: Reports,
    report: &mut Option<Trial>,
) -> Result<(), BoltError> {
    check_controller()?;
    if console::interrupted() {
        return Err(BoltError::Cancelled);
    }
    let volume = EndpointVolume::open().map_err(BoltError::Audio)?;
    let initial = volume.read().map_err(BoltError::Audio)?;
    let reports = Arc::new(reports);
    let trial = report.insert(Trial::new(Arc::clone(&reports), initial));
    if trial.deadline_ms().is_none() {
        return Ok(());
    }
    let bar = Feedback::new(VolumeOsd::new().map_err(BoltError::VolumeBar)?);
    let guide = MouseGuide::open_repeat(initial).map_err(BoltError::Guide)?;
    let host = Host {
        guide,
        volume,
        bar,
        start: Instant::now(),
    };
    let mut error = None;
    let result = events::watch_scheduled::<20>(
        handle,
        host.start,
        Duration::from_secs(SECONDS),
        move |packet| reports.background(packet),
        |packet, current| match host.advance(trial, packet, current) {
            Ok(next) => next,
            Err(err) => {
                error = Some(err);
                None
            }
        },
    );
    host.bar.dismiss();
    if let Some(err) = error {
        return Err(err);
    }
    result.map_err(BoltError::Capture)?;
    if trial.deadline_ms().is_some() {
        // The reader may reach the absolute deadline before the UI callback.
        // This path records a timeout and must not synthesize a release.
        trial.timeout();
    }
    check_controller()
}

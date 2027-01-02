//! One bounded P6 pause/resume cycle. Only a fresh, revalidated handle
//! may start the second interval. Nothing holds the keyboard while paused.
use crate::{
    light_trial::{self, Display, HoldGuide},
    mode::{self, IdleRead},
};
use std::fmt;

pub(crate) const LIMIT_MS: u64 = 90_000;
pub(crate) const CHECK_MS: u64 = 24_000;
pub(crate) const CONFLICT_MS: u64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Settings,
    MixDone,
    Power(usize, crate::status_trial::Power),
    Saved(crate::config::Lights),
    Brightness(u8),
    Discarded,
    EditorFailed(crate::settings_trial::Error),
    Pause,
    Resume,
    Exit,
    Interrupted,
    Timeout,
}

pub(crate) trait Guide: HoldGuide {
    fn remaining_ms(&self) -> u64;
    fn wait(&self, ms: u64) -> Result<Event, u32>;
    fn set_active(&self, active: bool) -> Result<(), u32>;
}

pub(crate) struct Interval {
    event: Result<Event, u32>,
    checks: usize,
    early: bool,
}

pub(crate) fn active<T: Display>(
    io: &mut T,
    guide: &impl Guide,
) -> Result<Interval, light_trial::Error<T::Error>> {
    // The caller releases the exclusive handle before publishing "paused".
    // An icon failure after the first frame still needs CLOSE + restoration.
    let ((event, checks), early) = mode::with_idle_readback(
        io,
        || guide.cancelled(),
        |io| {
            light_trial::single_frame(io, guide)?;
            Ok(guide.set_active(true))
        },
        |io, icon, checks| {
            if let Err(code) = *icon {
                return IdleRead::Terminal((Err(code), checks));
            }
            let read_at = io.now_ms().saturating_add(CHECK_MS);
            loop {
                let left = guide.remaining_ms();
                if left == 0 {
                    return IdleRead::Terminal((Ok(Event::Timeout), checks));
                }
                let until_read = read_at.saturating_sub(io.now_ms());
                if until_read == 0 {
                    return IdleRead::Checkpoint((Ok(Event::Timeout), checks));
                }
                // Block on UI/stop events or the next safety check. A GET
                // every 24 s reuses the P2 hold trial's validated schedule.
                let event = guide.wait(left.min(until_read).min(CONFLICT_MS));
                if event.is_ok() && guide.remaining_ms() == 0 {
                    return IdleRead::Terminal((Ok(Event::Timeout), checks));
                }
                if event != Ok(Event::Timeout) {
                    return IdleRead::Terminal((event, checks));
                }
                if light_trial::check(io).is_err() {
                    return IdleRead::Terminal((Ok(Event::Interrupted), checks));
                }
            }
        },
        |io| light_trial::close(io, Ok(())),
    )?;
    Ok(Interval {
        event,
        checks,
        early,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum End {
    Exit,
    Deadline,
    Interrupted,
    Unexpected,
    HardwareEarly,
}

pub struct Summary {
    intervals: usize,
    pauses: usize,
    checks: usize,
    end: End,
}

impl Summary {
    pub fn passed(&self) -> bool {
        self.intervals == 2 && self.pauses == 1 && self.end == End::Exit
    }

    pub fn expected_attempts(&self) -> usize {
        // Per interval: properties 3, entry 4, OPEN + one frame, GET_MODE,
        // CLOSE + hardware SET/GET. No CLOSE or SET after early Hardware.
        self.intervals * 13 + self.checks - if self.end == End::HardwareEarly { 3 } else { 0 }
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Tray | G1 frame ACKs={} pauses={} resumes={} | mode checks={} end={:?}",
            self.intervals,
            self.pauses,
            self.intervals.saturating_sub(1),
            self.checks,
            self.end
        )?;
        write!(
            f,
            "Hardware returns verified={} | result={}",
            self.intervals,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

pub(crate) fn run<E>(
    guide: &impl Guide,
    mut acquire: impl FnMut() -> Result<Interval, E>,
    ui_error: impl Fn(u32) -> E,
) -> Result<Summary, E> {
    let mut report = Summary {
        intervals: 0,
        pauses: 0,
        checks: 0,
        end: End::Interrupted,
    };
    report.end = loop {
        if guide.remaining_ms() == 0 {
            break End::Deadline;
        }
        if guide.cancelled() {
            break End::Interrupted;
        }
        let interval = acquire()?;
        report.intervals += 1;
        report.checks += interval.checks;
        let event = interval.event.map_err(&ui_error)?;
        if interval.early {
            break End::HardwareEarly;
        }
        match event {
            Event::Exit => break End::Exit,
            Event::Timeout => break End::Deadline,
            Event::Interrupted => break End::Interrupted,
            Event::Pause if report.intervals == 1 => report.pauses += 1,
            _ => break End::Unexpected,
        }
        guide.set_active(false).map_err(&ui_error)?;
        let left = guide.remaining_ms();
        if left == 0 {
            break End::Deadline;
        }
        match guide.wait(left).map_err(&ui_error)? {
            Event::Resume => continue,
            Event::Exit => break End::Exit,
            Event::Timeout => break End::Deadline,
            Event::Interrupted => break End::Interrupted,
            _ => break End::Unexpected,
        }
    };
    Ok(report)
}

#[cfg(test)]
mod tests;

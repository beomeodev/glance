//! One bounded, explicitly confirmed four-click trial. Only accepted releases
//! can produce effects. Timers can observe focus or stop, never send input.
pub(crate) mod levels;

use crate::{
    input::{Direction, volume},
    mx_signals::Capture,
};
use std::fmt;

pub(crate) const SECONDS: u64 = 24;
const HOLD_MS: u64 = 1500;
const TRANSITION_MS: u64 = 2500;
const RESTORED_MS: u64 = 200;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Focus {
    Guide,
    Desktop,
    Transient,
    Other,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum GuideState {
    Open,
    Minimized,
    Hidden,
}

pub(crate) trait Output {
    type Error;
    fn lower(&self, target: u8) -> Result<u8, Self::Error>;
    fn restore(&self) -> Result<u8, Self::Error>;
    fn toggle(&self, from: Focus) -> Result<(), Self::Error>;
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    Guide,
    Showing(u64),
    Desktop,
    Returning(u64),
    Done { foreground: bool },
}

#[derive(Debug)]
enum Stop {
    InitialVolume,
    Deadline,
    Held,
    Sequence,
    TransitionTimeout,
    Focus,
    EarlyClick,
    Output,
    Readback,
}

#[derive(Debug)]
pub(crate) struct Trial {
    capture: Capture,
    pressed: Option<u64>,
    initial: u8,
    lower: Option<u8>,
    restored: Option<u8>,
    phase: Phase,
    minimized_before_return: bool,
    restored_since: Option<u64>,
    stop: Option<Stop>,
}

impl Trial {
    pub(crate) fn new(slot: u8, index: u8, initial: u8) -> Self {
        Self {
            capture: Capture::for_actions(slot, index),
            pressed: None,
            initial,
            lower: None,
            restored: None,
            phase: Phase::Guide,
            minimized_before_return: false,
            restored_since: None,
            stop: (!(1..=100).contains(&initial)).then_some(Stop::InitialVolume),
        }
    }

    pub(crate) fn completed(&self) -> usize {
        self.capture.completed()
    }

    pub(crate) fn level(&self) -> u8 {
        self.restored.or(self.lower).unwrap_or(self.initial)
    }

    pub(crate) fn passed(&self) -> bool {
        matches!(self.phase, Phase::Done { .. }) && self.stop.is_none() && self.capture.passed()
    }

    fn stop(&mut self, reason: Stop) -> bool {
        self.stop.get_or_insert(reason);
        false
    }

    fn active(&mut self, now: u64) -> bool {
        if self.stop.is_some() || matches!(self.phase, Phase::Done { .. }) {
            return false;
        }
        if now >= SECONDS * 1000 {
            return self.stop(Stop::Deadline);
        }
        if self
            .pressed
            .is_some_and(|t| now.saturating_sub(t) >= HOLD_MS)
        {
            return self.stop(Stop::Held);
        }
        true
    }

    /// Check before every packet and while waiting. The shell may restore
    /// our window behind another app even when the request succeeded.
    pub(crate) fn poll(&mut self, now: u64, focus: Focus, guide: GuideState) -> bool {
        if !self.active(now) {
            return false;
        }
        match (self.phase, focus) {
            (Phase::Showing(t) | Phase::Returning(t), _)
                if now.saturating_sub(t) >= TRANSITION_MS =>
            {
                return self.stop(Stop::TransitionTimeout);
            }
            (Phase::Showing(_) | Phase::Desktop, Focus::Desktop) => {
                self.phase = Phase::Desktop;
                self.minimized_before_return = guide == GuideState::Minimized;
            }
            (Phase::Returning(_), _) => {
                // No further effects are possible. Don't steal focus or
                // toggle again just because Explorer activated a peer first.
                if guide == GuideState::Open && focus == Focus::Guide {
                    self.phase = Phase::Done { foreground: true };
                    return false;
                }
                if self.minimized_before_return
                    && guide == GuideState::Open
                    && focus == Focus::Other
                {
                    let since = *self.restored_since.get_or_insert(now);
                    if now.saturating_sub(since) >= RESTORED_MS {
                        self.phase = Phase::Done { foreground: false };
                        return false;
                    }
                } else {
                    self.restored_since = None;
                }
            }
            (Phase::Showing(_), Focus::Guide | Focus::Transient) | (Phase::Guide, Focus::Guide) => {
            }
            _ => return self.stop(Stop::Focus),
        }
        true
    }

    pub(crate) fn feed<O: Output>(
        &mut self,
        packet: &[u8],
        now: u64,
        out: &O,
    ) -> Result<bool, O::Error> {
        if !self.active(now) {
            return Ok(false);
        }
        let before = self.completed();
        if !self.capture.feed(packet) {
            return Ok(self.stop(Stop::Sequence));
        }
        if self.capture.held() {
            if matches!(self.phase, Phase::Showing(_) | Phase::Returning(_)) {
                return Ok(self.stop(Stop::EarlyClick));
            }
            self.pressed.get_or_insert(now);
        }
        if before == self.completed() {
            return Ok(true);
        }
        self.pressed = None;
        // An error is terminal, even if Windows applied part of an operation.
        self.stop = Some(Stop::Output);
        match (before, self.phase) {
            (0, Phase::Guide) => {
                let target = volume(self.initial, Direction::Down);
                self.lower = Some(out.lower(target)?);
                if self.lower != Some(target) {
                    self.stop = Some(Stop::Readback);
                    return Ok(false);
                }
            }
            (1, Phase::Guide) => {
                self.restored = Some(out.restore()?);
                if self.restored != Some(self.initial) {
                    self.stop = Some(Stop::Readback);
                    return Ok(false);
                }
            }
            (2, Phase::Guide) => {
                out.toggle(Focus::Guide)?;
                self.phase = Phase::Showing(now);
            }
            (3, Phase::Desktop) => {
                out.toggle(Focus::Desktop)?;
                self.phase = Phase::Returning(now);
            }
            _ => return Ok(false),
        }
        self.stop = None;
        Ok(true)
    }
}

impl fmt::Display for Trial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level = |v: Option<u8>| v.map_or_else(|| "?".into(), |n| n.to_string());
        let (sent, desktop, guide) = match self.phase {
            Phase::Guide => (0, false, false),
            Phase::Showing(_) => (1, false, false),
            Phase::Desktop => (1, true, false),
            Phase::Returning(_) => (2, true, false),
            Phase::Done { .. } => (2, true, true),
        };
        write!(
            f,
            "{}\nVolume readback: {} -> {} -> {}\nShell.ToggleDesktop={sent} | desktop seen={desktop} | guide restored={guide}",
            self.capture,
            self.initial,
            level(self.lower),
            level(self.restored)
        )?;
        if sent == 2 {
            let foreground = matches!(self.phase, Phase::Done { foreground: true });
            write!(
                f,
                " | minimized before return={} | guide foreground={foreground}",
                self.minimized_before_return
            )?;
        }
        if let Some(stop) = &self.stop {
            write!(f, " | stopped={stop:?}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

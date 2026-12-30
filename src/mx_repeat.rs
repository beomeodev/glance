//! Bounded, two-hold MX trial. Run the production Mouse policy, but limit
//! physical volume changes and require a quiet readback after each release.
mod reports;
pub(crate) use reports::Reports;
use reports::Route;
use std::sync::Arc;

use crate::{
    config::{Config, Mouse as Settings},
    input::{Action, Direction, Mouse, MouseButtons, volume},
    mx_signals::Capture,
};
use std::fmt;

pub(crate) const SECONDS: u64 = 20;
const HOLD_LIMIT_MS: u64 = 3000;
const QUIET_MS: u64 = 450;
const STEPS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    Back,
    Lowering,
    Wait,
    Forward,
    Raising,
    Checking,
    Done,
}

pub(crate) trait Output {
    type Error;
    fn set(&self, target: u8) -> Result<u8, Self::Error>;
    fn read(&self) -> Result<u8, Self::Error>;
}

#[derive(Debug)]
enum Stop {
    InitialVolume,
    Deadline,
    MissingRelease,
    Sequence,
    UnexpectedFeature,
    TooEarly,
    Policy,
    Output,
    Readback,
}

#[derive(Default)]
struct Hold {
    held_ms: Option<u64>,
    first_repeat_ms: Option<u64>,
    ticks: usize,
    writes: usize,
    quiet: bool,
}

pub(crate) struct Trial {
    capture: Capture,
    reports: Arc<Reports>,
    mouse: Mouse,
    generation: u64,
    settings: Settings,
    stage: Stage,
    since: u64,
    levels: Vec<u8>,
    holds: [Hold; 2],
    stop: Option<Stop>,
}

impl Trial {
    pub(crate) fn new(reports: Arc<Reports>, initial: u8) -> Self {
        let (slot, index) = reports.buttons();
        let mut mouse = Mouse::default();
        let generation = mouse.connect();
        let settings = Config::default().mouse;
        // The guide starts with buttons up and the reader flushes stale
        // packets. This receiver can start with a down event, without an
        // initial empty notification. No effect on the baseline itself.
        mouse.buttons(generation, MouseButtons::default(), 0, &settings);
        Self {
            capture: Capture::for_repeat(slot, index),
            reports,
            mouse,
            generation,
            settings,
            stage: Stage::Back,
            since: 0,
            levels: vec![initial],
            holds: Default::default(),
            stop: (!(2..=100).contains(&initial)).then_some(Stop::InitialVolume),
        }
    }

    pub(crate) fn stage(&self) -> Stage {
        self.stage
    }

    pub(crate) fn level(&self) -> u8 {
        *self.levels.last().unwrap()
    }

    pub(crate) fn passed(&self) -> bool {
        self.stop.is_none()
            && self.stage == Stage::Done
            && self.capture.passed()
            && self
                .holds
                .iter()
                .all(|h| h.quiet && h.ticks > 0 && h.writes >= 2)
            && self.level() == self.levels[0]
    }

    pub(crate) fn deadline_ms(&self) -> Option<u64> {
        if self.stop.is_some() || self.stage == Stage::Done {
            return None;
        }
        let end = SECONDS * 1000;
        let deadline = match self.stage {
            Stage::Lowering | Stage::Raising => self
                .mouse
                .deadline_ms()
                .unwrap_or(end)
                .min(self.since + HOLD_LIMIT_MS),
            Stage::Wait | Stage::Checking => self.since + QUIET_MS,
            _ => end,
        };
        Some(deadline.min(end))
    }

    /// Upper bound for the final Windows guard after the endpoint lookup.
    pub(crate) fn write_limit_ms(&self, now: u64) -> u64 {
        let pressed = if matches!(self.stage, Stage::Lowering | Stage::Raising) {
            self.since
        } else {
            now
        };
        (pressed + HOLD_LIMIT_MS).min(SECONDS * 1000)
    }

    fn reject(&mut self, stop: Stop) -> bool {
        self.mouse.disconnect();
        self.stop.get_or_insert(stop);
        false
    }

    pub(crate) fn timeout(&mut self) {
        self.reject(Stop::Deadline);
    }

    fn effect<O: Output>(
        &mut self,
        now: u64,
        action: &Action,
        repeated: bool,
        out: &O,
    ) -> Result<bool, O::Error> {
        let (i, direction) = match self.stage {
            Stage::Lowering => (0, Direction::Down),
            Stage::Raising => (1, Direction::Up),
            _ => return Ok(self.reject(Stop::Policy)),
        };
        if *action != Action::Volume(direction) {
            return Ok(self.reject(Stop::Policy));
        }
        let current = self.level();
        let target = volume(current, direction).min(self.levels[0]);
        let hold = &mut self.holds[i];
        if repeated {
            hold.ticks += 1;
            hold.first_repeat_ms
                .get_or_insert(now.saturating_sub(self.since));
        }
        // Continue observing the repeat clock at a limit. No redundant
        // writes, and a suppressed tick is not counted as a real change.
        if hold.writes >= STEPS || current == target {
            return Ok(true);
        }
        let observed = out.set(target).inspect_err(|_| {
            self.reject(Stop::Output);
        })?;
        if observed != target {
            return Ok(self.reject(Stop::Readback));
        }
        self.levels.push(observed);
        self.holds[i].writes += 1;
        Ok(true)
    }

    fn edge<O: Output>(&mut self, now: u64, packet: &[u8], out: &O) -> Result<bool, O::Error> {
        match self.reports.route(packet) {
            Route::Background => return Ok(true),
            Route::Stop => return Ok(self.reject(Stop::UnexpectedFeature)),
            Route::Button => {}
        }
        let old = self.capture.held();
        if !self.capture.feed(packet) {
            return Ok(self.reject(Stop::Sequence));
        }
        let held = self.capture.held();
        if held == old {
            return Ok(true);
        }
        let keys = MouseButtons {
            back: held && self.stage == Stage::Back,
            front: held && self.stage == Stage::Forward,
            thumb: false,
        };
        let actions = self
            .mouse
            .buttons(self.generation, keys, now, &self.settings);
        if held {
            self.stage = match self.stage {
                Stage::Back => Stage::Lowering,
                Stage::Forward => Stage::Raising,
                _ => return Ok(self.reject(Stop::TooEarly)),
            };
            self.since = now;
            let [action] = actions.as_slice() else {
                return Ok(self.reject(Stop::Policy));
            };
            return self.effect(now, action, false, out);
        }
        if !actions.is_empty() || self.mouse.deadline_ms().is_some() {
            return Ok(self.reject(Stop::Policy));
        }
        let (i, stage) = match self.stage {
            Stage::Lowering => (0, Stage::Wait),
            Stage::Raising => (1, Stage::Checking),
            _ => return Ok(self.reject(Stop::Sequence)),
        };
        self.holds[i].held_ms = Some(now.saturating_sub(self.since));
        self.stage = stage;
        self.since = now;
        Ok(true)
    }

    /// Process one packet or one deadline, never both. Release wins ties.
    pub(crate) fn step<O: Output>(
        &mut self,
        now: u64,
        packet: Option<&[u8]>,
        out: &O,
    ) -> Result<bool, O::Error> {
        let Some(deadline) = self.deadline_ms() else {
            return Ok(false);
        };
        if now >= SECONDS * 1000 {
            self.timeout();
            return Ok(false);
        }
        if matches!(self.stage, Stage::Lowering | Stage::Raising)
            && now >= self.since + HOLD_LIMIT_MS
        {
            return Ok(self.reject(Stop::MissingRelease));
        }
        if let Some(packet) = packet {
            return self.edge(now, packet, out);
        }
        if now < deadline {
            return Ok(true);
        }
        if let Some(action) = self.mouse.tick(self.generation, now) {
            return self.effect(now, &action, true, out);
        }
        let (i, next) = match self.stage {
            Stage::Wait => (0, Stage::Forward),
            Stage::Checking => (1, Stage::Done),
            _ => return Ok(self.reject(Stop::Policy)),
        };
        let actual = out.read().inspect_err(|_| {
            self.reject(Stop::Output);
        })?;
        if actual != self.level() {
            return Ok(self.reject(Stop::Readback));
        }
        self.holds[i].quiet = true;
        self.stage = next;
        Ok(next != Stage::Done)
    }
}

impl fmt::Display for Trial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}\n{}", self.capture, self.reports)?;
        for (label, h) in ["Back", "Forward"].into_iter().zip(&self.holds) {
            let ms = |value: Option<u64>| value.map_or_else(|| "?".into(), |v| v.to_string());
            writeln!(
                f,
                "{label} held={}ms firstRepeat={}ms ticks={} writes={} quiet{QUIET_MS}ms={}",
                ms(h.held_ms),
                ms(h.first_repeat_ms),
                h.ticks,
                h.writes,
                h.quiet
            )?;
        }
        write!(f, "Volume readback: {}", self.levels[0])?;
        for level in &self.levels[1..] {
            write!(f, " -> {level}")?;
        }
        write!(
            f,
            " | stage={:?} | repeat={}",
            self.stage(),
            if self.passed() { "MATCH" } else { "CHECK" }
        )?;
        if let Some(stop) = &self.stop {
            write!(f, " | stopped={stop:?}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Trial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests;

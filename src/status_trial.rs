//! A single live snapshot drives a short K100 lighting test. Only the middle
//! charge and idle transitions use a demonstration clock. No system input is
//! sent and no sampling or config parsing occurs in Software mode.
use crate::{
    bragi::REPORT_LEN,
    config::Config,
    light_trial::{Display, Failure, HoldGuide, REQUEST_MS, check, send},
    lights::{Charge, Dashboard, Key, Locks, OFF, Reading, Source},
    mode, rgb,
};
use std::fmt;

pub const WINDOW_MS: u64 = 15_000;
const PREVIEW: u64 = 5_000;
const DIM: u64 = 8_000;
const DARK: u64 = 10_000;
const WAKE: u64 = 11_000;
const HALF: u64 = 500;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) struct Power {
    pub(crate) percent: Option<u8>,
    pub(crate) status: u8,
    pub(crate) external: Option<u8>,
}

impl Power {
    // Only the two combinations actually observed in 186a503 on B034.
    pub(crate) fn charge(self) -> Charge {
        match (self.status, self.external) {
            (0, Some(0)) => Charge::Discharging,
            (1, Some(1)) => Charge::Charging,
            _ => Charge::Unknown,
        }
    }

    pub(crate) fn reading(self, preview: bool) -> Reading {
        Reading::Report {
            source: Source::Unified,
            percent: self.percent,
            charge: if preview {
                Charge::Charging
            } else {
                self.charge()
            },
        }
    }
}

#[derive(Debug)]
pub enum Error<E> {
    Mode(mode::Error<E>),
    Open(Failure<E>),
    Display(Failure<E>),
    Close(Failure<E>),
}

impl<E> From<mode::Error<E>> for Error<E> {
    fn from(error: mode::Error<E>) -> Self {
        Self::Mode(error)
    }
}

pub struct Summary {
    power: Power,
    gauges: [Option<f64>; 3],
    bars: [usize; 3],
    locks: Locks,
    planned: usize,
    sent: usize,
    stopped: bool,
    pub already_hardware: bool,
}

pub(crate) fn expected_attempts(sent: usize, already_hardware: bool) -> usize {
    6 + crate::mx_probe::POWER_REQUESTS + keyboard_attempts(sent, already_hardware)
}

pub(crate) fn keyboard_attempts(sent: usize, already_hardware: bool) -> usize {
    // K100 properties, mode entry, OPEN, frames, mode readback and,
    // only if still Software, CLOSE + return and verify.
    3 + 4 + 1 + sent + 1 + if already_hardware { 0 } else { 3 }
}

impl Summary {
    pub fn expected_attempts(&self) -> usize {
        expected_attempts(self.sent, self.already_hardware)
    }

    pub fn passed(&self) -> bool {
        !self.stopped
            && !self.already_hardware
            && self.sent == self.planned
            && self.power.percent.is_some()
            && self.power.charge() != Charge::Unknown
            && self.gauges.iter().all(Option::is_some)
            && [self.locks.caps, self.locks.num, self.locks.scroll]
                .iter()
                .all(Option::is_some)
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Status | MX=")?;
        if let Some(percent) = self.power.percent {
            write!(f, "{percent}%")?;
        } else {
            write!(f, "Unknown")?;
        }
        write!(f, " {:?} | pad=", self.power.charge())?;
        match (self.power.charge(), self.power.percent) {
            (Charge::Charging, _) => write!(f, "blink")?,
            (_, Some(value)) => write!(f, "{}", (value / 10).min(9))?,
            _ => write!(f, "off")?,
        }
        if self.power.charge() == Charge::Unknown {
            write!(f, " | code={} external=", self.power.status)?;
            match self.power.external {
                Some(external) => write!(f, "{external}")?,
                None => write!(f, "?")?,
            }
        }
        for (i, label) in ["CPU", "RAM", "GPU"].iter().enumerate() {
            write!(f, " | {label}=")?;
            match self.gauges[i] {
                Some(value) => write!(f, "{value:.1}%({}/4)", self.bars[i])?,
                None => write!(f, "Unknown")?,
            }
        }
        let toggle = |v| match v {
            Some(true) => "on",
            Some(false) => "off",
            None => "?",
        };
        writeln!(
            f,
            " | Caps/Num/Scroll={}/{}/{}",
            toggle(self.locks.caps),
            toggle(self.locks.num),
            toggle(self.locks.scroll)
        )?;
        write!(
            f,
            "Preview charge/dim/off/wake | frame ACKs={}/{} stopped={} | result={}",
            self.sent,
            self.planned,
            self.stopped,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

pub(crate) type Step = (u64, [u8; REPORT_LEN]);

fn schedule(power: Power, gauges: [Option<f64>; 3], locks: Locks) -> (Summary, Vec<Step>) {
    // Test-only timing. Never write these values to a user configuration.
    let mut lights = Config::default().lights;
    lights.idle_enabled = true;
    lights.charge_half_period_ms = HALF;
    lights.dim_after_seconds = DIM / 1000;
    lights.off_after_seconds = DARK / 1000;
    let mut dashboard = Dashboard::default();
    dashboard.locks = locks;
    dashboard.metrics(gauges);
    let mouse = dashboard.mouse_changed();
    dashboard.battery(mouse, 0, power.reading(false));
    let base = dashboard.frame(&lights, 0);
    let bars = std::array::from_fn(|i| {
        (1..=4)
            .filter(|key| base.color(Key::F((i * 4 + key) as u8)) != OFF)
            .count()
    });
    let mut steps: Vec<Step> = Vec::new();
    let mut at = 0;
    while at < WINDOW_MS {
        match at {
            PREVIEW => dashboard.battery(mouse, at, power.reading(true)),
            DIM => dashboard.battery(mouse, at, power.reading(false)),
            WAKE => dashboard.activity(at),
            _ => {}
        }
        let frame = rgb::status_frame(&dashboard.frame(&lights, at));
        if steps.last().is_none_or(|(_, last)| last != &frame) {
            steps.push((at, frame));
        }
        let transition = [PREVIEW, DIM, WAKE, WINDOW_MS]
            .into_iter()
            .find(|&next| next > at)
            .unwrap_or(WINDOW_MS);
        at = transition.min(dashboard.wake_ms(&lights, at).unwrap_or(WINDOW_MS));
    }
    let summary = Summary {
        power,
        gauges,
        bars,
        locks,
        planned: steps.len(),
        sent: 0,
        stopped: false,
        already_hardware: false,
    };
    (summary, steps)
}

pub(crate) fn display<T: Display>(
    io: &mut T,
    guide: &impl HoldGuide,
    sent: &mut usize,
    stopped: &mut bool,
    steps: &[Step],
) -> Result<(), Failure<T::Error>> {
    let start = io.now_ms();
    if !guide.begin() {
        *stopped = true;
        return Ok(());
    }
    loop {
        if guide.cancelled() {
            *stopped = true;
            return Ok(());
        }
        let next = steps.get(*sent);
        let due = start.saturating_add(next.map_or(WINDOW_MS, |s| s.0));
        let delay = due.saturating_sub(io.now_ms());
        if delay != 0 {
            // The guide handles Esc and focus loss. Bound cancellation latency
            // without rendering, enumerating or touching HID on these wakes.
            io.wait_ms(delay.min(250));
            continue;
        }
        check(io)?;
        if guide.cancelled() {
            *stopped = true;
            return Ok(());
        }
        // Don't replay missed flashes following a stalled thread or resume.
        if io.now_ms().saturating_sub(due) >= HALF / 2 {
            return Err(Failure::Timeout);
        }
        let Some((_, packet)) = next else {
            return Ok(());
        };
        send(io, packet, due.saturating_add(HALF))?;
        *sent += 1;
    }
}

pub(crate) fn run<T: Display>(
    io: &mut T,
    guide: &impl HoldGuide,
    power: Power,
    gauges: [Option<f64>; 3],
    locks: Locks,
) -> Result<Summary, Error<T::Error>> {
    let (mut summary, steps) = schedule(power, gauges, locks);
    let already_hardware = with_display(io, guide, &mut summary, |io, state| {
        display(io, guide, &mut state.sent, &mut state.stopped, &steps)
    })?;
    summary.already_hardware = already_hardware;
    Ok(summary)
}

/// Share the same K100 entry, terminal mode read, close and restoration
/// policy for both the deterministic preview and the live observations.
pub(crate) fn with_display<T: mode::Transport, S>(
    io: &mut T,
    guide: &impl HoldGuide,
    state: &mut S,
    observe: impl Fn(&mut T, &mut S) -> Result<(), Failure<T::Error>>,
) -> Result<bool, Error<T::Error>> {
    let (result, already_hardware) = with_checkpoints(io, guide, state, |io, state, _| {
        mode::IdleRead::Terminal(observe(io, state))
    })?;
    result.map_err(Error::Display)?;
    Ok(already_hardware)
}

pub(crate) fn with_checkpoints<T: mode::Transport, S, R>(
    io: &mut T,
    guide: &impl HoldGuide,
    state: &mut S,
    observe: impl Fn(&mut T, &mut S, usize) -> mode::IdleRead<R>,
) -> Result<(R, bool), Error<T::Error>> {
    mode::with_idle_readback(
        io,
        || guide.cancelled(),
        |io| {
            check(io).map_err(Error::Open)?;
            if guide.cancelled() {
                return Err(Error::Open(Failure::Cancelled));
            }
            let deadline = io.now_ms().saturating_add(REQUEST_MS);
            send(io, &rgb::open(), deadline).map_err(Error::Open)?;
            Ok(state)
        },
        |io, state, checks| observe(io, state, checks),
        |io| {
            let deadline = io.now_ms().saturating_add(REQUEST_MS);
            send(io, &rgb::close(), deadline).map_err(Error::Close)
        },
    )
}

#[cfg(test)]
pub(crate) mod mock;
#[cfg(test)]
mod tests;

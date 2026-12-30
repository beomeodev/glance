//! Short, foreground-only Windows trial. Real input drives the idle clock.
//! Do not toggle locks programmatically or replay input into another app.
use crate::{
    config::{Config, Lights},
    light_trial::{Failure, HoldGuide, check, send},
    lights::{Dashboard, Locks},
    mode::Transport,
    output::Output,
    rgb,
    status_trial::{self, Error, Power},
};
use std::fmt;

pub const WINDOW_MS: u64 = 35_000;
const DIM_MS: u64 = 4_000;
const DARK_MS: u64 = 7_000;
const SHOW_WAKE_MS: u64 = 1_500;
const MAX_FRAMES: usize = 96;
type Gauges = [Option<f64>; 3];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    Flip,
    Restore,
    Idle,
    Dim,
    Wake,
    Done,
}

/// Both fields are from the Windows tick domain. No coordinates or key data.
#[derive(Clone, Copy)]
pub(crate) struct Input {
    pub(crate) tick: u32,
    pub(crate) now: u32,
}

pub(crate) trait Observer: HoldGuide {
    fn locks(&self) -> Locks;
    fn last_input(&self) -> Option<Input>;
    fn metrics(&self) -> Option<Gauges>;
    fn show(&self, stage: Stage);
    fn wait(&self, milliseconds: u64);
}

fn toggles(l: Locks) -> [Option<bool>; 3] {
    [l.caps, l.num, l.scroll]
}

#[derive(Debug, PartialEq, Eq)]
enum End {
    Complete,
    Cancelled,
    Deadline,
    UnknownLocks,
    UnknownInput,
    Stalled,
    Limit,
}

#[derive(Debug)]
pub struct Summary {
    stage: Stage,
    end: End,
    caps_changes: usize,
    returned: bool,
    dim: bool,
    dark: bool,
    woke: bool,
    samples: usize,
    valid: [usize; 3],
    gauge_changes: usize,
    sent: usize,
    suppressed: usize,
    pub already_hardware: bool,
}

impl Summary {
    pub fn expected_attempts(&self) -> usize {
        status_trial::expected_attempts(self.sent, self.already_hardware)
    }

    pub fn passed(&self) -> bool {
        self.end == End::Complete
            && !self.already_hardware
            && self.returned
            && self.caps_changes >= 2
            && self.dim
            && self.dark
            && self.woke
            && self.samples >= 3
            && self.valid.iter().all(|&n| n >= 2)
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Live | Caps changes={} | locks restored={} | dim={} off={} wake={}",
            self.caps_changes,
            self.returned && self.caps_changes >= 2,
            self.dim,
            self.dark,
            self.woke
        )?;
        write!(
            f,
            "Samples={} valid CPU/RAM/GPU={}/{}/{} | gauge changes={} | frame ACKs={} suppressed={} | stage={:?} end={:?} result={}",
            self.samples,
            self.valid[0],
            self.valid[1],
            self.valid[2],
            self.gauge_changes,
            self.sent,
            self.suppressed,
            self.stage,
            self.end,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

struct Session {
    initial: Locks,
    lights: Lights,
    dashboard: Dashboard,
    output: Output,
    summary: Summary,
    last_tick: Option<u32>,
    activity: u64,
    dark_at: u64,
    done_at: u64,
}

impl Session {
    fn new(power: Power, gauges: Gauges, locks: Locks) -> Self {
        let mut lights = Config::default().lights;
        lights.dim_after_seconds = DIM_MS / 1000;
        lights.off_after_seconds = DARK_MS / 1000;
        lights.idle_enabled = false;
        let mut dashboard = Dashboard::default();
        dashboard.locks = locks;
        dashboard.metrics(gauges);
        let mouse = dashboard.mouse_changed();
        dashboard.battery(mouse, 0, power.reading(false));
        let mut output = Output::default();
        output.reset(true);
        Self {
            initial: locks,
            lights,
            dashboard,
            output,
            summary: Summary {
                stage: Stage::Flip,
                end: End::Cancelled,
                caps_changes: 0,
                returned: true,
                dim: false,
                dark: false,
                woke: false,
                samples: 1,
                valid: gauges.map(|g| usize::from(g.is_some())),
                gauge_changes: 0,
                sent: 0,
                suppressed: 0,
                already_hardware: false,
            },
            last_tick: None,
            activity: 0,
            dark_at: 0,
            done_at: 0,
        }
    }

    fn update_locks(&mut self, locks: Locks, now: u64) -> Result<bool, End> {
        if toggles(locks).contains(&None) {
            return Err(End::UnknownLocks);
        }
        let current = self.dashboard.locks;
        if toggles(locks) == toggles(current) {
            return Ok(false);
        }
        self.dashboard.locks = locks;
        let report = &mut self.summary;
        report.caps_changes += usize::from(locks.caps != current.caps);
        report.returned = toggles(locks) == toggles(self.initial);
        if report.caps_changes > 0 {
            report.stage = if report.returned {
                Stage::Idle
            } else {
                Stage::Restore
            };
            self.lights.idle_enabled = report.returned;
            self.activity = now;
            self.last_tick = None;
            self.dashboard.activity(now);
            report.dim = false;
            report.dark = false;
            report.woke = false;
        }
        Ok(true)
    }

    fn update_input(&mut self, input: Input, now: u64) {
        let changed = self
            .last_tick
            .replace(input.tick)
            .is_some_and(|old| old != input.tick);
        let age = u64::from(input.now.wrapping_sub(input.tick));
        let report = &mut self.summary;
        if changed {
            // Windows input stamps can go backwards. Treat an ambiguous stamp
            // as fresh activity but never certify a wake from a stale event.
            let event = now.checked_sub(age).filter(|&at| at >= self.activity);
            self.activity = event.unwrap_or(now);
            self.dashboard.activity(self.activity);
            if report.stage == Stage::Wake && event.is_some_and(|at| at > self.dark_at) {
                report.stage = Stage::Done;
                self.done_at = now;
                self.lights.idle_enabled = false;
                return;
            }
            report.stage = Stage::Idle;
            report.dim = false;
            report.dark = false;
        }
        let quiet = now - self.activity;
        if quiet >= DARK_MS && report.dim {
            report.stage = Stage::Wake;
        } else if quiet >= DIM_MS {
            report.stage = Stage::Dim;
        }
    }
}

fn observe<T: Transport>(
    io: &mut T,
    guide: &impl Observer,
    session: &mut Session,
) -> Result<End, Failure<T::Error>> {
    let start = io.now_ms();
    let end = start.saturating_add(WINDOW_MS);
    if !guide.begin() {
        return Ok(End::Cancelled);
    }
    let mut previous = 0;
    let mut next_scan = 0;
    let mut due = Some(0);
    let mut shown = None;
    loop {
        if guide.cancelled() {
            return Ok(End::Cancelled);
        }
        let now = io.now_ms().saturating_sub(start);
        if now >= WINDOW_MS {
            return Ok(End::Deadline);
        }
        if now.saturating_sub(previous) > 1500 {
            return Ok(End::Stalled);
        }
        previous = now;
        let changed = match session.update_locks(guide.locks(), now) {
            Ok(value) => value,
            Err(reason) => return Ok(reason),
        };
        let mut dirty = changed || due.is_some_and(|deadline| now >= deadline);
        let stage = session.summary.stage;
        if matches!(stage, Stage::Idle | Stage::Dim | Stage::Wake)
            && (stage != Stage::Idle || changed || now >= session.activity + DIM_MS)
        {
            let Some(input) = guide.last_input() else {
                return Ok(End::UnknownInput);
            };
            session.update_input(input, now);
            dirty |= stage != session.summary.stage;
        }
        if let Some(values) = guide.metrics() {
            session.summary.samples += 1;
            for (count, value) in session.summary.valid.iter_mut().zip(values) {
                *count += usize::from(value.is_some());
            }
            let changed = session.dashboard.metrics(values);
            session.summary.gauge_changes += usize::from(changed);
            if !dirty && (!changed || session.summary.stage == Stage::Wake) {
                // Keep the newest readings while dark, but don't even compose
                // another frame for an unchanged bucket or a dark keyboard.
                session.summary.suppressed += 1;
            } else {
                dirty = true;
            }
        }
        let stage = session.summary.stage;
        let inspected = now >= next_scan;
        if inspected {
            check(io)?;
            next_scan = now + 5000;
        }
        if dirty {
            let frame = session.dashboard.frame(&session.lights, now);
            if let Some(write) = session.output.begin(frame) {
                if session.summary.sent >= MAX_FRAMES {
                    return Ok(End::Limit);
                }
                if !inspected {
                    check(io)?;
                }
                if guide.cancelled() {
                    return Ok(End::Cancelled);
                }
                if io.now_ms().saturating_sub(start + now) >= 500 {
                    return Ok(End::Stalled);
                }
                let packet = rgb::status_frame(write.frame());
                send(io, &packet, end)?;
                session.output.finish(write, true);
                session.summary.sent += 1;
                match stage {
                    Stage::Dim => session.summary.dim = true,
                    Stage::Wake => {
                        session.summary.dark = true;
                        session.dark_at = io.now_ms().saturating_sub(start);
                    }
                    Stage::Done => session.summary.woke = true,
                    _ => {}
                }
            } else {
                session.summary.suppressed += 1;
            }
            due = session.dashboard.wake_ms(&session.lights, now);
        }
        if shown != Some(stage) {
            guide.show(stage);
            shown = Some(stage);
        }
        if stage == Stage::Done && now >= session.done_at + SHOW_WAKE_MS {
            return Ok(End::Complete);
        }
        let limit = if matches!(stage, Stage::Dim | Stage::Wake) {
            100
        } else {
            500
        };
        let delay = due
            .unwrap_or(WINDOW_MS)
            .min(WINDOW_MS)
            .min(now + limit)
            .saturating_sub(io.now_ms().saturating_sub(start));
        if delay > 0 {
            guide.wait(delay);
        }
    }
}

pub(crate) fn run<T: Transport>(
    io: &mut T,
    guide: &impl Observer,
    power: Power,
    gauges: Gauges,
    initial: Locks,
) -> Result<Summary, Error<T::Error>> {
    let mut session = Session::new(power, gauges, initial);
    let hardware = status_trial::with_display(io, guide, &mut session, |io, state| {
        state.summary.end = observe(io, guide, state)?;
        Ok(())
    })?;
    session.summary.already_hardware = hardware;
    Ok(session.summary)
}

#[cfg(test)]
mod tests;

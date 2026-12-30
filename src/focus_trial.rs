//! One focused browser field. The page supplies timing and cancellation
//! only. It cannot choose a language or trigger a color by advancing.
use crate::{
    ime_trial::{History, Sample},
    light_trial::{Display, Failure, HoldGuide, check, send},
    lights::Language,
    rgb, status_trial,
};
use std::fmt;

pub(crate) const LIMIT_MS: u64 = 21_000;
const INTERVAL_MS: u64 = 250;
const MAX_FRAMES: usize = 6;
const EXPECTED: [Language; 3] = [Language::English, Language::Korean, Language::English];

// Legacy immdev.h GETs. A modern IME can ignore them or return stale flags.
// The public Win32 SDK does not expose these two command IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Query {
    Open = 0x0005,
    Conversion = 0x0001,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Reading {
    Mode(Sample),
    NoIme,
    Failed(Query),
    Inconsistent,
    #[default]
    Transition,
}

impl Reading {
    fn sample(self) -> Sample {
        match self {
            Self::Mode(sample) => sample,
            _ => Sample::Unavailable,
        }
    }
}

pub(crate) fn korean(mut get: impl FnMut(Query) -> Option<u32>) -> Reading {
    const IME_CMODE_RESERVED: u32 = 0xf000_0000;
    let Some(open) = get(Query::Open) else {
        return Reading::Failed(Query::Open);
    };
    if open > 1 {
        return Reading::Inconsistent;
    }
    let Some(flags) = get(Query::Conversion) else {
        return Reading::Failed(Query::Conversion);
    };
    if flags & IME_CMODE_RESERVED != 0 {
        return Reading::Inconsistent;
    }
    let Some(after) = get(Query::Open) else {
        return Reading::Failed(Query::Open);
    };
    if after != open {
        return Reading::Inconsistent;
    }
    Reading::Mode(Sample::read(0x0412, Some(open == 1), Some(flags)))
}

pub(crate) trait Observer: HoldGuide {
    fn elapsed_ms(&self) -> u64;
    fn read(&self) -> Option<(u8, Reading)>;
    fn phase(&self) -> Option<u8>;
}

#[derive(Debug, Default, PartialEq, Eq)]
enum End {
    #[default]
    Interrupted,
    Deadline,
    Timing,
    FrameLimit,
    Complete,
}

#[derive(Default)]
pub struct Summary {
    history: History<Reading>,
    samples: [usize; 3],
    settled: [Sample; 3],
    frames: [Language; MAX_FRAMES],
    sent: usize,
    per_phase: [usize; 3],
    end: End,
    pub already_hardware: bool,
}

impl Summary {
    pub fn passed(&self) -> bool {
        self.end == End::Complete
            && !self.already_hardware
            && self.per_phase == [1; 3]
            && self.frames[..self.sent] == EXPECTED
            && self.settled.map(Sample::language) == EXPECTED
    }

    pub fn expected_attempts(&self) -> usize {
        // Three properties, mode entry, OPEN, frames, terminal readback.
        3 + 4 + 1 + self.sent + 1 + if self.already_hardware { 0 } else { 3 }
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Browser IME | samples={:?} | observations={}",
            self.samples, self.history
        )?;
        write!(
            f,
            "Settled={:?} | lights={:?} | frame ACKs={} | end={:?} result={}",
            self.settled,
            &self.frames[..self.sent],
            self.sent,
            self.end,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

fn observe<T: Display>(
    io: &mut T,
    guide: &impl Observer,
    state: &mut Summary,
) -> Result<(), Failure<T::Error>> {
    if !guide.begin() {
        return Ok(());
    }
    let start = io.now_ms();
    // Page timing starts before the property and mode checks.
    let end = start.saturating_add(LIMIT_MS.saturating_sub(guide.elapsed_ms()));
    let mut last = start;
    let mut phase = 0;
    let mut since = start;
    let mut previous = None;
    loop {
        if io.now_ms() >= end {
            state.end = End::Deadline;
            return Ok(());
        }
        let Some((step, reading)) = guide.read() else {
            return Ok(());
        };
        let now = io.now_ms();
        if now >= end {
            state.end = End::Deadline;
            return Ok(());
        }
        if now.saturating_sub(last) > 1_500 {
            state.end = End::Timing;
            return Ok(());
        }
        last = now;
        // Require three distinct dwell intervals even if a timer is stalled
        // or a stale tab marker is replayed. Never catch up missed phases.
        if step != phase {
            if step != phase + 1 || now.saturating_sub(since) < 2_000 {
                state.end = End::Timing;
                return Ok(());
            }
            if step == 3 {
                state.end = End::Complete;
                return Ok(());
            }
            phase = step;
            since = now;
            previous = None;
        }
        let index = usize::from(phase);
        state.history.push(reading);
        let sample = reading.sample();
        state.samples[index] += 1;
        // A single observation, even at the very end, cannot validate a phase.
        let stable = previous == Some(sample);
        previous = Some(sample);
        state.settled[index] = if stable { sample } else { Sample::Unavailable };
        let language = sample.language();
        if stable && state.frames[..state.sent].last() != Some(&language) {
            if state.sent == MAX_FRAMES {
                state.end = End::FrameLimit;
                return Ok(());
            }
            check(io)?;
            if guide.phase() != Some(phase) {
                return Ok(());
            }
            send(io, &rgb::language_frame(language), end)?;
            state.frames[state.sent] = language;
            state.sent += 1;
            state.per_phase[index] += 1;
        }
        io.wait_ms(INTERVAL_MS);
    }
}

pub(crate) fn run<T: Display>(
    io: &mut T,
    guide: &impl Observer,
) -> Result<Summary, status_trial::Error<T::Error>> {
    let mut state = Summary::default();
    state.already_hardware =
        status_trial::with_display(io, guide, &mut state, |io, state| observe(io, guide, state))?;
    Ok(state)
}

#[cfg(test)]
mod tests;

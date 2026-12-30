//! Compare a pair of user-designated tray glyphs. No page prompt, key
//! count, or legacy IMM flag can trigger an inferred language on its own.
mod glyph;
use crate::{
    ime_trial::{History, Sample},
    light_trial::{Display, Failure, HoldGuide, check, send},
    lights::Language,
    rgb, status_trial,
};
pub(crate) use glyph::Glyph;
use std::fmt;

const LIMIT_MS: u64 = 31_000;
const INTERVAL_MS: u64 = 250;
const MAX_FRAMES: usize = 8;
const PHASES: usize = 5;

// Separate parser from the scroll trial. Same random prefix, different
// activation grammar. H/E are user declarations, never live readings.
pub(crate) fn marker(nonce: &str, text: &[u16]) -> Option<(u8, u8)> {
    if nonce.len() != 32 || !nonce.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')) {
        return None;
    }
    let prefix = "Glance-"
        .encode_utf16()
        .chain(nonce.encode_utf16())
        .chain([b'-' as u16]);
    let [head @ .., mode, step, 32] = text.get(..43)? else {
        return None;
    };
    if !prefix.eq(head.iter().copied()) {
        return None;
    }
    match (
        u8::try_from(*mode).ok()?,
        u8::try_from(*step).ok()?.checked_sub(b'0')?,
    ) {
        cue @ ((b'W' | b'X', 0) | (b'H' | b'E', 0..=6)) => Some(cue),
        _ => None,
    }
}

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

#[derive(Default)]
pub(crate) struct Observation {
    pub step: u8,
    pub reading: Reading,
    pub conversion: Option<u32>,
    pub glyph: Option<Glyph>,
    pub label: Language,
    pub token: Option<u64>,
}

pub(crate) trait Observer: HoldGuide {
    fn initial(&self) -> Language;
    fn elapsed_ms(&self) -> u64;
    fn read(&self) -> Option<Observation>;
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

#[derive(Default, Debug, Copy, Clone, PartialEq, Eq)]
enum Match {
    #[default]
    Missing,
    First,
    Second,
    Other,
}

// Only relative changes leave this comparison. No raw accessibility
// fingerprint, conversion flags, or glyphs are retained in a summary.
#[derive(Default)]
struct Pair<T>(Option<T>, Option<T>);
impl<T: Copy + Eq> Pair<T> {
    fn mark(&mut self, sample: Option<T>) -> Match {
        let Some(sample) = sample else {
            return Match::Missing;
        };
        if sample == *self.0.get_or_insert(sample) {
            Match::First
        } else if sample == *self.1.get_or_insert(sample) {
            Match::Second
        } else {
            Match::Other
        }
    }
}

#[derive(Default)]
pub struct Summary {
    history: History<Reading>,
    conversion: History<Match>,
    accessibility: History<Match>,
    labels: History<Language>,
    icons: History<Match>,
    samples: [usize; PHASES],
    settled: [Language; PHASES],
    first: Language,
    frames: [Language; MAX_FRAMES],
    sent: usize,
    per_phase: [usize; PHASES],
    end: End,
    pub already_hardware: bool,
}

fn opposite(lang: Language) -> Language {
    match lang {
        Language::English => Language::Korean,
        Language::Korean => Language::English,
        Language::Unknown => Language::Unknown,
    }
}

impl Summary {
    pub fn passed(&self) -> bool {
        let a = self.first;
        let b = opposite(a);
        self.end == End::Complete
            && a != Language::Unknown
            && !self.already_hardware
            && self.per_phase == [1; PHASES]
            && self.frames[..self.sent] == [a, b, a, b, a]
            && self.frames[..self.sent] == self.settled
    }

    pub fn expected_attempts(&self) -> usize {
        3 + 4 + 1 + self.sent + 1 + if self.already_hardware { 0 } else { 3 }
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Browser IME | samples={:?} | observations={} | conversion={}",
            self.samples, self.history, self.conversion
        )?;
        writeln!(
            f,
            "Tray | declared={:?} | icons={} | accessibility={} | labels={}",
            self.first, self.icons, self.accessibility, self.labels
        )?;
        write!(
            f,
            "Settled={:?} | lights={:?} | frame ACKs={} | end={:?} pair={}",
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
    if !guide.begin() || state.first == Language::Unknown {
        return Ok(());
    }
    let start = io.now_ms();
    let end = start.saturating_add(LIMIT_MS.saturating_sub(guide.elapsed_ms()));
    let mut last = start;
    let mut phase = 1;
    let mut since = start;
    let mut icons = glyph::Tracker::default();
    let mut accessibility = Pair::default();
    let mut conversion = Pair::default();
    loop {
        if io.now_ms() >= end {
            state.end = End::Deadline;
            return Ok(());
        }
        let Some(obs) = guide.read() else {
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
        if obs.step != phase {
            if obs.step != phase + 1 || now.saturating_sub(since) < 1_500 {
                state.end = End::Timing;
                return Ok(());
            }
            if obs.step == 6 {
                state.end = End::Complete;
                return Ok(());
            }
            phase = obs.step;
            since = now;
            icons.reset_pending();
        }
        let index = usize::from(phase - 1);
        state.history.push(obs.reading);
        state.conversion.push(conversion.mark(obs.conversion));
        state.accessibility.push(accessibility.mark(obs.token));
        state.labels.push(obs.label);
        state.samples[index] += 1;
        state.settled[index] = Language::Unknown;
        if let Some(mark) = icons.update(phase, obs.glyph) {
            state.icons.push(mark);
            let language = match mark {
                Match::First => state.first,
                Match::Second => opposite(state.first),
                Match::Other | Match::Missing => Language::Unknown,
            };
            state.settled[index] = language;
            if state.frames[..state.sent].last() != Some(&language) {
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
        }
        io.wait_ms(INTERVAL_MS);
    }
}

pub(crate) fn run<T: Display>(
    io: &mut T,
    guide: &impl Observer,
) -> Result<Summary, status_trial::Error<T::Error>> {
    let mut state = Summary {
        first: guide.initial(),
        ..Default::default()
    };
    state.already_hardware =
        status_trial::with_display(io, guide, &mut state, |io, state| observe(io, guide, state))?;
    Ok(state)
}

#[cfg(test)]
mod tests;

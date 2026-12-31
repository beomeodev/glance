//! Compare a pair of user-designated tray glyphs. No page prompt, key
//! count, or legacy IMM flag can trigger an inferred language on its own.
mod glyph;
use crate::{
    ime_trial::History,
    light_trial::{Failure, HoldGuide, check, send},
    lights::Language,
    mode::Transport,
    rgb, status_trial,
};
pub(crate) use glyph::Glyph;
use std::fmt;

const LIMIT_MS: u64 = 50_000;
const IDLE_MS: u64 = 240;
const CONFIRM_MS: u64 = 20;
const BURST_MS: u64 = 180;
const MAX_FRAMES: usize = 8;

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
        cue @ ((b'W' | b'X', 0) | (b'H' | b'E', 0 | 1 | 6)) => Some(cue),
        _ => None,
    }
}

#[derive(Default)]
pub(crate) struct Observation {
    pub finish: bool,
    pub glyph: Option<Glyph>,
    pub label: Language,
    pub token: Option<u64>,
    // Relative age only. This is any session activity, not a key timestamp.
    pub activity_age: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Wake {
    pub notice: bool,
    pub activity: bool,
}

pub(crate) trait Observer: HoldGuide {
    fn initial(&self) -> Language;
    fn elapsed_ms(&self) -> u64;
    fn read(&self) -> Option<Observation>;
    fn phase(&self) -> Option<u8>;
    fn wait(&self, ms: u64) -> Wake;
    fn subscribed(&self) -> bool;
}

#[derive(Debug, Default, PartialEq, Eq)]
enum End {
    #[default]
    Interrupted,
    Deadline,
    Timing,
    Unsettled,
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
// fingerprint or glyphs are retained in a summary.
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
    accessibility: History<Match>,
    labels: History<Language>,
    icons: History<Match>,
    samples: usize,
    first: Language,
    frames: [Language; MAX_FRAMES],
    sent: usize,
    // Exclude the initial lighting frame in both latency series.
    detected_ms: [u64; MAX_FRAMES - 1],
    activity_ms: [Option<u64>; MAX_FRAMES - 1],
    subscribed: bool,
    notices: usize,
    activity_wakes: usize,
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
        self.end == End::Complete
            && self.first != Language::Unknown
            && !self.already_hardware
            && self.sent >= 3
            && self.sent % 2 == 1
            && self.frames[..self.sent]
                .iter()
                .enumerate()
                .all(|(i, &light)| {
                    light
                        == if i % 2 == 0 {
                            self.first
                        } else {
                            opposite(self.first)
                        }
                })
    }

    pub fn expected_attempts(&self) -> usize {
        3 + 4 + 1 + self.sent + 1 + if self.already_hardware { 0 } else { 3 }
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Tray | declared={:?} | icons={} | accessibility={} | labels={}",
            self.first, self.icons, self.accessibility, self.labels
        )?;
        writeln!(
            f,
            "Wake | UIA subscribed={} notice wakes={} activity wakes={} samples={}",
            self.subscribed, self.notices, self.activity_wakes, self.samples
        )?;
        let changes = self.sent.saturating_sub(1);
        writeln!(
            f,
            "Timing | first observation to ACK ms={:?} | recent activity to ACK ms={:?}",
            &self.detected_ms[..changes],
            &self.activity_ms[..changes]
        )?;
        write!(
            f,
            "Lights={:?} | frame ACKs={} | end={:?} pair={}",
            &self.frames[..self.sent],
            self.sent,
            self.end,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

fn observe<T: Transport>(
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
    let mut burst_until = start;
    let mut icons = glyph::Tracker::default();
    let mut accessibility = Pair::default();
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
        state.subscribed |= guide.subscribed();
        state.accessibility.push(accessibility.mark(obs.token));
        state.labels.push(obs.label);
        state.samples += 1;
        let stable = icons.update(now, obs.glyph, obs.activity_age);
        let pending = stable.is_none();
        if let Some(signal) = stable {
            state.icons.push(signal.mark);
            let language = match signal.mark {
                Match::First => state.first,
                Match::Second => opposite(state.first),
                Match::Other | Match::Missing => Language::Unknown,
            };
            let changed = state.frames[..state.sent].last() != Some(&language);
            if obs.finish {
                // Enter is a stop request, never an extra lighting command.
                state.end = if changed {
                    End::Unsettled
                } else {
                    End::Complete
                };
                return Ok(());
            }
            if changed {
                if state.sent == MAX_FRAMES {
                    state.end = End::FrameLimit;
                    return Ok(());
                }
                check(io)?;
                if guide.phase() != Some(1) {
                    return Ok(());
                }
                send(io, &rgb::language_frame(language), end)?;
                if state.sent > 0 {
                    let delay = io.now_ms().saturating_sub(signal.since);
                    state.detected_ms[state.sent - 1] = delay;
                    state.activity_ms[state.sent - 1] = signal
                        .activity_age
                        .filter(|&ms| ms <= 1000)
                        .map(|age| age.saturating_add(delay));
                }
                state.frames[state.sent] = language;
                state.sent += 1;
            }
        } else if obs.finish {
            state.end = End::Unsettled;
            return Ok(());
        }
        let now = io.now_ms();
        let delay = if pending || now < burst_until {
            CONFIRM_MS
        } else {
            IDLE_MS
        };
        let remaining = end.saturating_sub(now);
        if remaining == 0 {
            state.end = End::Deadline;
            return Ok(());
        }
        let wake = guide.wait(delay.min(remaining));
        state.notices += usize::from(wake.notice);
        state.activity_wakes += usize::from(wake.activity);
        if wake.notice || wake.activity {
            burst_until = io.now_ms().saturating_add(BURST_MS);
        }
    }
}

pub(crate) fn run<T: Transport>(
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

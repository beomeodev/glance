//! One focused Windows edit control, a bounded set of lighting changes and
//! a final mode read. The adapter never supplies text or individual key events.
use crate::{
    light_trial::{Failure, REQUEST_MS, check, send},
    lights::Language,
    mode::{self, Transport},
    rgb,
};

pub const WINDOW_MS: u64 = 18_000;
const MAX_FRAMES: usize = 6;
const SCAN_MS: u64 = 5_000;

/// Low word of HKL and, only on success, the IMM conversion flags.
/// A zero mode is a valid result. An unavailable mode is not.
pub fn classify(lang_id: u16, conversion: Option<u32>) -> Language {
    const IME_CMODE_NATIVE: u32 = 0x0001;
    match (lang_id, conversion) {
        (0x0412, Some(mode)) if mode & IME_CMODE_NATIVE != 0 => Language::Korean,
        (0x0412, Some(_)) => Language::English,
        (id, _) if id & 0x03ff == 0x09 => Language::English,
        _ => Language::Unknown,
    }
}

pub trait Guide {
    fn begin(&self) -> bool;
    fn cancelled(&self) -> bool;
    fn language(&self) -> Language;
    /// Wake on change or stop. The caller always reads the latest value.
    fn wait_ms(&self, ms: u64);
}

#[derive(Debug)]
pub enum Error<E> {
    Mode(mode::Error<E>),
    Open(Failure<E>),
    Display(Failure<E>),
    Close(Failure<E>),
}

impl<E> From<mode::Error<E>> for Error<E> {
    fn from(reason: mode::Error<E>) -> Self {
        Self::Mode(reason)
    }
}

#[derive(Debug, Default)]
pub struct Summary {
    frames: [Language; MAX_FRAMES],
    count: usize,
    pub stopped: bool,
    pub already_hardware: bool,
}

impl Summary {
    pub fn states(&self) -> &[Language] {
        &self.frames[..self.count]
    }

    pub fn passed(&self) -> bool {
        use Language::{English, Korean};
        !self.stopped
            && !self.already_hardware
            && matches!(
                self.states(),
                [English, Korean, English] | [Korean, English, Korean]
            )
    }

    pub fn expected_attempts(&self) -> usize {
        // Property checks, mode entry, OPEN, frames, mode read, then
        // CLOSE + hardware SET/GET only if the handle is still valid.
        3 + 4 + 1 + self.count + 1 + if self.already_hardware { 0 } else { 3 }
    }
}

fn observe<T: Transport>(io: &mut T, guide: &impl Guide) -> Result<Summary, Failure<T::Error>> {
    let mut result = Summary::default();
    let start = io.now_ms();
    let end = start.saturating_add(WINDOW_MS);
    let mut next_scan = start;
    if !guide.begin() {
        result.stopped = true;
        return Ok(result);
    }
    loop {
        if guide.cancelled() {
            result.stopped = true;
            break;
        }
        let now = io.now_ms();
        let last = result.states().last().copied();
        if now < next_scan && now < end && last == Some(guide.language()) {
            // Bound Ctrl+C latency even when there is no further UI notification.
            guide.wait_ms((end.min(next_scan) - now).min(500));
            continue;
        }
        check(io)?;
        next_scan = io.now_ms().saturating_add(SCAN_MS);
        // Recheck after a potentially slow controller scan. Do not replay
        // queued transitions after focus loss, suspend or a stalled UI.
        let language = guide.language();
        let now = io.now_ms();
        if guide.cancelled() {
            result.stopped = true;
            break;
        }
        if now >= end {
            if now - end >= REQUEST_MS {
                return Err(Failure::Timeout);
            }
            result.stopped = last != Some(language);
            break;
        }
        if last != Some(language) {
            if result.count == MAX_FRAMES {
                result.stopped = true;
                break;
            }
            send(io, &rgb::language_frame(language), end)?;
            result.frames[result.count] = language;
            result.count += 1;
        }
    }
    Ok(result)
}

pub fn run<T: Transport>(io: &mut T, guide: &impl Guide) -> Result<Summary, Error<T::Error>> {
    let (observed, already_hardware) = mode::with_idle_readback(
        io,
        || guide.cancelled(),
        |io| {
            check(io).map_err(Error::Open)?;
            if guide.cancelled() {
                return Err(Error::Open(Failure::Cancelled));
            }
            let deadline = io.now_ms().saturating_add(REQUEST_MS);
            send(io, &rgb::open(), deadline).map_err(Error::Open)
        },
        |io, _, _| mode::IdleRead::Terminal(observe(io, guide)),
        |io| {
            let deadline = io.now_ms().saturating_add(REQUEST_MS);
            send(io, &rgb::close(), deadline).map_err(Error::Close)
        },
    )?;
    let mut summary = observed.map_err(Error::Display)?;
    summary.already_hardware = already_hardware;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn korean_requires_a_successful_conversion_query() {
        assert_eq!(classify(0x0412, None), Language::Unknown);
        for extra in [0, 8, 0x0100] {
            assert_eq!(classify(0x0412, Some(extra)), Language::English);
            assert_eq!(classify(0x0412, Some(1 | extra)), Language::Korean);
        }
    }

    #[test]
    fn only_english_layouts_can_be_classified_without_conversion_flags() {
        for lang_id in [0x0409, 0x0809, 0x0c09] {
            assert_eq!(classify(lang_id, None), Language::English);
        }
        for lang_id in [0, 0x0404, 0x0411, 0xffff] {
            for mode in [None, Some(0), Some(1)] {
                assert_eq!(classify(lang_id, mode), Language::Unknown);
            }
        }
    }
}

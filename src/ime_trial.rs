//! One focused Windows edit control, a bounded set of lighting changes and
//! a final mode read. The adapter never supplies text or individual key events.
mod indicator;
use crate::{
    light_trial::{Failure, REQUEST_MS, check, send},
    lights::Language,
    mode::{self, Transport},
    rgb,
};
pub use indicator::{Comparison, Indicator};
use indicator::{Mark, ReturnState};

pub const WINDOW_MS: u64 = 18_000;
const MAX_FRAMES: usize = 6;
const SCAN_MS: u64 = 5_000;

/// Only mode flags and a layout category leave the guide.
/// Treat a retained native conversion setting on close as a separate case.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sample {
    EnglishLayout,
    OpenAlpha,
    OpenNative,
    ClosedAlpha,
    ClosedNative,
    OpenOnly,
    ClosedOnly,
    NativeOnly,
    AlphaOnly,
    UnsupportedLayout,
    #[default]
    Unavailable,
}

impl Sample {
    /// Read both properties on one context. If open status changed in
    /// between, give the transition one fresh, bounded observation.
    pub fn korean(mut open: impl FnMut() -> bool, mut mode: impl FnMut() -> Option<u32>) -> Self {
        for _ in 0..2 {
            let before = open();
            let conversion = mode();
            if before == open() {
                return Self::read(0x0412, Some(before), conversion);
            }
        }
        Self::Unavailable
    }

    /// lang_id is the low word of HKL. None means a failed or missing
    /// observation. In particular, conversion zero is a valid reading.
    pub fn read(lang_id: u16, open: Option<bool>, conversion: Option<u32>) -> Self {
        const IME_CMODE_NATIVE: u32 = 1;
        match lang_id {
            0x0412 => match (open, conversion.map(|mode| mode & IME_CMODE_NATIVE != 0)) {
                (Some(true), Some(true)) => Self::OpenNative,
                (Some(true), Some(false)) => Self::OpenAlpha,
                (Some(false), Some(true)) => Self::ClosedNative,
                (Some(false), Some(false)) => Self::ClosedAlpha,
                _ => Self::Unavailable,
            },
            id if id & 0x03ff == 0x09 => Self::EnglishLayout,
            0 => Self::Unavailable,
            _ => Self::UnsupportedLayout,
        }
    }

    /// TSF compartments can be empty independently. Preserve partial
    /// evidence for diagnosis without manufacturing the other flag.
    pub fn tsf(open: Option<bool>, conversion: Option<u32>) -> Self {
        match (open, conversion) {
            (Some(true), None) => Self::OpenOnly,
            (Some(false), None) => Self::ClosedOnly,
            (None, Some(flags)) if flags & 1 != 0 => Self::NativeOnly,
            (None, Some(_)) => Self::AlphaOnly,
            _ => Self::read(0x0412, open, conversion),
        }
    }

    pub fn language(self) -> Language {
        match self {
            Self::OpenNative => Language::Korean,
            Self::EnglishLayout | Self::ClosedAlpha | Self::ClosedNative | Self::OpenAlpha => {
                Language::English
            }
            Self::Unavailable
            | Self::UnsupportedLayout
            | Self::OpenOnly
            | Self::ClosedOnly
            | Self::NativeOnly
            | Self::AlphaOnly => Language::Unknown,
        }
    }
}

/// These are completed observations, not key counts. Keep the evidence for
/// the initial state and for changes even when two states share one color.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct History<T> {
    changes: [T; 12],
    used: usize,
    truncated: bool,
}

impl<T: PartialEq> History<T> {
    pub(crate) fn push(&mut self, sample: T) {
        if self.changes[..self.used].last() == Some(&sample) {
            return;
        }
        if self.used == self.changes.len() {
            self.truncated = true;
            return;
        }
        self.changes[self.used] = sample;
        self.used += 1;
    }
}

impl<T: std::fmt::Debug> std::fmt::Display for History<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:?}{}",
            &self.changes[..self.used],
            if self.truncated { " (truncated)" } else { "" }
        )
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Trace {
    imm: History<Sample>,
    tsf: History<Sample>,
    markers: History<Mark>,
    labels: History<Language>,
    paired: bool,
    return_state: ReturnState,
    tsf_engaged: bool,
    open_notices: u32,
    conversion_notices: u32,
    timers: u32,
}

#[derive(Clone, Copy)]
pub enum Refresh {
    InitialOrLayout,
    Open,
    Conversion,
    Timer,
}

impl Trace {
    /// The marker comparison stays on the UI thread. Only categorical
    /// observations enter the trace shared with the command thread.
    pub fn observe(
        &mut self,
        comparison: &mut Comparison,
        imm: Sample,
        tsf: Sample,
        cause: Refresh,
        input: Option<Indicator>,
        ms: u64,
    ) -> Language {
        let language = self.record(imm, tsf, cause);
        comparison.flags(imm, tsf);
        if let Some(input) = input {
            let (mark, label) = comparison.sample(input, language, ms);
            self.markers.push(mark);
            self.labels.push(label);
            self.paired = comparison.engaged();
        }
        self.return_state = comparison.return_state();
        comparison.language(language)
    }

    /// Prefer complete observations from the TSF-aware control. Keep that
    /// source once available so a missing value cannot revive stale IMM.
    pub fn record(&mut self, imm: Sample, tsf: Sample, cause: Refresh) -> Language {
        match cause {
            Refresh::Open => self.open_notices = self.open_notices.saturating_add(1),
            Refresh::Conversion => {
                self.conversion_notices = self.conversion_notices.saturating_add(1)
            }
            Refresh::Timer => self.timers = self.timers.saturating_add(1),
            Refresh::InitialOrLayout => {}
        }
        self.imm.push(imm);
        self.tsf.push(tsf);
        if matches!(imm, Sample::EnglishLayout | Sample::UnsupportedLayout) {
            return imm.language();
        }
        self.tsf_engaged |= tsf.language() != Language::Unknown;
        if self.tsf_engaged {
            tsf.language()
        } else {
            imm.language()
        }
    }
}

impl std::fmt::Display for Trace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "IMM samples={} | open notices={} conversion notices={} timer={}\nTSF samples={} | engaged={}",
            self.imm,
            self.open_notices,
            self.conversion_notices,
            self.timers,
            self.tsf,
            self.tsf_engaged
        )?;
        if self.markers.used != 0 {
            write!(
                f,
                "\nIndicator samples={} | labels={} | paired={} | return={:?}",
                self.markers, self.labels, self.paired, self.return_state
            )?;
        }
        Ok(())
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

    /// The guided A-return trial specifically starts and ends in English.
    pub fn returned_to_english(&self) -> bool {
        self.passed() && self.states().first() == Some(&Language::English)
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
    fn two_incomplete_sources_do_not_form_one_complete_observation() {
        for (open, flags, expected) in [
            (Some(true), None, Sample::OpenOnly),
            (Some(false), None, Sample::ClosedOnly),
            (None, Some(9), Sample::NativeOnly),
            (None, Some(0), Sample::AlphaOnly),
            (None, None, Sample::Unavailable),
        ] {
            let tsf = Sample::tsf(open, flags);
            assert_eq!(tsf, expected);
            assert_eq!(tsf.language(), Language::Unknown);
            let mut trace = Trace::default();
            assert_eq!(
                trace.record(Sample::Unavailable, tsf, Refresh::Timer),
                Language::Unknown
            );
            assert!(!trace.tsf_engaged);
        }
    }

    #[test]
    fn missing_tsf_after_a_valid_read_does_not_resurrect_stale_imm() {
        let mut trace = Trace::default();
        for (imm, tsf, expected) in [
            (Sample::ClosedAlpha, Sample::Unavailable, Language::English),
            (Sample::OpenNative, Sample::OpenNative, Language::Korean),
            (Sample::OpenNative, Sample::ClosedNative, Language::English),
            (Sample::OpenNative, Sample::ClosedOnly, Language::Unknown),
            (Sample::OpenNative, Sample::Unavailable, Language::Unknown),
            (Sample::EnglishLayout, Sample::OpenNative, Language::English),
            (
                Sample::UnsupportedLayout,
                Sample::OpenNative,
                Language::Unknown,
            ),
            (Sample::Unavailable, Sample::OpenNative, Language::Korean),
        ] {
            assert_eq!(trace.record(imm, tsf, Refresh::Timer), expected);
        }
    }

    #[test]
    fn trace_keeps_flag_changes_even_when_the_color_is_unchanged() {
        let mut trace = Trace::default();
        trace.record(
            Sample::ClosedAlpha,
            Sample::Unavailable,
            Refresh::InitialOrLayout,
        );
        trace.record(Sample::OpenNative, Sample::Unavailable, Refresh::Conversion);
        trace.record(Sample::OpenNative, Sample::Unavailable, Refresh::Timer);
        trace.record(Sample::ClosedNative, Sample::Unavailable, Refresh::Open);
        trace.record(Sample::ClosedAlpha, Sample::Unavailable, Refresh::Timer);
        assert_eq!(
            trace.to_string(),
            "IMM samples=[ClosedAlpha, OpenNative, ClosedNative, ClosedAlpha] | open notices=1 conversion notices=1 timer=2\nTSF samples=[Unavailable] | engaged=false"
        );
    }

    #[test]
    fn trace_remains_bounded_and_marks_overflow() {
        let mut trace = Trace::default();
        for _ in 0..100 {
            trace.record(Sample::OpenAlpha, Sample::Unavailable, Refresh::Timer);
            trace.record(Sample::OpenNative, Sample::Unavailable, Refresh::Timer);
        }
        assert_eq!(trace.imm.used, 12);
        assert!(trace.to_string().contains("(truncated)"));
        assert_eq!(trace.timers, 200);
    }

    #[test]
    fn a_change_during_the_read_gets_only_one_fresh_pair() {
        let mut open = [false, true, true, true].into_iter();
        let mut flags = [0, 1].into_iter();
        assert_eq!(
            Sample::korean(|| open.next().unwrap(), || flags.next()),
            Sample::OpenNative
        );
        let mut unstable = [true, false, false, true].into_iter();
        assert_eq!(
            Sample::korean(|| unstable.next().unwrap(), || Some(1)),
            Sample::Unavailable
        );
    }

    #[test]
    fn closed_ime_cannot_retain_a_blue_frame_even_with_native_set() {
        for extra in [0, 8, 0x0100] {
            for (open, native, sample, language) in [
                (true, 1, Sample::OpenNative, Language::Korean),
                (true, 0, Sample::OpenAlpha, Language::English),
                (false, 1, Sample::ClosedNative, Language::English),
                (false, 0, Sample::ClosedAlpha, Language::English),
            ] {
                let actual = Sample::read(0x0412, Some(open), Some(native | extra));
                assert_eq!(actual, sample);
                assert_eq!(actual.language(), language);
            }
        }
    }

    #[test]
    fn korean_requires_valid_open_and_conversion_observations() {
        for open in [None, Some(true), Some(false)] {
            for mode in [None, Some(0), Some(1)] {
                if open.is_none() || mode.is_none() {
                    let state = Sample::read(0x0412, open, mode);
                    assert_eq!(state, Sample::Unavailable);
                    assert_eq!(state.language(), Language::Unknown);
                }
            }
        }
    }

    #[test]
    fn only_english_layouts_can_be_classified_without_conversion_flags() {
        for lang_id in [0x0409, 0x0809, 0x0c09] {
            assert_eq!(
                Sample::read(lang_id, None, None).language(),
                Language::English
            );
        }
        for lang_id in [0, 0x0404, 0x0411, 0xffff] {
            for mode in [None, Some(0), Some(1)] {
                assert_eq!(
                    Sample::read(lang_id, Some(true), mode).language(),
                    Language::Unknown
                );
            }
        }
    }
}

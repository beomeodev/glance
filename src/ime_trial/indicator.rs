//! A comparison limited to one focused IME trial. No icon or identifier
//! survives the field, and no elapsed time or key count implies a language.
use super::Sample;
use crate::lights::Language;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Token {
    icon: Option<u64>,
    label: Language,
}

#[derive(Clone, Copy)]
pub struct Indicator {
    marker: Mark,
    token: Option<Token>,
}

impl Indicator {
    pub fn missing() -> Self {
        Self {
            marker: Mark::Missing,
            token: None,
        }
    }

    pub fn item() -> Self {
        Self {
            marker: Mark::NoButton,
            token: None,
        }
    }

    /// Only accept an exact single mode glyph. Never keep a provider's
    /// arbitrary caption or use a substring of a menu or profile name.
    pub fn button(text: &[u16], icon: Option<u64>) -> Self {
        let label = match text {
            [0x41] => Language::English,           // A
            [0xd55c | 0xac00] => Language::Korean, // 한, 가
            _ => Language::Unknown,
        };
        let token = (icon.is_some() || label != Language::Unknown).then_some(Token { icon, label });
        Self {
            marker: Mark::NoSignal,
            token,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mark {
    #[default]
    Missing,
    NoButton,
    NoSignal,
    First,
    Second,
    Third,
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ReturnState {
    #[default]
    Off,
    Initial,
    Switching,
    Native,
    Checking,
    Assumed,
    Rejected,
}

/// Only for the opted-in two-mode trial. The initial and post-activation
/// English icons differed on one machine. Never export either fingerprint.
#[derive(Default)]
struct ReturnProbe {
    state: ReturnState,
    third: Option<Token>,
    previous_ms: u64,
    repeats: u8,
}

impl ReturnProbe {
    fn reject(&mut self) {
        if self.state != ReturnState::Off {
            self.state = ReturnState::Rejected;
        }
    }

    fn observe(&mut self, token: Token, ms: u64) -> (Mark, Language) {
        use ReturnState::*;
        if !matches!(self.state, Native | Checking)
            || token.icon.is_none()
            || token.label != Language::Unknown
            || self.third.is_some_and(|third| third != token)
        {
            self.reject();
            return (Mark::Other, Language::Unknown);
        }
        if self.state == Native {
            self.third = Some(token);
            self.previous_ms = ms;
            self.state = Checking;
        } else if self.state == Checking {
            // Require two further readings of this exact icon, separated
            // by at least 200 ms each. A long sampling gap breaks the run.
            match ms.saturating_sub(self.previous_ms) {
                0..200 => {}
                200..=750 => {
                    self.previous_ms = ms;
                    self.repeats += 1;
                    if self.repeats == 2 {
                        self.state = Assumed;
                    }
                }
                _ => self.reject(),
            }
        }
        let language = match self.state {
            Checking => Language::Korean,
            Assumed => Language::English,
            _ => Language::Unknown,
        };
        (Mark::Third, language)
    }
}

/// Pair the first two distinct observations. Require each to coincide
/// with a different known language twice, at least 120 ms apart, before
/// allowing a recognisable return to override a stuck conversion flag.
#[derive(Default)]
pub struct Comparison {
    tokens: [Option<Token>; 2],
    meanings: [Language; 2],
    candidate: Option<(usize, Language, u64)>,
    current: Language,
    probe: ReturnProbe,
}

impl Comparison {
    /// Only after confirming the two-mode Nalgaeset test in the guide.
    pub fn nalgaeset_trial() -> Self {
        let mut comparison = Self::default();
        comparison.probe.state = ReturnState::Initial;
        comparison
    }

    pub(super) fn return_state(&self) -> ReturnState {
        self.probe.state
    }

    /// Check every refresh, including those between icon reads. Do not
    /// infer a change from the number or timing of mode notifications.
    pub(super) fn flags(&mut self, imm: Sample, tsf: Sample) {
        use ReturnState::*;
        match (self.probe.state, imm, tsf) {
            (Off | Rejected, ..) | (Initial, Sample::ClosedAlpha, Sample::Unavailable) => {}
            // IMM and TSF need not update on the same notification. Both
            // must settle on OpenNative before admitting a third icon.
            (Initial | Switching, Sample::OpenNative, Sample::OpenNative)
                if self.meanings[0] == Language::English =>
            {
                self.probe.state = Native;
            }
            (Initial | Switching, Sample::ClosedAlpha, Sample::OpenNative)
            | (Initial | Switching, Sample::OpenNative, Sample::Unavailable)
                if self.meanings[0] == Language::English =>
            {
                self.probe.state = Switching;
            }
            (Native | Checking | Assumed, Sample::OpenNative, Sample::OpenNative) => {}
            _ => {
                if matches!(self.probe.state, Checking | Assumed) {
                    self.current = Language::Unknown;
                }
                self.probe.reject();
            }
        }
    }

    pub(super) fn engaged(&self) -> bool {
        !self.meanings.contains(&Language::Unknown)
    }

    pub(super) fn language(&self, fallback: Language) -> Language {
        if self.engaged() {
            self.current
        } else {
            fallback
        }
    }

    pub(super) fn sample(&mut self, input: Indicator, mode: Language, ms: u64) -> (Mark, Language) {
        let Some(token) = input.token else {
            self.probe.reject();
            self.candidate = None;
            self.current = Language::Unknown;
            return (input.marker, Language::Unknown);
        };
        let Some(index) = self
            .tokens
            .iter()
            .position(|t| *t == Some(token) || t.is_none())
        else {
            if self.probe.state == ReturnState::Assumed && self.probe.third == Some(token) {
                self.recognise(2, Language::English, ms);
                return (Mark::Third, token.label);
            }
            self.candidate = None;
            if !self.engaged()
                || (self.probe.state == ReturnState::Native && self.current != Language::Korean)
            {
                self.probe.reject();
            }
            let (mark, language) = self.probe.observe(token, ms);
            self.current = language;
            return (mark, token.label);
        };
        if self.probe.state == ReturnState::Checking
            || token.label != Language::Unknown
            || token.icon.is_none()
        {
            self.probe.reject();
        }
        self.tokens[index] = Some(token);
        let mark = [Mark::First, Mark::Second][index];
        if self.engaged() {
            self.recognise(index, self.meanings[index], ms);
            return (mark, token.label);
        }
        if self.meanings[index] == Language::Unknown
            && mode != Language::Unknown
            && (token.label == Language::Unknown || token.label == mode)
            && self.meanings[1 - index] != mode
        {
            if self.stable(index, mode, ms) {
                self.meanings[index] = mode;
            }
        } else {
            self.candidate = None;
        }
        self.current = self.meanings[index];
        (mark, token.label)
    }

    fn recognise(&mut self, index: usize, observed: Language, ms: u64) {
        if self.current == observed {
            self.candidate = None;
        } else if self.stable(index, observed, ms) {
            self.current = observed;
        }
    }

    fn stable(&mut self, index: usize, language: Language, ms: u64) -> bool {
        if let Some((i, previous, start)) = self.candidate
            && i == index
            && previous == language
        {
            if ms.saturating_sub(start) < 120 {
                return false;
            }
            self.candidate = None;
            return true;
        }
        self.candidate = Some((index, language, ms));
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Language::{English, Korean, Unknown};

    fn icon(id: u64) -> Indicator {
        Indicator::button(&[], Some(id))
    }

    fn pair() -> Comparison {
        let mut probe = Comparison::default();
        for (id, language, at) in [(1, English, 0), (2, Korean, 2_000)] {
            probe.sample(icon(id), language, at);
            probe.sample(icon(id), language, at + 250);
        }
        assert!(probe.engaged());
        probe
    }

    fn trial_pair() -> Comparison {
        let mut probe = Comparison::nalgaeset_trial();
        for at in [0, 250] {
            probe.flags(Sample::ClosedAlpha, Sample::Unavailable);
            probe.sample(icon(1), English, at);
        }
        for at in [2000, 2250] {
            probe.flags(Sample::OpenNative, Sample::OpenNative);
            probe.sample(icon(2), Korean, at);
        }
        assert_eq!(probe.return_state(), ReturnState::Native);
        assert!(probe.engaged());
        probe
    }

    #[test]
    fn return_requires_two_spaced_repeats_then_recognises_only_the_same_icon() {
        let mut probe = trial_pair();
        for ms in [7000, 7010, 7090, 7200, 7399] {
            probe.sample(icon(3), Korean, ms);
            assert_eq!(probe.language(Korean), Korean);
        }
        for (id, ms, expected) in [
            (3, 7400, English),
            (2, 7800, English),
            (2, 8050, Korean),
            (3, 8500, Korean),
            (3, 8750, English),
            (4, 9000, Unknown),
            (3, 9250, Unknown),
            (3, 9500, Unknown),
        ] {
            probe.sample(icon(id), Korean, ms);
            assert_eq!(probe.language(Korean), expected);
        }
        assert_eq!(probe.return_state(), ReturnState::Rejected);
    }

    #[test]
    fn a_gap_interruption_or_label_cannot_complete_the_third_icon() {
        for (input, at) in [
            (icon(3), 7751),
            (icon(2), 7250),
            (icon(4), 7250),
            (Indicator::missing(), 7250),
            (Indicator::item(), 7250),
            (Indicator::button(&[], None), 7250),
            (Indicator::button(&[0xd55c], Some(3)), 7250),
        ] {
            let mut probe = trial_pair();
            probe.sample(icon(3), Korean, 7000);
            probe.sample(input, Korean, at);
            assert_eq!(probe.return_state(), ReturnState::Rejected);
            for ms in [8000, 8250, 8500] {
                probe.sample(icon(3), Korean, ms);
                assert_eq!(probe.language(Korean), Unknown);
            }
        }
    }

    #[test]
    fn loss_of_one_source_between_reads_invalidates_the_return() {
        for end in [7000, 7500] {
            let mut probe = trial_pair();
            for ms in (7000..=end).step_by(250) {
                probe.sample(icon(3), Korean, ms);
            }
            probe.flags(Sample::OpenNative, Sample::Unavailable);
            assert_eq!(probe.language(Korean), Unknown);
            probe.flags(Sample::OpenNative, Sample::OpenNative);
            probe.sample(icon(3), Korean, 7750);
            assert_eq!(probe.language(Korean), Unknown);
        }
    }

    #[test]
    fn staggered_flags_must_converge_and_a_known_return_needs_no_assumption() {
        use Sample::{ClosedAlpha, OpenNative, Unavailable};
        for (imm, tsf) in [(ClosedAlpha, OpenNative), (OpenNative, Unavailable)] {
            let mut probe = Comparison::nalgaeset_trial();
            for ms in [0, 250] {
                probe.flags(ClosedAlpha, Unavailable);
                probe.sample(icon(1), English, ms);
            }
            probe.flags(imm, tsf);
            assert_eq!(probe.return_state(), ReturnState::Switching);
            for (ms, id) in [(2000, 2), (2250, 2), (7000, 1), (7250, 1)] {
                probe.flags(OpenNative, OpenNative);
                probe.sample(icon(id), Korean, ms);
            }
            assert_eq!(probe.language(Korean), English);
            assert_ne!(probe.return_state(), ReturnState::Assumed);
        }
    }

    #[test]
    fn an_english_start_and_both_native_sources_are_required() {
        use Sample::{ClosedAlpha, OpenNative, Unavailable};
        for (imm, tsf, first, second) in [
            (ClosedAlpha, ClosedAlpha, English, Korean),
            (OpenNative, OpenNative, Korean, English),
            (ClosedAlpha, Unavailable, English, Korean),
        ] {
            let mut probe = Comparison::nalgaeset_trial();
            for at in [0, 250] {
                probe.flags(imm, tsf);
                probe.sample(icon(1), first, at);
            }
            for at in [2000, 2250] {
                if second == Korean {
                    probe.flags(OpenNative, Unavailable);
                } else {
                    probe.flags(ClosedAlpha, ClosedAlpha);
                }
                probe.sample(icon(2), second, at);
            }
            assert!(probe.engaged());
            for at in [7000, 7250, 7500] {
                probe.sample(icon(3), second, at);
                assert_eq!(probe.language(second), Unknown);
            }
        }
    }

    #[test]
    fn single_or_short_glitch_cannot_override_the_input_mode() {
        let mut probe = pair();
        for (id, at) in [(1, 5000), (1, 5010), (2, 5300), (1, 5600)] {
            probe.sample(icon(id), Korean, at);
            assert_eq!(probe.language(Korean), Korean);
        }
        probe.sample(icon(1), Korean, 5850);
        assert_eq!(probe.language(Korean), English);
    }

    #[test]
    fn unrelated_missing_or_third_mark_is_unknown_after_pairing() {
        for indicator in [
            Indicator::missing(),
            Indicator::item(),
            Indicator::button(&[], None),
            icon(3),
        ] {
            let mut probe = pair();
            probe.sample(indicator, Korean, 5_000);
            assert_eq!(probe.language(Korean), Unknown);
        }
    }

    #[test]
    fn a_constant_marker_or_only_one_language_cannot_calibrate() {
        for (id, mode) in [(1, Korean), (2, English), (2, Unknown)] {
            let mut probe = Comparison::default();
            for ms in [0, 250] {
                probe.sample(icon(1), English, ms);
            }
            for ms in [500, 750] {
                probe.sample(icon(id), mode, ms);
            }
            assert!(!probe.engaged());
            assert_eq!(probe.language(mode), mode);
        }
    }

    #[test]
    fn exact_glyphs_can_pair_but_conflicting_or_ambiguous_labels_cannot() {
        for (glyph, pairs) in [
            ("한", true),
            ("가", true),
            ("한/A", false),
            ("A", false),
            ("", false),
        ] {
            let mut probe = Comparison::default();
            let label = |s: &str| Indicator::button(&s.encode_utf16().collect::<Vec<_>>(), None);
            for ms in [0, 250] {
                probe.sample(label("A"), English, ms);
            }
            for ms in [1_000, 1_250] {
                probe.sample(label(glyph), Korean, ms);
            }
            assert_eq!(probe.engaged(), pairs);
        }
        let mut probe = Comparison::default();
        for ms in [0, 250] {
            probe.sample(Indicator::button(&[0xd55c], Some(1)), English, ms);
        }
        for ms in [500, 750] {
            probe.sample(icon(2), Korean, ms);
        }
        assert!(!probe.engaged());
    }
}

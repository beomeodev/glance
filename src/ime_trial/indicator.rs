//! A comparison limited to one focused IME trial. No icon or identifier
//! survives the field, and no elapsed time or key count implies a language.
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
    Other,
}

/// Keep only the first two distinct observations. Require each to coincide
/// with a different known language twice, at least 120 ms apart, before
/// allowing a recognisable return to override a stuck conversion flag.
#[derive(Default)]
pub struct Comparison {
    tokens: [Option<Token>; 2],
    meanings: [Language; 2],
    candidate: Option<(usize, Language, u64)>,
    current: Language,
}

impl Comparison {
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
            self.candidate = None;
            self.current = Language::Unknown;
            return (input.marker, Language::Unknown);
        };
        let Some(index) = self
            .tokens
            .iter()
            .position(|t| *t == Some(token) || t.is_none())
        else {
            self.candidate = None;
            self.current = Language::Unknown;
            return (Mark::Other, token.label);
        };
        self.tokens[index] = Some(token);
        let mark = [Mark::First, Mark::Second][index];
        if self.engaged() {
            let observed = self.meanings[index];
            if self.current == observed {
                self.candidate = None;
            } else if self.stable(index, observed, ms) {
                self.current = observed;
            }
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

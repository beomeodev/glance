//! Two templates for one explicit, short, two-mode trial. Never persisted.
use super::Match;

#[derive(Clone, Copy)]
pub(crate) struct Glyph([u64; 4]);

impl Glyph {
    pub(crate) fn from_luma(pixels: [u8; 256]) -> Option<Self> {
        // Minimum contrast and minority foreground area exclude flat fills,
        // low contrast hover effects and nearly uniform handles.
        let mut sorted = pixels;
        sorted.sort_unstable();
        let bg = sorted[128];
        let peak = bg.abs_diff(sorted[3]).max(bg.abs_diff(sorted[252]));
        if peak < 44 {
            return None;
        }
        let mut mask = [0u64; 4];
        for (i, intensity) in pixels.iter().enumerate() {
            if intensity.abs_diff(bg) >= peak / 2 {
                mask[i / 64] |= 1 << (i % 64);
            }
        }
        let area: u32 = mask.iter().map(|v| v.count_ones()).sum();
        (6..=128).contains(&area).then_some(Self(mask))
    }

    fn distance(self, other: Self) -> (u32, u32) {
        self.0
            .into_iter()
            .zip(other.0)
            .fold((0, 0), |(delta, union), (a, b)| {
                (delta + (a ^ b).count_ones(), union + (a | b).count_ones())
            })
    }

    fn same(self, other: Self) -> bool {
        let (delta, union) = self.distance(other);
        delta <= (union / 10).max(2)
    }

    fn distinct(self, other: Self) -> bool {
        let (delta, union) = self.distance(other);
        delta >= (union / 3).max(10)
    }
}

#[derive(Default)]
pub(super) struct Tracker {
    first: Option<Glyph>,
    second: Option<Glyph>,
    pending: Option<Glyph>,
    repeats: u8,
}

impl Tracker {
    pub(super) fn reset_pending(&mut self) {
        self.pending = None;
        self.repeats = 0;
    }

    pub(super) fn update(&mut self, phase: u8, sample: Option<Glyph>) -> Option<Match> {
        if !match (self.pending, sample) {
            (Some(a), Some(b)) => a.same(b),
            (None, None) => true,
            _ => false,
        } {
            self.pending = sample;
            self.repeats = 0;
        }
        self.repeats = self.repeats.saturating_add(1);
        if self.repeats < 3 {
            return None;
        }
        let Some(current) = sample else {
            return Some(Match::Missing);
        };
        // Register the user-labelled starting shape only in the first
        // dwell. Learn at most one clearly distinct shape during the first
        // switch. Freeze both for the return and the independent second lap.
        if phase == 1 && self.first.is_none() {
            self.first = Some(current);
        }
        let Some(first) = self.first else {
            return Some(Match::Other);
        };
        if first.same(current) {
            return Some(Match::First);
        }
        if phase == 2 && self.second.is_none() && first.distinct(current) {
            self.second = Some(current);
        }
        if self.second.is_some_and(|second| second.same(current)) {
            Some(Match::Second)
        } else {
            Some(Match::Other)
        }
    }
}

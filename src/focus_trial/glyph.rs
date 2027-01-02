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

    pub(crate) fn same(self, other: Self) -> bool {
        let (delta, union) = self.distance(other);
        delta <= (union / 10).max(2)
    }

    pub(crate) fn distinct(self, other: Self) -> bool {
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
    since: u64,
    activity_age: Option<u64>,
}

pub(super) struct Stable {
    pub mark: Match,
    pub since: u64,
    pub activity_age: Option<u64>,
}

impl Tracker {
    // The same approximate shape may straddle a matching threshold.
    // Confirm a consistent classification as well as a consistent shape.
    fn classify(&self, sample: Option<Glyph>) -> (Match, bool) {
        let Some(glyph) = sample else {
            return (Match::Missing, false);
        };
        let Some(first) = self.first else {
            return (Match::First, false);
        };
        if first.same(glyph) {
            return (Match::First, true);
        }
        match self.second {
            Some(second) if second.same(glyph) => (Match::Second, true),
            None if first.distinct(glyph) => (Match::Second, false),
            _ => (Match::Other, false),
        }
    }

    // Count independent frames. Even repeated wakeups in one millisecond
    // cannot remove the minimum observation span.
    pub(super) fn update(
        &mut self,
        now: u64,
        sample: Option<Glyph>,
        age: Option<u64>,
    ) -> Option<Stable> {
        let same = match (self.pending, sample) {
            (Some(a), Some(b)) => a.same(b),
            (None, None) => true,
            _ => false,
        };
        let (mark, known) = self.classify(sample);
        if self.repeats == 0 || !same || self.classify(self.pending).0 != mark {
            self.pending = sample;
            self.repeats = 0;
            self.since = now;
            self.activity_age = age;
        }
        self.repeats = self.repeats.saturating_add(1);
        // Known templates take two observations. Give new or ambiguous
        // glyphs one extra observation before learning or showing unknown.
        let (minimum, span) = if known { (2, 16) } else { (3, 36) };
        if self.repeats < minimum || now.saturating_sub(self.since) < span {
            return None;
        }
        if !known {
            match mark {
                Match::First => self.first = sample,
                Match::Second => self.second = sample,
                _ => {}
            }
            self.pending = sample;
        }
        Some(Stable {
            mark,
            since: self.since,
            activity_age: self.activity_age,
        })
    }
}

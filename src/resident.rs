//! Resident policy. Keep deadlines for individual transfers, independent of
//! tray lifetime. No key contents or device paths are needed by this module.
use std::time::{Duration, Instant};

// Shared HID and editor workers take an absolute Instant. A far horizon
// keeps their cancellation and cleanup paths identical to the diagnostics.
// Native DWORD waits are chunked, never truncated to the low 32 bits.
#[cfg(windows)]
pub(crate) const LIFETIME: Duration = Duration::from_secs(100 * 365 * 86400);

pub(crate) struct ReportBudget {
    reset: Option<Instant>,
    count: usize,
    limit: usize,
}

impl ReportBudget {
    pub(crate) fn new(resident: bool, limit: usize) -> Self {
        Self {
            reset: resident.then(|| Instant::now() + Duration::from_secs(60)),
            count: 0,
            limit,
        }
    }
    pub(crate) fn accept(&mut self, now: Instant) -> bool {
        if self.reset.is_some_and(|reset| now >= reset) {
            self.reset = Some(now + Duration::from_secs(60));
            self.count = 0;
        }
        if self.count >= self.limit {
            return false;
        }
        self.count += 1;
        true
    }
    pub(crate) fn exhausted(&self) -> bool {
        self.reset.is_none() && self.count == self.limit
    }
}

// A checkpoint every 24s used to consume two values of an eight-bit counter.
// Retired epochs can never become active again, including after a long idle.
pub(crate) const CLOSED: u64 = u64::MAX;
pub(crate) fn transition(old: u64, active: bool) -> Option<u64> {
    (old != CLOSED && (old % 2 == 1) != active).then(|| old + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passive_diagnostics_stop_at_limit_but_resident_replenishes_without_allowing_floods() {
        let mut short = ReportBudget::new(false, 4096);
        let mut long = ReportBudget::new(true, 4096);
        let start = Instant::now();
        for _ in 0..4096 {
            assert!(short.accept(start));
            assert!(long.accept(start));
        }
        assert!(short.exhausted());
        assert!(!long.exhausted());
        assert!(!long.accept(start + Duration::from_secs(59)));
        assert!(!short.accept(start + Duration::from_secs(60)));
        for minute in 1..=8 * 60 {
            let now = start + Duration::from_secs(minute * 60);
            for _ in 0..100 {
                assert!(long.accept(now));
            }
        }
    }
    #[test]
    fn eight_hours_of_checkpoints_preserve_distinct_live_input_epochs() {
        let mut epoch = transition(0, true).unwrap();
        for _ in 0..8 * 3600 / 24 {
            let paused = transition(epoch, false).unwrap();
            assert!(transition(paused, false).is_none());
            let next = transition(paused, true).unwrap();
            assert!(next > epoch && next != CLOSED);
            epoch = next;
        }
        assert_eq!(epoch, 2401);
        assert_eq!(transition(CLOSED, true), None);
        assert_eq!(transition(CLOSED, false), None);
    }
}

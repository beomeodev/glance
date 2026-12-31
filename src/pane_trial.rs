//! A focused accessibility element may distinguish tabs. This does not
//! identify a remote shell and never authorizes an input or copy action.
use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum End {
    #[default]
    Incomplete,
    Complete,
    Cancel,
    Deadline,
    FocusChanged,
    ProbeTimeout,
    ProbeStopped,
}

/// Opaque window, process and focus generation. Do not log any of these.
type Target = (usize, u32, u64);

#[derive(Default)]
pub(crate) struct Trial {
    window: Option<(usize, u32)>,
    pending: Option<(Target, u64)>,
    pub(crate) report: Report,
}

impl Trial {
    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn begin(&mut self, target: Option<Target>, now: u64) -> Option<(usize, u32)> {
        self.check_time(now);
        if self.busy() || self.report.end != End::Incomplete {
            return None;
        }
        let Some(stamp @ (root, pid, _)) = target.filter(|&(root, pid, generation)| {
            root != 0
                && pid != 0
                && generation != 0
                && self.window.is_none_or(|first| first == (root, pid))
        }) else {
            self.report.retries += 1;
            return None;
        };
        self.window = Some((root, pid));
        self.pending = Some((stamp, now));
        self.window
    }

    pub(crate) fn check_time(&mut self, now: u64) {
        if self.report.end != End::Incomplete {
            return;
        }
        if now >= 90_000 {
            self.report.end = End::Deadline;
        } else if self
            .pending
            .is_some_and(|(_, start)| !(start..start + 4000).contains(&now))
        {
            self.report.end = End::ProbeTimeout;
        }
    }

    pub(crate) fn finish(
        &mut self,
        after: Option<Target>,
        now: u64,
        sample: Result<(i32, u8), &'static str>,
    ) {
        self.check_time(now);
        if self.report.end != End::Incomplete {
            return;
        }
        if let Some((before, _)) = self.pending.take() {
            if Some(before) == after {
                self.report.record(sample);
            } else {
                self.report.end = End::FocusChanged;
            }
        }
    }
}

/// Only local equality groups 1..3 and numeric control types can leave the
/// observer. Zero denotes a failed sample. No HWND, PID or runtime ID.
#[derive(Default)]
pub struct Report {
    groups: [u8; 3],
    types: [i32; 3],
    errors: [Option<&'static str>; 3],
    pub(crate) retries: u32,
    pub(crate) step: usize,
    pub(crate) end: End,
}

impl Report {
    pub(crate) fn record(&mut self, sample: Result<(i32, u8), &'static str>) {
        if self.step >= 3 || self.end != End::Incomplete {
            return;
        }
        match sample {
            Ok((kind, group @ 1..=3)) if kind > 0 => {
                self.groups[self.step] = group;
                self.types[self.step] = kind;
            }
            Ok(_) => self.errors[self.step] = Some("Invalid"),
            Err(error) => self.errors[self.step] = Some(error),
        }
        self.step += 1;
        if self.step == 3 {
            self.end = End::Complete;
        }
    }

    /// Equality of the two A samples plus a distinct B of the same type.
    /// Does not establish a durable identity or prove pane isolation.
    pub fn matched(&self) -> bool {
        self.end == End::Complete
            && self.groups == [1, 2, 1]
            && self.types == [self.types[0]; 3]
            && self.errors == [None; 3]
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Terminal focus | samples={}/3 retries={} | groups={:?} controlTypes={:?}",
            self.step, self.retries, self.groups, self.types
        )?;
        write!(
            f,
            "UIA errors={:?} | end={:?} | A-B-A={}",
            self.errors,
            self.end,
            if self.matched() { "MATCH" } else { "CHECK" }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: Option<Target> = Some((1, 2, 3));

    #[test]
    fn retries_outside_the_window_and_ignores_double_submissions() {
        let mut t = Trial::default();
        assert!(!t.busy());
        assert_eq!(t.begin(None, 0), None);
        assert_eq!(t.begin(FIRST, 1), Some((1, 2)));
        assert!(t.busy());
        assert_eq!(t.begin(FIRST, 2), None);
        t.finish(FIRST, 3, Ok((50030, 1)));
        t.finish(FIRST, 4, Ok((50030, 1)));
        assert_eq!(t.report.step, 1);
        for target in [(2, 2, 4), (1, 3, 4), (1, 2, 0)] {
            assert_eq!(t.begin(Some(target), 5), None);
        }
        assert_eq!(t.report.retries, 4);
        for (epoch, group) in [(4, 2), (5, 1)] {
            let same = Some((1, 2, epoch));
            assert_eq!(t.begin(same, epoch * 10), Some((1, 2)));
            t.finish(same, epoch * 10 + 1, Ok((50030, group)));
        }
        assert!(t.report.matched());
        assert_eq!(t.begin(FIRST, 60), None);
    }

    #[test]
    fn no_stale_or_late_measurements() {
        for (start, now, after, end) in [
            (0, 1, None, End::FocusChanged),
            (0, 1, Some((1, 2, 4)), End::FocusChanged),
            (2, 1, FIRST, End::ProbeTimeout),
            (0, 4000, FIRST, End::ProbeTimeout),
            (89999, 90000, FIRST, End::Deadline),
        ] {
            let mut t = Trial::default();
            assert!(t.begin(FIRST, start).is_some());
            t.finish(after, now, Ok((50030, 1)));
            assert_eq!(t.report.end, end);
            assert_eq!(t.report.step, 0);
        }
    }

    fn trial(groups: [u8; 3]) -> Report {
        let mut report = Report::default();
        for group in groups {
            report.record(Ok((50030, group)));
        }
        report
    }

    #[test]
    fn bd7c99e_equal_panes_despite_a_real_tab_switch() {
        // The user confirmed two tabs in one window. The UIA provider
        // returned a single focus group for all three observations.
        let mut report = Report::default();
        for _ in 0..3 {
            report.record(Ok((50033, 1)));
        }
        assert_eq!(report.end, End::Complete);
        assert!(!report.matched());
        let mut lines = include_str!("../tests/fixtures/pane-bd7c99e.txt").lines();
        assert_eq!(lines.next(), Some("Glance HID write attempts=0"));
        assert_eq!(
            lines.by_ref().take(2).collect::<Vec<_>>().join("\n"),
            report.to_string()
        );
        assert_eq!(lines.next_back(), Some("ExitCode=3"));
    }

    #[test]
    fn only_a_distinct_second_and_repeated_first_control_match() {
        for groups in [[1, 1, 1], [1, 2, 2], [1, 2, 3], [1, 0, 1], [1, 4, 1]] {
            assert!(!trial(groups).matched());
        }
        let mut r = trial([1, 2, 1]);
        r.record(Err("late"));
        assert!(r.matched());
        assert!(r.to_string().contains("A-B-A=MATCH"));
        r.types[1] = 50019;
        assert!(!r.matched());
    }

    #[test]
    fn missing_values_and_interrupted_samples_are_never_a_match() {
        let mut r = Report::default();
        r.record(Ok((50030, 1)));
        r.record(Err("Focus"));
        assert!(!r.matched());
        r.record(Ok((50030, 1)));
        assert!(!r.matched() && r.to_string().contains("Focus"));
        for end in [
            End::Cancel,
            End::Deadline,
            End::FocusChanged,
            End::ProbeTimeout,
            End::ProbeStopped,
        ] {
            let mut r = Report {
                end,
                ..Default::default()
            };
            r.record(Ok((50030, 1)));
            assert_eq!(r.step, 0);
            assert!(!r.matched());
        }
    }
}

//! Compare explicit tab selections while retaining focus data for diagnosis.
//! Even a perfect round trip does not identify or authorize a shell.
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

/// One-based selection and local equality group, never a persistent tab ID.
/// `stable` requires a distinct, ordered list matching the first observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tabs {
    pub count: u8,
    pub selected: u8,
    pub group: u8,
    pub source: &'static str,
    pub stable: bool,
}

/// Reconcile the state on individual TabItems with the selection returned
/// by their container. Any disagreement, including partial evidence, vetoes
/// the sample. Return a zero-based index into this snapshot only.
pub(crate) fn selection(
    flags: &[Option<bool>],
    matches: Option<&[bool]>,
) -> Result<(usize, &'static str), &'static str> {
    if flags.is_empty() {
        return Err("NoTabs");
    }
    if let Some(container) = matches {
        if container.len() != flags.len()
            || flags
                .iter()
                .zip(container)
                .any(|(item, &selected)| item.is_some_and(|observed| observed != selected))
        {
            return Err("SelectionConflict");
        }
    } else if flags.contains(&None) {
        return Err("SelectionMissing");
    }
    let source = match (matches.is_some(), flags.contains(&None)) {
        (false, _) => "Item",
        (true, false) => "Both",
        (true, true) => "Container",
    };
    let mut selected = (0..flags.len())
        .filter(|&i| matches.map_or(flags[i] == Some(true), |container| container[i]));
    let index = selected.next().ok_or("NoSelection")?;
    if selected.next().is_some() {
        return Err("MultipleTabs");
    }
    Ok((index, source))
}

#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub focus: Result<(i32, u8), &'static str>,
    pub tabs: Result<Tabs, &'static str>,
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

    pub(crate) fn finish(&mut self, after: Option<Target>, now: u64, sample: Sample) {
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
    tabs: [Option<Result<Tabs, &'static str>>; 3],
    groups: [u8; 3],
    types: [i32; 3],
    errors: [Option<&'static str>; 3],
    pub(crate) retries: u32,
    pub(crate) step: usize,
    pub(crate) end: End,
}

impl Report {
    pub(crate) fn record(&mut self, sample: Sample) {
        if self.step >= 3 || self.end != End::Incomplete {
            return;
        }
        self.tabs[self.step] = Some(sample.tabs);
        match sample.focus {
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

    // The bd7c99e fixture shows that equal focus elements can span tabs.
    // This signal is retained for comparison, never as a fallback.
    #[cfg(test)]
    fn focus_matched(&self) -> bool {
        self.end == End::Complete
            && self.groups == [1, 2, 1]
            && self.types == [self.types[0]; 3]
            && self.errors == [None; 3]
    }

    pub fn matched(&self) -> bool {
        let [Some(Ok(a)), Some(Ok(b)), Some(Ok(back))] = self.tabs else {
            return false;
        };
        self.end == End::Complete
            && self.errors == [None; 3]
            && a == back
            && a.stable
            && b.stable
            && a.count >= 2
            && a.count == b.count
            && a.source == b.source
            && matches!(a.source, "Both" | "Item" | "Container")
            && (1..=a.count).contains(&a.selected)
            && (1..=a.count).contains(&b.selected)
            && a.selected != b.selected
            && a.group == 1
            && b.group == 2
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Terminal focus | samples={}/3 retries={} | groups={:?} controlTypes={:?}",
            self.step, self.retries, self.groups, self.types
        )?;
        let tabs = self.tabs.map(|t| t.and_then(Result::ok));
        writeln!(
            f,
            "Tabs | count={:?} selected={:?} groups={:?} stable={:?}",
            tabs.map(|t| t.map_or(0, |v| v.count)),
            tabs.map(|t| t.map_or(0, |v| v.selected)),
            tabs.map(|t| t.map_or(0, |v| v.group)),
            tabs.map(|t| t.is_some_and(|v| v.stable))
        )?;
        let sources = self.tabs.map(|t| match t {
            None => "Pending",
            Some(Err(code)) => code,
            Some(Ok(value)) => value.source,
        });
        write!(
            f,
            "Selection={sources:?} | focus errors={:?} | end={:?} | tab A-B-A={}",
            self.errors,
            self.end,
            if self.matched() { "MATCH" } else { "CHECK" }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_sources_can_agree_or_be_absent_but_must_never_conflict() {
        let yes = Some(true);
        let no = Some(false);
        let second = Some(&[false, true][..]);
        assert_eq!(selection(&[no, yes], second), Ok((1, "Both")));
        assert_eq!(selection(&[no, yes], None), Ok((1, "Item")));
        for flags in [[None, None], [None, yes], [no, None]] {
            assert_eq!(selection(&flags, second), Ok((1, "Container")));
            assert_eq!(selection(&flags, None), Err("SelectionMissing"));
        }
        for flags in [[yes, no], [yes, None], [None, no], [yes, yes]] {
            assert_eq!(selection(&flags, second), Err("SelectionConflict"));
        }
        assert_eq!(selection(&[no], second), Err("SelectionConflict"));
        assert_eq!(selection(&[], None), Err("NoTabs"));
        for matches in [None, Some(&[false, false][..])] {
            assert_eq!(selection(&[no, no], matches), Err("NoSelection"));
        }
        for matches in [None, Some(&[true, true][..])] {
            assert_eq!(selection(&[yes, yes], matches), Err("MultipleTabs"));
        }
    }

    fn sample(group: u8) -> Sample {
        Sample {
            // Same pane in all three samples, as observed on Windows.
            focus: Ok((50033, 1)),
            tabs: Ok(Tabs {
                count: 3,
                selected: 4 - group,
                group,
                source: "Both",
                stable: true,
            }),
        }
    }

    const FIRST: Option<Target> = Some((1, 2, 3));

    #[test]
    fn retries_outside_the_window_and_ignores_double_submissions() {
        let mut t = Trial::default();
        assert!(!t.busy());
        assert_eq!(t.begin(None, 0), None);
        assert_eq!(t.begin(FIRST, 1), Some((1, 2)));
        assert!(t.busy());
        assert_eq!(t.begin(FIRST, 2), None);
        t.finish(FIRST, 3, sample(1));
        t.finish(FIRST, 4, sample(1));
        assert_eq!(t.report.step, 1);
        for target in [(2, 2, 4), (1, 3, 4), (1, 2, 0)] {
            assert_eq!(t.begin(Some(target), 5), None);
        }
        assert_eq!(t.report.retries, 4);
        for (epoch, group) in [(4, 2), (5, 1)] {
            let same = Some((1, 2, epoch));
            assert_eq!(t.begin(same, epoch * 10), Some((1, 2)));
            t.finish(same, epoch * 10 + 1, sample(group));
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
            t.finish(after, now, sample(1));
            assert_eq!(t.report.end, end);
            assert_eq!(t.report.step, 0);
        }
    }

    fn trial(samples: [Sample; 3]) -> Report {
        let mut report = Report::default();
        for sample in samples {
            report.record(sample);
        }
        report
    }

    #[test]
    fn bd7c99e_equal_panes_despite_a_real_tab_switch() {
        let report = trial(
            [Sample {
                focus: Ok((50033, 1)),
                tabs: Err("NotMeasured"),
            }; 3],
        );
        assert_eq!(report.end, End::Complete);
        assert!(!report.focus_matched() && !report.matched());
        let mut lines = include_str!("../tests/fixtures/pane-bd7c99e.txt").lines();
        assert_eq!(lines.next(), Some("Glance HID write attempts=0"));
        assert_eq!(lines.next(), report.to_string().lines().next());
        assert_eq!(
            lines.next().unwrap(),
            format!(
                "UIA errors={:?} | end={:?} | A-B-A=CHECK",
                report.errors, report.end
            )
        );
        assert_eq!(lines.next_back(), Some("ExitCode=3"));
    }

    #[test]
    fn b1c27ea_no_tab_items_is_not_a_tab_count_or_a_match() {
        let report = trial(
            [Sample {
                focus: Ok((50033, 1)),
                tabs: Err("NoTabs"),
            }; 3],
        );
        assert_eq!(report.end, End::Complete);
        assert!(!report.matched());
        let mut lines = include_str!("../tests/fixtures/pane-b1c27ea.txt").lines();
        assert_eq!(lines.next(), Some("Glance HID write attempts=0"));
        assert_eq!(
            lines.by_ref().take(3).collect::<Vec<_>>().join("\n"),
            report.to_string()
        );
        assert_eq!(lines.next_back(), Some("ExitCode=3"));
    }

    #[test]
    fn selection_can_change_under_identical_focus() {
        for source in ["Item", "Container", "Both"] {
            let r = trial([1, 2, 1].map(|g| {
                let mut s = sample(g);
                s.tabs.as_mut().unwrap().source = source;
                s
            }));
            assert!(!r.focus_matched());
            assert!(r.matched());
            let text = r.to_string();
            assert!(text.contains("selected=[3, 2, 3] groups=[1, 2, 1]"));
            assert!(text.contains("tab A-B-A=MATCH"));
        }
    }

    #[test]
    fn a_focus_transition_never_substitutes_for_tab_selection() {
        for groups in [[1, 1, 1], [1, 2, 2], [1, 2, 3]] {
            let mut samples = groups.map(sample);
            samples[1].focus = Ok((50033, 2));
            let report = trial(samples);
            assert!(report.focus_matched());
            assert!(!report.matched());
        }
        let mut missing = sample(2);
        missing.tabs = Err("SelectionConflict");
        let report = trial([sample(1), missing, sample(1)]);
        assert!(!report.matched());
        assert!(report.to_string().contains("SelectionConflict"));
    }

    #[test]
    fn unstable_or_inconsistent_tabs_are_never_accepted() {
        let b = sample(2).tabs.unwrap();
        for invalid in [
            Tabs { selected: 0, ..b },
            Tabs { selected: 3, ..b },
            Tabs { selected: 4, ..b },
            Tabs { count: 4, ..b },
            Tabs { group: 1, ..b },
            Tabs { stable: false, ..b },
            Tabs {
                source: "Item",
                ..b
            },
        ] {
            let middle = Sample {
                tabs: Ok(invalid),
                ..sample(2)
            };
            assert!(!trial([sample(1), middle, sample(1)]).matched());
        }
        let mut moved = sample(1);
        moved.tabs.as_mut().unwrap().selected = 1;
        assert!(!trial([sample(1), sample(2), moved]).matched());
    }

    #[test]
    fn missing_focus_and_interrupted_samples_are_never_a_match() {
        let mut r = Report::default();
        r.record(sample(1));
        r.record(Sample {
            focus: Err("Focus"),
            ..sample(2)
        });
        assert!(!r.matched());
        r.record(sample(1));
        r.record(sample(2));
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
            r.record(sample(1));
            assert_eq!(r.step, 0);
            assert!(!r.matched());
        }
    }
}

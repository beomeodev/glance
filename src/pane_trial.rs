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

/// Bounded, numeric observations only. Container evidence is useful even
/// if this host cannot enumerate individual TabItems or prove their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scan {
    pub path: &'static str,
    pub children: u8,
    pub raw: u16,
    pub panes: u16,
    pub lists: u16,
    pub list_items: u16,
    pub containers: u16,
    pub items: u16,
    pub selection: Result<u8, &'static str>,
}

impl Default for Scan {
    fn default() -> Self {
        Self {
            path: "None",
            children: 0,
            raw: 0,
            panes: 0,
            lists: 0,
            list_items: 0,
            containers: 0,
            items: 0,
            selection: Err("Unavailable"),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub focus: Result<(i32, u8), &'static str>,
    pub tabs: Result<Tabs, &'static str>,
    pub scan: Scan,
}

/// Window identity and keyboard focus are ephemeral. Never include them in a report.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Target {
    pub root: usize,
    pub pid: u32,
    pub generation: u64,
    pub focus: usize,
}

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

    pub(crate) fn begin(
        &mut self,
        target: Option<Target>,
        now: u64,
    ) -> Option<(usize, u32, usize)> {
        self.check_time(now);
        if self.busy() || self.report.end != End::Incomplete {
            return None;
        }
        let Some(stamp) = target.filter(|t| {
            t.root != 0
                && t.pid != 0
                && t.focus != 0
                && t.generation != 0
                && self.window.is_none_or(|first| first == (t.root, t.pid))
        }) else {
            self.report.retries += 1;
            return None;
        };
        self.window = Some((stamp.root, stamp.pid));
        self.pending = Some((stamp, now));
        Some((stamp.root, stamp.pid, stamp.focus))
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
    scans: [Scan; 3],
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
        self.scans[self.step] = sample.scan;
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

    fn consistent_path(&self) -> bool {
        let path = self.scans[0].path;
        self.end == End::Complete
            && self.errors == [None; 3]
            && path != "None"
            && self.scans.iter().all(|scan| scan.path == path)
    }

    fn container_round_trip(&self) -> bool {
        self.consistent_path()
            && self
                .tabs
                .iter()
                .all(|t| matches!(t, Some(Ok(_) | Err("NoTabs"))))
            && self.scans.map(|scan| scan.selection) == [Ok(1), Ok(2), Ok(1)]
    }

    pub fn matched(&self) -> bool {
        let [Some(Ok(a)), Some(Ok(b)), Some(Ok(back))] = self.tabs else {
            return false;
        };
        self.consistent_path()
            && match a.source {
                "Item" => self
                    .scans
                    .iter()
                    .all(|s| matches!(s.selection, Err("NoContainer" | "NoPattern"))),
                "Both" | "Container" => self.container_round_trip(),
                _ => false,
            }
            && a == back
            && a.stable
            && b.stable
            && a.count >= 2
            && a.count == b.count
            && a.source == b.source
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
        writeln!(
            f,
            "Selection={sources:?} | focus errors={:?} | end={:?} | tab A-B-A={}",
            self.errors,
            self.end,
            if self.matched() { "MATCH" } else { "CHECK" }
        )?;
        for (i, scan) in self.scans.iter().take(self.step).enumerate() {
            writeln!(
                f,
                "View {} | {} children={} raw={} panes={} lists={}/{} tabs={}/{} selection={:?}",
                i + 1,
                scan.path,
                scan.children,
                scan.raw,
                scan.panes,
                scan.lists,
                scan.list_items,
                scan.containers,
                scan.items,
                scan.selection
            )?;
        }
        write!(
            f,
            "Container A-B-A={} | no shell binding",
            if self.container_round_trip() {
                "OBSERVED"
            } else {
                "UNCONFIRMED"
            }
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
            scan: Scan {
                path: "Root",
                selection: Ok(group),
                containers: 1,
                items: 3,
                ..Default::default()
            },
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

    const BASE: Target = Target {
        root: 1,
        pid: 2,
        generation: 3,
        focus: 4,
    };
    const FIRST: Option<Target> = Some(BASE);

    #[test]
    fn retries_outside_the_window_and_ignores_double_submissions() {
        let mut t = Trial::default();
        assert!(!t.busy());
        assert_eq!(t.begin(None, 0), None);
        assert_eq!(t.begin(FIRST, 1), Some((1, 2, 4)));
        assert!(t.busy());
        assert_eq!(t.begin(FIRST, 2), None);
        t.finish(FIRST, 3, sample(1));
        t.finish(FIRST, 4, sample(1));
        assert_eq!(t.report.step, 1);
        for target in [
            Target { root: 2, ..BASE },
            Target { pid: 3, ..BASE },
            Target {
                generation: 0,
                ..BASE
            },
            Target { focus: 0, ..BASE },
        ] {
            assert_eq!(t.begin(Some(target), 5), None);
        }
        assert_eq!(t.report.retries, 5);
        for (epoch, group) in [(4, 2), (5, 1)] {
            let same = Some(Target {
                generation: epoch,
                ..BASE
            });
            assert_eq!(t.begin(same, epoch * 10), Some((1, 2, 4)));
            t.finish(same, epoch * 10 + 1, sample(group));
        }
        assert!(t.report.matched());
        assert_eq!(t.begin(FIRST, 60), None);
    }

    #[test]
    fn no_stale_or_late_measurements() {
        for (start, now, after, end) in [
            (0, 1, None, End::FocusChanged),
            (
                0,
                1,
                Some(Target {
                    generation: 4,
                    ..BASE
                }),
                End::FocusChanged,
            ),
            (0, 1, Some(Target { focus: 5, ..BASE }), End::FocusChanged),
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
                scan: Scan::default(),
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
                scan: Scan::default(),
            }; 3],
        );
        assert_eq!(report.end, End::Complete);
        assert!(!report.matched());
        let mut lines = include_str!("../tests/fixtures/pane-b1c27ea.txt").lines();
        assert_eq!(lines.next(), Some("Glance HID write attempts=0"));
        assert_eq!(
            lines.by_ref().take(3).collect::<Vec<_>>().join("\n"),
            report
                .to_string()
                .lines()
                .take(3)
                .collect::<Vec<_>>()
                .join("\n")
        );
        assert_eq!(lines.next_back(), Some("ExitCode=3"));
    }

    #[test]
    fn a_single_container_can_reveal_a_round_trip_without_an_enumerable_list() {
        let samples = [1, 2, 1].map(|g| Sample {
            focus: Ok((50033, 1)),
            scan: Scan {
                path: "Focus",
                children: 1,
                containers: 1,
                selection: Ok(g),
                ..Default::default()
            },
            tabs: Err("NoTabs"),
        });
        let report = trial(samples);
        assert!(report.container_round_trip());
        assert!(!report.matched());
        let text = report.to_string();
        assert!(text.contains("Container A-B-A=OBSERVED"));
        assert!(text.contains("tab A-B-A=CHECK"));
        let mut conflict = samples;
        conflict[1].tabs = Err("SelectionConflict");
        assert!(!trial(conflict).container_round_trip());
    }

    #[test]
    fn mixed_paths_or_conflicting_container_evidence_do_not_pass() {
        for path in ["Root", "Child", "Focus", "Raw"] {
            let mut samples = [1, 2, 1].map(sample);
            for s in &mut samples {
                s.scan.path = path;
            }
            assert!(trial(samples).matched());
            let mut changed = samples;
            changed[1].scan.path = if path == "Root" { "Child" } else { "Root" };
            assert!(!trial(changed).matched());
            for result in [Ok(1), Err("ContainerChanged"), Err("Unavailable")] {
                let mut bad = samples;
                bad[1].scan.selection = result;
                assert!(!trial(bad).matched());
            }
        }
    }

    #[test]
    fn raw_list_and_pane_counts_alone_are_never_interpreted_as_tabs() {
        let mut r = Report::default();
        for i in 0..3 {
            r.record(Sample {
                focus: Ok((50033, 1)),
                tabs: Err("NoTabs"),
                scan: Scan {
                    path: "Raw",
                    children: 2,
                    raw: 16,
                    panes: 4,
                    lists: 1,
                    list_items: 2 + i % 2,
                    selection: Err("NoContainer"),
                    ..Default::default()
                },
            });
        }
        assert!(!r.matched() && !r.container_round_trip());
        let text = r.to_string();
        assert!(text.contains("raw=16 panes=4 lists=1/2 tabs=0/0"));
    }

    #[test]
    fn selection_can_change_under_identical_focus() {
        for source in ["Item", "Container", "Both"] {
            let r = trial([1, 2, 1].map(|g| {
                let mut s = sample(g);
                s.tabs.as_mut().unwrap().source = source;
                if source == "Item" {
                    s.scan.selection = Err("NoPattern");
                }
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

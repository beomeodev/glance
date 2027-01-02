//! Observe the same process with its tray open but no editor or helper alive.
//! A short series can flag sustained increases. It cannot establish a leak.
use std::fmt;

pub(crate) const CYCLES: usize = 20;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Sample {
    pub(crate) user: u32,
    pub(crate) gdi: u32,
    pub(crate) handles: u32,
    pub(crate) private_bytes: Option<u64>,
}

impl fmt::Display for Sample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let memory = self
            .private_bytes
            .map_or_else(|| "?".into(), |n| format!("{:.3}", n as f64 / 1_048_576.0));
        write!(
            f,
            "USER={} GDI={} handles={} privateMiB={memory}",
            self.user, self.gdi, self.handles
        )
    }
}

pub(crate) struct Summary {
    before: Sample,
    closed: Vec<Sample>,
}

pub(crate) fn run<E>(
    mut cycle: impl FnMut(usize) -> Result<bool, E>,
    mut sample: impl FnMut() -> Result<Sample, E>,
) -> Result<Summary, E> {
    let mut closed = Vec::with_capacity(CYCLES);
    let before = sample()?;
    for index in 1..=CYCLES {
        // Return only after the window, its controls and the helper process
        // handle have been dropped. An interrupted cycle does not count.
        if !cycle(index)? {
            break;
        }
        closed.push(sample()?);
    }
    Ok(Summary { before, closed })
}

impl Summary {
    fn raised(&self, read: fn(&Sample) -> u32) -> bool {
        // Exclude one-time initialization before the first close. A single
        // noisy final sample must not trigger a sustained-growth warning.
        self.closed.len() == CYCLES
            && self.closed[CYCLES - 3..].iter().map(read).min()
                > self.closed[..3].iter().map(read).max()
    }

    fn increases(&self) -> [bool; 3] {
        [
            self.raised(|s| s.user),
            self.raised(|s| s.gdi),
            self.raised(|s| s.handles),
        ]
    }

    pub(crate) fn passed(&self) -> bool {
        self.closed.len() == CYCLES && !self.increases().contains(&true)
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Before first open | {}", self.before)?;
        for (i, item) in self.closed.iter().enumerate() {
            let n = i + 1;
            if n == 1 || n == CYCLES / 2 || n == self.closed.len() {
                writeln!(f, "After close {n} | {item}")?;
            }
        }
        let n = self.closed.len();
        if n == CYCLES {
            let [user, gdi, handles] = self.increases();
            writeln!(
                f,
                "Last 3 above first 3 | USER={user} GDI={gdi} handles={handles}"
            )?;
        }
        write!(
            f,
            "Settings cycle | verified={n}/{CYCLES} | reused={n} preserved={n} cancelled={n} closed={n}"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn windows_9d3e015_reported_samples_and_completed_cycles() {
        let mut lines = include_str!("../tests/fixtures/settings-cycle-9d3e015.txt").lines();
        // The console records rounded MiB, not the underlying byte counts.
        for (stage, handles, mib) in [
            ("Before first open", 249, "2.438"),
            ("After close 1", 253, "2.555"),
            ("After close 10", 253, "2.562"),
            ("After close 20", 253, "2.562"),
        ] {
            let sample = Sample {
                user: 9,
                gdi: 18,
                handles,
                private_bytes: None,
            };
            let fields = sample.to_string();
            let prefix = fields.strip_suffix('?').unwrap();
            assert_eq!(lines.next().unwrap(), format!("{stage} | {prefix}{mib}"));
        }
        // Other closes were not printed. Check the observed flags directly
        // rather than reconstructing samples for the first and last three.
        assert_eq!(
            lines.next(),
            Some("Last 3 above first 3 | USER=false GDI=false handles=false")
        );
        let n = CYCLES;
        assert_eq!(
            lines.next().unwrap(),
            format!(
                "Settings cycle | verified={n}/{n} | reused={n} preserved={n} cancelled={n} closed={n} | released=true result=MATCH"
            )
        );
        assert_eq!(
            lines.collect::<Vec<_>>(),
            ["Glance HID write attempts=0", "ExitCode=0"]
        );
    }

    fn stable() -> Sample {
        Sample {
            user: 4,
            gdi: 8,
            handles: 64,
            private_bytes: Some(8 * 1_048_576),
        }
    }

    fn series(mut make: impl FnMut(usize) -> Sample) -> Summary {
        let index = Cell::new(0);
        run(
            |i| {
                assert_eq!(i, index.get() + 1);
                index.set(i);
                Ok::<_, ()>(true)
            },
            || Ok(make(index.get())),
        )
        .unwrap()
    }

    #[test]
    fn samples_after_twenty_verified_closes_not_during_setup() {
        let summary = series(|i| if i == 0 { Sample::default() } else { stable() });
        assert!(summary.passed());
        let text = summary.to_string();
        assert!(text.contains("Before first open | USER=0 GDI=0 handles=0 privateMiB=?"));
        assert!(text.contains("After close 20 | USER=4 GDI=8 handles=64 privateMiB=8.000"));
        assert!(text.ends_with("verified=20/20 | reused=20 preserved=20 cancelled=20 closed=20"));
    }

    #[test]
    fn persistent_growth_of_each_object_type_is_reported_separately() {
        for which in 0..3 {
            let report = series(|i| {
                let mut s = stable();
                if i >= 18 {
                    *[&mut s.user, &mut s.gdi, &mut s.handles][which] += 1;
                }
                s
            });
            assert!(!report.passed());
            assert_eq!(report.increases(), [0, 1, 2].map(|i| i == which));
        }
    }

    #[test]
    fn strict_growth_uses_only_closes_one_to_three_and_eighteen_to_twenty() {
        let report = series(|i| {
            let mut s = stable();
            // The first maximum and last minimum are both 5.
            s.user = match i {
                3 | 18 => 5,
                19 | 20 => 6,
                _ => 4,
            };
            // Including close 4 would mask GDI growth, and including
            // close 17 would independently mask handle growth.
            s.gdi = match i {
                4 => 10,
                17..=20 => 9,
                _ => 8,
            };
            if i >= 18 {
                s.handles += 1;
            }
            s
        });
        assert_eq!(report.increases(), [false, true, true]);
        assert!(!report.passed());
    }

    #[test]
    fn one_spike_and_working_set_noise_do_not_claim_a_leak() {
        let report = series(|i| {
            let mut s = stable();
            if i == 20 {
                s.handles += 4;
            }
            s.private_bytes = Some((i as u64) * 1_048_576);
            s
        });
        assert!(report.passed());
    }

    #[test]
    fn interruption_never_counts_the_unfinished_window() {
        for stop in [1, 10, 20] {
            let mut samples = 0;
            let report = run(
                |i| Ok::<_, ()>(i != stop),
                || {
                    samples += 1;
                    Ok(stable())
                },
            )
            .unwrap();
            assert_eq!(report.closed.len(), stop - 1);
            assert_eq!(samples, stop);
            assert!(!report.passed());
            assert!(!report.to_string().contains("Last 3 above"));
        }
    }

    #[test]
    fn acquisition_or_sample_failure_stops_before_the_next_open() {
        let mut calls = 0;
        let result = run(
            |i| if i == 2 { Err("window") } else { Ok(true) },
            || {
                calls += 1;
                Ok(stable())
            },
        );
        assert!(matches!(result, Err("window")));
        assert_eq!(calls, 2);
        let mut opened = 0;
        let result = run(
            |_| {
                opened += 1;
                Ok(true)
            },
            || Err("resources"),
        );
        assert!(matches!(result, Err("resources")));
        assert_eq!(opened, 0);
    }
}

//! Glance only. Reuse the pilot's gauge wakeups and keep fixed-size totals.
//! This short observation has no warmup or idle guarantee.
use std::fmt;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
struct Snapshot {
    at: Instant,
    logical: u32,
    ticks: Option<u64>,
    private_bytes: Option<usize>,
    handles: Option<u32>,
}

impl Snapshot {
    fn cpu_since(self, old: Self) -> Option<f64> {
        if self.logical == 0 || self.logical != old.logical {
            return None;
        }
        let elapsed = self.at.checked_duration_since(old.at)?;
        if elapsed < Duration::from_secs(1) {
            return None;
        }
        let ticks = self.ticks?.checked_sub(old.ticks?)?;
        let seconds = ticks as f64 / 10_000_000.0;
        Some(100.0 * seconds / (elapsed.as_secs_f64() * f64::from(self.logical)))
    }

    #[cfg(windows)]
    fn read() -> Self {
        use windows_sys::Win32::{
            Foundation::FILETIME,
            System::{
                ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2},
                Threading::{
                    ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetCurrentProcess,
                    GetProcessHandleCount, GetProcessTimes,
                },
            },
        };

        let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
        let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        let mut memory = PROCESS_MEMORY_COUNTERS_EX2 {
            cb: size,
            PrivateWorkingSetSize: usize::MAX,
            ..Default::default()
        };
        let mut handles = 0;
        // SAFETY: the current-process pseudo-handle is borrowed. Outputs
        // are live, distinct and used only when the corresponding call succeeds.
        // K32GetProcessMemoryInfo accepts the full EX2 buffer via its base prefix.
        unsafe {
            let process = GetCurrentProcess();
            let logical = GetActiveProcessorCount(ALL_PROCESSOR_GROUPS);
            let at = Instant::now();
            let times = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
            let ticks = (times != 0)
                .then(|| ticks(kernel).checked_add(ticks(user)))
                .flatten();
            let ok = K32GetProcessMemoryInfo(process, (&raw mut memory).cast(), size);
            // Older Windows builds may not fill EX2. PrivateUsage is commit
            // charge and cannot substitute for the private resident set.
            let private_bytes =
                (ok != 0 && memory.cb == size && memory.PrivateWorkingSetSize != usize::MAX)
                    .then_some(memory.PrivateWorkingSetSize);
            let handles = (GetProcessHandleCount(process, &mut handles) != 0).then_some(handles);
            Self {
                at,
                logical,
                ticks,
                private_bytes,
                handles,
            }
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct Series {
    first: Option<f64>,
    last: Option<f64>,
    peak: Option<f64>,
    sum: f64,
    count: usize,
    missing: bool,
}

impl Series {
    fn push(&mut self, value: Option<f64>) {
        if self.count == 0 {
            self.first = value;
        }
        self.count += 1;
        self.last = value;
        if let Some(value) = value {
            self.sum += value;
            self.peak = Some(self.peak.map_or(value, |old| old.max(value)));
        } else {
            self.missing = true;
        }
    }

    fn mean(&self) -> Option<f64> {
        if self.missing || self.count == 0 {
            None
        } else {
            Some(self.sum / self.count as f64)
        }
    }

    fn show(&self, places: usize) -> String {
        let peak = self.peak.filter(|_| !self.missing);
        let [first, last, max] = [self.first, self.last, peak].map(|v| display(v, places));
        format!("{first}/{last}/{max}")
    }
}

fn display(v: Option<f64>, places: usize) -> String {
    v.map_or_else(|| "?".into(), |v| format!("{v:.places$}"))
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Summary {
    elapsed: Duration,
    logical: u32,
    cpu_mean: Option<f64>,
    cpu: Series,
    memory: Series,
    handles: Series,
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Glance self | {:.2}s snapshots={} logical={} | mean CPU={}% privateMiB={} handles={}",
            self.elapsed.as_secs_f64(),
            self.memory.count,
            display((self.logical > 0).then_some(self.logical.into()), 0),
            display(self.cpu_mean, 5),
            display(self.memory.mean(), 3),
            display(self.handles.mean(), 2),
        )?;
        write!(
            f,
            "Sampled first/last/max | CPU%={} privateMiB={} handles={}",
            self.cpu.show(5),
            self.memory.show(3),
            self.handles.show(0)
        )
    }
}

pub(crate) struct Meter {
    first: Snapshot,
    previous: Snapshot,
    summary: Summary,
}

impl Meter {
    #[cfg(windows)]
    pub(crate) fn start() -> Self {
        Self::begin(Snapshot::read())
    }

    #[cfg(windows)]
    pub(crate) fn sample(&mut self) {
        self.record(Snapshot::read());
    }

    #[cfg(windows)]
    pub(crate) fn finish(mut self) -> Summary {
        self.sample();
        self.summary
    }

    fn begin(first: Snapshot) -> Self {
        let mut meter = Self {
            first,
            previous: first,
            summary: Summary {
                logical: first.logical,
                ..Summary::default()
            },
        };
        meter.record(first);
        meter
    }

    fn record(&mut self, current: Snapshot) {
        let report = &mut self.summary;
        report.elapsed = current.at.saturating_duration_since(self.first.at);
        if current.logical != self.first.logical {
            report.logical = 0;
        }
        // A final partial second contributes to whole-session CPU time
        // but is too short to be used for a peak based on scheduler ticks.
        if current.at.saturating_duration_since(self.previous.at) >= Duration::from_secs(1) {
            report.cpu.push(current.cpu_since(self.previous));
        }
        report.cpu_mean = current
            .cpu_since(self.first)
            .filter(|_| report.logical != 0 && !report.cpu.missing);
        report
            .memory
            .push(current.private_bytes.map(|n| n as f64 / 1_048_576.0));
        report.handles.push(current.handles.map(f64::from));
        self.previous = current;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn initial() -> Snapshot {
        Snapshot {
            at: Instant::now(),
            logical: 16,
            ticks: Some(50_000_000),
            private_bytes: Some(1_572_864),
            handles: Some(32),
        }
    }

    #[test]
    fn uses_actual_elapsed_time_and_total_processor_capacity() {
        let start = initial();
        let mut meter = Meter::begin(start);
        meter.record(Snapshot {
            at: start.at + Duration::from_secs(3),
            ticks: Some(51_500_000),
            private_bytes: Some(3_145_728),
            handles: Some(40),
            ..start
        });
        meter.record(Snapshot {
            at: start.at + Duration::from_secs(10),
            ticks: Some(51_500_000),
            handles: Some(33),
            ..start
        });
        let report = meter.summary.to_string();
        assert!(report.contains("10.00s snapshots=3 logical=16"));
        assert!(report.contains("mean CPU=0.09375% privateMiB=2.000 handles=35.00"));
        assert!(report.contains(
            "CPU%=0.31250/0.00000/0.31250 privateMiB=1.500/1.500/3.000 handles=32/33/40"
        ));
    }

    #[test]
    fn missing_counters_are_not_treated_as_zero_or_as_an_incomplete_mean() {
        let start = initial();
        let mut meter = Meter::begin(start);
        meter.record(Snapshot {
            at: start.at + Duration::from_secs(3),
            private_bytes: None,
            ..start
        });
        meter.record(Snapshot {
            at: start.at + Duration::from_secs(6),
            handles: None,
            ..start
        });
        let report = meter.summary.to_string();
        assert!(report.contains("mean CPU=0.00000% privateMiB=? handles=?"));
        assert!(report.contains("privateMiB=1.500/1.500/? handles=32/?/?"));
    }

    #[test]
    fn short_tail_cannot_create_a_cpu_spike() {
        let start = initial();
        let mut meter = Meter::begin(start);
        assert_eq!(meter.summary.cpu_mean, None);
        meter.record(Snapshot {
            at: start.at + Duration::from_secs(3),
            ..start
        });
        meter.record(Snapshot {
            at: start.at + Duration::from_millis(3005),
            ticks: Some(50_156_250),
            ..start
        });
        assert_eq!(meter.summary.cpu.count, 1);
        assert_eq!(meter.summary.cpu.peak, Some(0.0));
        assert!(meter.summary.cpu_mean.unwrap() > 0.0);
    }

    #[test]
    fn rollback_unknown_cpu_or_topology_change_invalidates_the_rate() {
        let start = initial();
        for (logical, ticks) in [
            (0, start.ticks),
            (8, start.ticks),
            (16, Some(1)),
            (16, None),
        ] {
            let mut meter = Meter::begin(start);
            meter.record(Snapshot {
                at: start.at + Duration::from_secs(3),
                logical,
                ticks,
                ..start
            });
            assert_eq!(meter.summary.cpu_mean, None);
            assert_eq!(meter.summary.cpu.peak, None);
            assert_eq!(meter.summary.handles.mean(), Some(32.0));
        }
    }
}

//! Glance only. Reuse the pilot's gauge wakeups and keep fixed-size totals.
//! This short observation has no warmup or idle guarantee.
use std::fmt;
use std::time::{Duration, Instant};

mod stability;
#[cfg(windows)]
pub(crate) use stability::StabilityMeter;
pub(crate) use stability::StabilitySummary;

#[derive(Clone, Copy)]
struct Snapshot {
    at: Instant,
    logical: u32,
    ticks: Option<u64>,
    private_bytes: Option<usize>,
    handles: Option<u32>,
}

fn cpu_percent(ticks: Option<u64>, elapsed: Duration, logical: u32) -> Option<f64> {
    if logical == 0 || elapsed < Duration::from_secs(1) {
        return None;
    }
    let seconds = ticks? as f64 / 10_000_000.0;
    Some(100.0 * seconds / (elapsed.as_secs_f64() * f64::from(logical)))
}

impl Snapshot {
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

    fn merge(&mut self, other: Self) {
        if other.count == 0 {
            return;
        }
        if self.count == 0 {
            *self = other;
            return;
        }
        self.last = other.last;
        if let Some(peak) = other.peak {
            self.peak = Some(self.peak.map_or(peak, |old| old.max(peak)));
        }
        self.sum += other.sum;
        self.count += other.count;
        self.missing |= other.missing;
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
    cpu_ticks: Option<u64>,
    cpu: Series,
    memory: Series,
    handles: Series,
}

impl Summary {
    fn cpu_mean(&self) -> Option<f64> {
        cpu_percent(self.cpu_ticks, self.elapsed, self.logical)
    }

    /// Each session has its own first snapshot. Never compute a CPU delta
    /// across a pause, or weight a short session like a long one.
    pub(crate) fn merge(&mut self, other: Self) {
        if other.memory.count == 0 {
            return;
        }
        if self.memory.count == 0 {
            *self = other;
            return;
        }
        self.elapsed += other.elapsed;
        if self.logical != other.logical {
            self.logical = 0;
        }
        self.cpu_ticks = self
            .cpu_ticks
            .zip(other.cpu_ticks)
            .and_then(|(a, b)| a.checked_add(b));
        self.cpu.merge(other.cpu);
        self.memory.merge(other.memory);
        self.handles.merge(other.handles);
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Glance self | {:.2}s snapshots={} logical={} | mean CPU={}% privateMiB={} handles={}",
            self.elapsed.as_secs_f64(),
            self.memory.count,
            display((self.logical > 0).then_some(self.logical.into()), 0),
            display(self.cpu_mean(), 5),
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
                cpu_ticks: Some(0),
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
        let elapsed = current.at.saturating_duration_since(self.previous.at);
        let ticks = current
            .ticks
            .zip(self.previous.ticks)
            .and_then(|(a, b)| a.checked_sub(b));
        report.cpu_ticks = report
            .cpu_ticks
            .zip(ticks)
            .and_then(|(total, delta)| total.checked_add(delta));
        if elapsed >= Duration::from_secs(1) {
            report.cpu.push(cpu_percent(ticks, elapsed, report.logical));
        }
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
    fn merge_excludes_paused_time_and_cpu_and_keeps_per_sample_statistics() {
        let start = initial();
        let mut first = Meter::begin(start);
        first.record(Snapshot {
            at: start.at + Duration::from_secs(3),
            ticks: Some(54_800_000),
            private_bytes: Some(4 * 1_048_576),
            handles: Some(40),
            ..start
        });
        // A long pause includes CPU work outside both measured intervals.
        let resumed = Snapshot {
            at: start.at + Duration::from_secs(60),
            ticks: Some(800_000_000),
            private_bytes: Some(2 * 1_048_576),
            handles: Some(33),
            ..start
        };
        let mut second = Meter::begin(resumed);
        second.record(Snapshot {
            at: resumed.at + Duration::from_secs(3),
            ticks: Some(814_400_000),
            handles: Some(35),
            ..resumed
        });
        second.record(Snapshot {
            at: resumed.at + Duration::from_secs(6),
            ticks: Some(828_800_000),
            ..resumed
        });
        let mut total = Summary::default();
        total.merge(first.summary);
        total.merge(second.summary);
        total.merge(Summary::default());
        let report = total.to_string();
        assert!(report.contains("9.00s snapshots=5 logical=16"));
        assert!(report.contains("mean CPU=2.33333% privateMiB=2.300 handles=34.60"));
        assert!(report.contains(
            "CPU%=1.00000/3.00000/3.00000 privateMiB=1.500/2.000/4.000 handles=32/33/40"
        ));
    }

    #[test]
    fn merging_a_subsecond_session_includes_its_ticks_without_a_peak_sample() {
        let start = initial();
        let mut short = Meter::begin(start);
        short.record(Snapshot {
            at: start.at + Duration::from_millis(500),
            ticks: Some(54_000_000),
            ..start
        });
        let mut idle = Meter::begin(start);
        idle.record(Snapshot {
            at: start.at + Duration::from_secs(2),
            ..start
        });
        for (mut total, other) in [(short.summary, idle.summary), (idle.summary, short.summary)] {
            total.merge(other);
            assert_eq!(total.cpu_mean(), Some(1.0));
            assert_eq!(total.cpu.count, 1);
            assert_eq!(total.cpu.show(2), "0.00/0.00/0.00");
        }
    }

    #[test]
    fn a_later_session_cannot_mask_missing_counters_or_a_change_in_cpu_count() {
        let start = initial();
        let interval = |sample: Snapshot| {
            let mut meter = Meter::begin(sample);
            meter.record(Snapshot {
                at: sample.at + Duration::from_secs(2),
                ..sample
            });
            meter.summary
        };
        let complete = interval(start);
        let missing = interval(Snapshot {
            ticks: None,
            private_bytes: None,
            handles: None,
            ..start
        });
        let mut all = complete;
        all.merge(missing);
        all.merge(complete);
        assert!(
            all.to_string()
                .contains("mean CPU=?% privateMiB=? handles=?")
        );
        assert_eq!(all.memory.show(1), "1.5/1.5/?");
        assert_eq!(all.handles.show(0), "32/32/?");
        let mut changed = complete;
        changed.merge(interval(Snapshot {
            logical: 8,
            ..start
        }));
        assert_eq!(changed.logical, 0);
        assert_eq!(changed.cpu_mean(), None);
        assert_eq!(changed.memory.mean(), Some(1.5));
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
        assert_eq!(meter.summary.cpu_mean(), None);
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
        assert!(meter.summary.cpu_mean().unwrap() > 0.0);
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
            assert_eq!(meter.summary.cpu_mean(), None);
            assert_eq!(meter.summary.cpu.peak, None);
            assert_eq!(meter.summary.handles.mean(), Some(32.0));
        }
    }
}

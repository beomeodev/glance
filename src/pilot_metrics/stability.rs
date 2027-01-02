//! One uninterrupted process observation. A new active session starts a
//! new warmup. This sampler never extends the window to replace lost data.
use super::{Snapshot, cpu_percent};
use std::{
    fmt, io,
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const WARMUP: Duration = Duration::from_secs(120);
const INTERVALS: usize = 600;

pub(crate) struct StabilityMeter {
    stop: Sender<()>,
    worker: Option<JoinHandle<StabilitySummary>>,
}

impl StabilityMeter {
    #[cfg(windows)]
    pub(crate) fn start() -> io::Result<Self> {
        Self::spawn(Snapshot::read)
    }

    fn spawn(read: impl Fn() -> Snapshot + Send + 'static) -> io::Result<Self> {
        let start = Instant::now();
        let (stop, rx) = mpsc::channel();
        let worker = thread::Builder::new().spawn(move || {
            let mut window = Window::new(start);
            while let Some(due) = window.deadline() {
                let delay = due.saturating_duration_since(Instant::now());
                if !matches!(rx.recv_timeout(delay), Err(RecvTimeoutError::Timeout)) {
                    break;
                }
                let snapshot = read();
                if rx.try_recv().is_ok() {
                    break;
                }
                window.push(snapshot);
            }
            window.summary()
        })?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }

    pub(crate) fn finish(mut self) -> StabilitySummary {
        self.stop_and_join()
    }

    pub(crate) fn request_stop(&self) {
        let _ = self.stop.send(());
    }

    fn stop_and_join(&mut self) -> StabilitySummary {
        let Some(worker) = self.worker.take() else {
            return StabilitySummary::default();
        };
        self.request_stop();
        worker.join().unwrap_or_default()
    }
}

impl Drop for StabilityMeter {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct StabilitySummary {
    valid: usize,
    stats: Option<Stats>,
}

impl StabilitySummary {
    pub(crate) fn observed(&self) -> usize {
        self.valid
    }

    pub(crate) fn complete(&self) -> bool {
        self.stats.is_some()
    }
}

#[derive(Clone, Copy, Debug)]
struct Stats {
    cpu: [f64; 3],
    memory: [f64; 3],
    handles: [u32; 3],
}

impl fmt::Display for StabilitySummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Stability | warmup={}s window={INTERVALS}s period=1s valid={}/{INTERVALS} result={}",
            WARMUP.as_secs(),
            self.observed(),
            if self.complete() {
                "COMPLETE"
            } else {
                "INSUFFICIENT"
            }
        )?;
        let Some(stats) = self.stats else {
            return Ok(());
        };
        let [cpu, cpu95, cpu_max] = stats.cpu;
        let [mem, mem95, mem_max] = stats.memory;
        let [start, end, peak] = stats.handles;
        let growth = i64::from(end) - i64::from(start);
        write!(
            f,
            "\nGlance mean/p95/max | CPU%={cpu:.5}/{cpu95:.5}/{cpu_max:.5} privateMiB={mem:.3}/{mem95:.3}/{mem_max:.3}\n\
             Observed means | CPU<=0.1% {} private<=30MiB {}\n\
             Glance handles | start/end/peak={start}/{end}/{peak} growth={growth:+}",
            cpu <= 0.1,
            mem <= 30.0
        )
    }
}

struct Window {
    epoch: Instant,
    next: usize,
    first: Option<Snapshot>,
    previous: Option<Snapshot>,
    valid: usize,
    cpu: [f64; INTERVALS],
    memory: [f64; INTERVALS],
    peak: u32,
}

impl Window {
    fn new(start: Instant) -> Self {
        Self {
            epoch: start + WARMUP,
            next: 0,
            first: None,
            previous: None,
            valid: 0,
            cpu: [0.; INTERVALS],
            memory: [0.; INTERVALS],
            peak: 0,
        }
    }

    fn deadline(&self) -> Option<Instant> {
        (self.next <= INTERVALS).then(|| self.epoch + Duration::from_secs(self.next as u64))
    }

    fn push(&mut self, sample: Snapshot) {
        let Some(due) = self.deadline() else { return };
        let Some(late) = sample.at.checked_duration_since(due) else {
            return;
        };
        // Use absolute one-second slots. Skip missed slots and reject samples
        // half a period late so a catch-up burst cannot count as a second.
        let skipped = late.as_secs().min(INTERVALS as u64 + 1) as usize;
        self.next += skipped + 1;
        if skipped > 0 {
            self.previous = None;
        }
        if self.next > INTERVALS + 1 || late.subsec_millis() >= 500 {
            self.previous = None;
            return;
        }
        let Some((private_bytes, handles)) = sample
            .private_bytes
            .zip(sample.handles)
            .filter(|_| sample.logical > 0 && sample.ticks.is_some())
        else {
            self.previous = None;
            return;
        };
        if self.next == 1 {
            // Anchor to the actual baseline after warmup. Even a slightly
            // late first wake must still allow 600 full seconds of data.
            self.epoch = sample.at;
            self.first = Some(sample);
        }
        self.peak = self.peak.max(handles);
        let Some(prev) = self.previous.replace(sample) else {
            return;
        };
        if prev.logical != sample.logical {
            return;
        }
        let Some(ticks) = sample
            .ticks
            .zip(prev.ticks)
            .and_then(|(end, start)| end.checked_sub(start))
        else {
            return;
        };
        // Actual spacing fluctuates around 1s. The pilot's >=1s cutoff
        // would reject normal scheduler jitter on consecutive slots.
        let seconds = sample.at.duration_since(prev.at).as_secs_f64();
        self.cpu[self.valid] = ticks as f64 / (100_000.0 * seconds * f64::from(sample.logical));
        self.memory[self.valid] = private_bytes as f64 / 1_048_576.0;
        self.valid += 1;
    }

    fn summary(mut self) -> StabilitySummary {
        StabilitySummary {
            valid: self.valid,
            stats: self.stats(),
        }
    }

    fn stats(&mut self) -> Option<Stats> {
        if self.valid != INTERVALS {
            return None;
        }
        let first = self.first?;
        let last = self.previous?;
        // Total ticks divided by actual elapsed capacity is the time-weighted
        // rate. The memory samples are the 600 interval endpoints.
        let elapsed = last.at.duration_since(first.at);
        let ticks = last.ticks?.checked_sub(first.ticks?);
        let cpu = cpu_percent(ticks, elapsed, first.logical)?;
        let memory = self.memory.iter().sum::<f64>() / INTERVALS as f64;
        let stats = |values: &mut [f64; INTERVALS], mean| {
            values.sort_unstable_by(f64::total_cmp);
            [
                mean,
                values[(INTERVALS * 95).div_ceil(100) - 1],
                values[INTERVALS - 1],
            ]
        };
        Some(Stats {
            cpu: stats(&mut self.cpu, cpu),
            memory: stats(&mut self.memory, memory),
            handles: [first.handles?, last.handles?, self.peak],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(epoch: Instant, second: u64) -> Snapshot {
        Snapshot {
            at: epoch + Duration::from_secs(second),
            logical: 2,
            ticks: Some(second * 20_000),
            private_bytes: Some(
                match second {
                    0 => 80,
                    1..=570 => 29,
                    _ => 49,
                } * 1_048_576,
            ),
            handles: Some(match second {
                0 => 40,
                300 => 70,
                _ => 38,
            }),
        }
    }

    impl StabilitySummary {
        // Rounded final-window aggregates only. The earlier pilot self
        // snapshots cover different intervals and are not part of this set.
        pub(crate) fn recorded_34fb7ab() -> Self {
            Self {
                valid: 600,
                stats: Some(Stats {
                    cpu: [0.02344, 0.09826, 0.19655],
                    memory: [10.748, 10.820, 10.820],
                    handles: [342, 342, 344],
                }),
            }
        }

        // For the scripted device loop only. Drive the same warmup and
        // aggregation as the worker without a real process or wall-clock wait.
        pub(crate) fn scripted(elapsed: Duration) -> Self {
            let start = Instant::now();
            let mut window = Window::new(start);
            if let Some(measured) = elapsed.checked_sub(WARMUP) {
                for second in 0..=measured.as_secs().min(INTERVALS as u64) {
                    window.push(sample(start + WARMUP, second));
                }
            }
            window.summary()
        }
    }

    #[test]
    fn one_warmup_then_exactly_600_intervals_with_jitter_and_weighted_cpu() {
        let start = Instant::now();
        let mut window = Window::new(start);
        window.push(sample(start, 119));
        assert_eq!(window.deadline(), Some(start + Duration::from_secs(120)));
        let baseline = start + WARMUP + Duration::from_millis(10);
        window.push(sample(baseline, 0));
        for second in 1..=600 {
            let mut value = sample(baseline, second);
            assert_eq!(window.deadline(), Some(value.at));
            if second % 2 == 1 {
                value.at += Duration::from_millis(100);
            }
            window.push(value);
        }
        assert_eq!(window.deadline(), None);
        window.push(sample(baseline, 601));
        let report = window.summary();
        assert!(report.complete());
        assert_eq!(report.observed(), 600);
        let text = report.to_string();
        assert!(text.contains("CPU%=0.10000/0.11111/0.11111 privateMiB=30.000/29.000/49.000"));
        assert!(text.contains("CPU<=0.1% true private<=30MiB true"));
        assert!(text.contains("start/end/peak=40/38/70 growth=-2"));
    }

    #[test]
    fn observations_above_average_targets_are_still_complete() {
        let start = Instant::now();
        let mut window = Window::new(start);
        for second in 0..=600 {
            let mut value = sample(start + WARMUP, second);
            value.ticks = Some(second * 21_000);
            value.private_bytes = Some(31 * 1_048_576);
            window.push(value);
        }
        let report = window.summary();
        assert!(report.complete());
        assert!(
            report
                .to_string()
                .contains("CPU<=0.1% false private<=30MiB false")
        );
    }

    #[test]
    fn missed_slots_missing_counters_or_topology_changes_never_yield_target_claims() {
        let start = Instant::now();
        for fault in 0..7 {
            let mut window = Window::new(start);
            for second in 0..=601 {
                let mut value = sample(start + WARMUP, second);
                if second == 20 {
                    match fault {
                        0 => continue,
                        1 => value.ticks = None,
                        2 => value.private_bytes = None,
                        3 => value.handles = None,
                        4 => value.logical = 4,
                        5 => value.at += Duration::from_millis(500),
                        _ => value.ticks = Some(1),
                    }
                }
                window.push(value);
            }
            let report = window.summary();
            assert_eq!(report.observed(), if fault == 6 { 599 } else { 598 });
            assert!(!report.complete());
            assert!(report.to_string().ends_with("result=INSUFFICIENT"));
        }
    }

    #[test]
    fn independent_partial_windows_never_join_across_stops() {
        let start = Instant::now();
        for session in [start, start + Duration::from_secs(900)] {
            let mut window = Window::new(session);
            assert_eq!(window.deadline(), Some(session + WARMUP));
            for second in 0..=300 {
                window.push(sample(session + WARMUP, second));
            }
            let report = window.summary();
            assert_eq!(report.observed(), 300);
            assert!(!report.complete());
        }
    }

    #[test]
    fn both_finish_and_drop_interrupt_the_warmup_and_join_the_reader() {
        use std::sync::Arc;
        let owned = Arc::new(());
        for finish in [true, false] {
            let token = owned.clone();
            let meter = StabilityMeter::spawn(move || {
                let _hold = &token;
                unreachable!()
            })
            .unwrap();
            if finish {
                let report: crate::pilot_metrics::StabilitySummary = meter.finish();
                assert!(!report.complete());
                assert_eq!(report.observed(), 0);
            } else {
                drop(meter);
            }
            assert_eq!(Arc::strong_count(&owned), 1);
        }
    }
}

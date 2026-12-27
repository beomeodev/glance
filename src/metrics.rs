//! Reduce one sampling interval to dashboard percentages. No OS queries here.
use std::collections::BTreeMap;

/// Cumulative GetSystemTimes counters in the same units. Kernel includes idle.
#[derive(Clone, Copy)]
pub struct CpuTimes {
    pub kernel: u64,
    pub user: u64,
    pub idle: u64,
}

#[derive(Default)]
pub struct CpuMeter {
    previous: Option<CpuTimes>,
}

impl CpuMeter {
    /// A failed query clears the baseline. A counter reset starts a new interval.
    pub fn observe(&mut self, sample: Option<CpuTimes>) -> Option<f64> {
        let previous = std::mem::replace(&mut self.previous, sample)?;
        let current = sample?;
        let kernel = current.kernel.checked_sub(previous.kernel)?;
        let user = current.user.checked_sub(previous.user)?;
        let idle = current.idle.checked_sub(previous.idle)?;
        let total = kernel.checked_add(user)?;
        if total == 0 || idle > kernel {
            return None;
        }
        Some(100.0 * (total - idle) as f64 / total as f64)
    }
}

/// GlobalMemoryStatusEx dwMemoryLoad, or None on query failure.
pub fn ram_percent(load: Option<u32>) -> Option<f64> {
    load.filter(|&p| p <= 100).map(f64::from)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct GpuEngine {
    pub adapter_luid: u64,
    pub physical: u32,
    pub engine: u32,
}

/// Each item is one process counter for this interval. A disappeared instance
/// contributes None. An empty sample (e.g. PDH unavailable) stays unknown.
pub fn gpu_percent(
    enabled: bool,
    counters: impl IntoIterator<Item = (GpuEngine, Option<f64>)>,
) -> Option<f64> {
    if !enabled {
        return None;
    }
    let mut engines = BTreeMap::new();
    for (engine, sample) in counters {
        if let Some(percent) = sample.filter(|p| (0.0..=100.0).contains(p)) {
            *engines.entry(engine).or_insert(0.0) += percent;
        }
    }
    engines.into_values().reduce(f64::max).map(|p| p.min(100.0))
}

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

#[cfg(any(windows, test))]
impl GpuEngine {
    /// Only the instance in a localized PDH path has the GPU provider's
    /// pid/luid/phys/eng naming convention. Discard process and type labels.
    pub(crate) fn from_counter_path(path: &[u16]) -> Option<Self> {
        fn decimal(value: &str) -> Option<u32> {
            value
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| value.parse().ok())?
        }
        fn half(value: &str) -> Option<u32> {
            let hex = value
                .strip_prefix("0x")
                .or_else(|| value.strip_prefix("0X"))?;
            if hex.len() > 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            u32::from_str_radix(hex, 16).ok()
        }
        let path = String::from_utf16(path).ok()?;
        let (object, counter) = path.rsplit_once('\\')?;
        if counter.is_empty() {
            return None;
        }
        let (_, instance) = object.strip_suffix(')')?.rsplit_once('(')?;
        let (pid, rest) = instance.strip_prefix("pid_")?.split_once("_luid_")?;
        decimal(pid)?;
        let (luid, rest) = rest.split_once("_phys_")?;
        let (high, low) = luid.split_once('_')?;
        let (physical, rest) = rest.split_once("_eng_")?;
        let (engine, kind) = rest.split_once("_engtype_")?;
        if kind.is_empty() {
            return None;
        }
        Some(Self {
            adapter_luid: (u64::from(half(high)?) << 32) | u64::from(half(low)?),
            physical: decimal(physical)?,
            engine: decimal(engine)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(instance: &str) -> Option<GpuEngine> {
        let localized = format!(r"\\PC\GPU 엔진({instance})\사용률");
        GpuEngine::from_counter_path(&localized.encode_utf16().collect::<Vec<_>>())
    }

    #[test]
    fn localized_paths_group_across_processes_but_keep_both_luid_halves_and_engine_ids() {
        let a = parse("pid_42_luid_0x80000001_0x0000ABCD_phys_12_eng_7_engtype_3D").unwrap();
        let b = parse("pid_5_luid_0x80000001_0x0000abcd_phys_12_eng_7_engtype_3D#1").unwrap();
        let c =
            parse("pid_42_luid_0x00000001_0x0000abcd_phys_12_eng_7_engtype_VideoDecode").unwrap();
        assert_eq!(a.adapter_luid, 0x80000001_0000abcd);
        assert_eq!(a.physical, 12);
        assert_eq!(a.engine, 7);
        assert_eq!(
            gpu_percent(true, [(a, Some(14.5)), (b, Some(12.)), (c, Some(23.))]),
            Some(26.5)
        );
    }

    #[test]
    fn malformed_path_never_falls_back_to_adapter_or_engine_zero() {
        for name in [
            "*",
            "_Total",
            "pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_",
            "pid_1_luid_0x0_0x1_phys_0_eng_-1_engtype_3D",
            "pid_x_luid_0x0_0x1_phys_0_eng_0_engtype_3D",
            "pid_1_luid_0x0_0x1_phys_4294967296_eng_0_engtype_3D",
            "pid_1_luid_0x0_0x1_eng_0_engtype_3D",
            "pid_1_luid_0x100000000_0x1_phys_0_eng_0_engtype_3D",
            "pid_1_luid_0x0_0x+1_phys_0_eng_0_engtype_3D",
            "pid_1_luid_0x0_0g1_phys_0_eng_0_engtype_3D",
        ] {
            assert!(parse(name).is_none(), "{name}");
        }
        assert!(GpuEngine::from_counter_path(&[0xd800]).is_none());
    }
}

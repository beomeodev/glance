//! One sampling interval. Drop every PDH handle before opening the keyboard.
//! Each source can fail independently and no process names or IDs escape.
use crate::metrics::{CpuMeter, CpuTimes, GpuEngine, gpu_percent, ram_percent};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::FILETIME,
        System::{
            Performance::{
                PDH_COUNTER_INFO_W, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA,
                PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
                PDH_MAX_COUNTER_PATH, PDH_MORE_DATA, PdhAddCounterW, PdhAddEnglishCounterW,
                PdhCloseQuery, PdhCollectQueryData, PdhExpandWildCardPathW, PdhGetCounterInfoW,
                PdhGetFormattedCounterValue, PdhOpenQueryW, PdhRemoveCounter,
            },
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::GetSystemTimes,
        },
    },
    w,
};

pub(super) struct Sampler {
    cpu: CpuMeter,
    gpu: Option<GpuQuery>,
}

impl Sampler {
    pub(super) fn start() -> Self {
        let gpu = GpuQuery::start();
        let mut cpu = CpuMeter::default();
        cpu.observe(times());
        Self { cpu, gpu }
    }

    pub(super) fn finish(mut self) -> [Option<f64>; 3] {
        [
            self.cpu.observe(times()),
            memory(),
            self.gpu.and_then(GpuQuery::finish),
        ]
    }
}

fn times() -> Option<CpuTimes> {
    let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
    // SAFETY: three distinct FILETIME outputs, read only on success.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Some(CpuTimes {
        kernel: ticks(kernel),
        user: ticks(user),
        idle: ticks(idle),
    })
}

fn memory() -> Option<f64> {
    let mut memory = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: dwLength describes the complete live output buffer.
    let ok = unsafe { GlobalMemoryStatusEx(&mut memory) } != 0;
    ram_percent(ok.then_some(memory.dwMemoryLoad))
}

struct GpuQuery {
    query: PDH_HQUERY,
    counters: Vec<(GpuEngine, PDH_HCOUNTER)>,
}

impl Drop for GpuQuery {
    fn drop(&mut self) {
        // SAFETY: this query owns all its counters, including on early return.
        unsafe { PdhCloseQuery(self.query) };
    }
}

impl GpuQuery {
    fn start() -> Option<Self> {
        let mut query = null_mut();
        // SAFETY: a null data source selects the local live provider.
        if unsafe { PdhOpenQueryW(null(), 0, &mut query) } != 0 {
            return None;
        }
        let mut gpu = Self {
            query,
            counters: Vec::new(),
        };
        let paths = gpu.localized_paths()?;
        for terminated in paths.split_inclusive(|&c| c == 0) {
            let path = terminated.strip_suffix(&[0])?;
            if path.is_empty() {
                break;
            }
            if path.len() >= PDH_MAX_COUNTER_PATH as usize || gpu.counters.len() >= 4096 {
                return None;
            }
            let Some(engine) = GpuEngine::from_counter_path(path) else {
                continue;
            };
            let mut counter = null_mut();
            // SAFETY: each validated NUL-terminated slice lives through the call.
            if unsafe { PdhAddCounterW(query, terminated.as_ptr(), 0, &mut counter) } != 0 {
                return None;
            }
            gpu.counters.push((engine, counter));
        }
        // SAFETY: collect an initial sample on the still-owned query.
        if gpu.counters.is_empty() || unsafe { PdhCollectQueryData(query) } != 0 {
            return None;
        }
        Some(gpu)
    }

    fn localized_paths(&self) -> Option<Vec<u16>> {
        let mut wildcard = null_mut();
        let mut bytes = 0;
        let mut chars = 0;
        // SAFETY: follow the PdhAddEnglishCounterW wildcard procedure. Info
        // uses a byte count and aligned storage. Expanded MULTI_SZ uses UTF-16
        // units. Both buffers stay alive until PDH has finished using them.
        unsafe {
            if PdhAddEnglishCounterW(
                self.query,
                w!(r"\GPU Engine(*)\Utilization Percentage"),
                0,
                &mut wildcard,
            ) != 0
                || PdhGetCounterInfoW(wildcard, false, &mut bytes, null_mut()) != PDH_MORE_DATA
                || !(size_of::<PDH_COUNTER_INFO_W>()..=65_536).contains(&(bytes as usize))
            {
                return None;
            }
            let count = (bytes as usize).div_ceil(size_of::<PDH_COUNTER_INFO_W>());
            let mut info = vec![PDH_COUNTER_INFO_W::default(); count];
            if PdhGetCounterInfoW(wildcard, false, &mut bytes, info.as_mut_ptr()) != 0 {
                return None;
            }
            // The localized path is NUL-terminated in the returned info buffer.
            let full = info[0].szFullPath;
            const LIMIT: u32 = 512 * 1024;
            if full.is_null()
                || PdhExpandWildCardPathW(null(), full, null_mut(), &mut chars, 0) != PDH_MORE_DATA
                || !(2..=LIMIT).contains(&chars)
            {
                return None;
            }
            // Allow modest instance churn between calls, never grow in a loop.
            chars = (chars + chars / 4 + PDH_MAX_COUNTER_PATH).min(LIMIT);
            let mut paths = vec![0u16; chars as usize];
            if PdhExpandWildCardPathW(null(), full, paths.as_mut_ptr(), &mut chars, 0) != 0
                || PdhRemoveCounter(wildcard) != 0
            {
                return None;
            }
            let paths_used = paths.get(..chars as usize)?;
            if !paths_used.ends_with(&[0, 0]) {
                return None;
            }
            paths.truncate(chars as usize);
            Some(paths)
        }
    }

    fn finish(self) -> Option<f64> {
        // SAFETY: query and all counters live until after aggregation.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        gpu_percent(
            true,
            self.counters.iter().map(|&(engine, counter)| {
                let mut value = PDH_FMT_COUNTERVALUE::default();
                // SAFETY: PDH_FMT_DOUBLE selects doubleValue on success. An
                // instance may disappear between samples, so also check CStatus.
                let sample = unsafe {
                    if PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, null_mut(), &mut value)
                        == 0
                        && matches!(value.CStatus, PDH_CSTATUS_NEW_DATA | PDH_CSTATUS_VALID_DATA)
                    {
                        Some(value.Anonymous.doubleValue)
                    } else {
                        None
                    }
                };
                (engine, sample)
            }),
        )
    }
}

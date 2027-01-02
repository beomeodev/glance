//! Sample only Glance, without opening another process or allocating GUI objects.
use crate::settings_cycle::Sample;
use windows_sys::Win32::{
    Foundation::{ERROR_GEN_FAILURE, ERROR_SUCCESS, GetLastError, SetLastError},
    System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2},
        Threading::{
            GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources,
            GetProcessHandleCount,
        },
    },
};

pub(super) fn sample() -> Result<Sample, u32> {
    // SAFETY: the current-process pseudo-handle is borrowed. A zero count is
    // valid, so clear stale errors before each call and inspect immediately.
    let process = unsafe { GetCurrentProcess() };
    let gui = |flags| unsafe {
        SetLastError(ERROR_SUCCESS);
        let count = GetGuiResources(process, flags);
        if count == 0 {
            let error = GetLastError();
            if error != ERROR_SUCCESS {
                return Err(error);
            }
        }
        Ok(count)
    };
    let user = gui(GR_USEROBJECTS)?;
    let gdi = gui(GR_GDIOBJECTS)?;
    let mut handles = 0;
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    let mut memory = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size,
        PrivateWorkingSetSize: usize::MAX,
        ..Default::default()
    };
    // SAFETY: both outputs remain live for their synchronous calls. The
    // memory API accepts an EX2 buffer through the base structure pointer.
    let ok = unsafe {
        if GetProcessHandleCount(process, &mut handles) == 0 {
            return Err(match GetLastError() {
                ERROR_SUCCESS => ERROR_GEN_FAILURE,
                code => code,
            });
        }
        K32GetProcessMemoryInfo(process, (&raw mut memory).cast(), size)
    };
    // Older versions may only return the base fields. PrivateUsage measures
    // commit charge and cannot substitute for the private working set.
    let private_bytes =
        (ok != 0 && memory.cb == size && memory.PrivateWorkingSetSize != usize::MAX)
            .then_some(memory.PrivateWorkingSetSize as u64);
    Ok(Sample {
        user,
        gdi,
        handles,
        private_bytes,
    })
}

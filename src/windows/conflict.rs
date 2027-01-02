//! One read-only process snapshot per check. No process handles or raw results.
use crate::{
    conflict::{BoltBusyContext, BoltControllers, classify},
    properties::Clearance,
};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
};

pub(super) fn scan() -> Clearance {
    scan_with(|image, _| classify(image))
}

pub(super) fn scan_bolt() -> BoltControllers {
    let mut controllers = BoltControllers::default();
    // Keep scanning for simultaneous blockers. Distinguish normal enumeration
    // completion from an incomplete snapshot even after finding a name.
    let result = scan_with(|image, _| {
        controllers.observe(image);
        Clearance::Clear
    });
    if result != Clearance::Clear {
        controllers.mark_incomplete();
    }
    controllers
}

/// An on-demand snapshot after a sharing violation. Do not retain any IDs.
pub(super) fn bolt_busy_context() -> String {
    let mut context = BoltBusyContext::default();
    let current = std::process::id();
    let result = scan_with(|image, pid| {
        context.observe(image, pid == current);
        Clearance::Clear
    });
    context.summary(result == Clearance::Clear)
}

fn scan_with(mut check: impl FnMut(&[u16], u32) -> Clearance) -> Clearance {
    // SAFETY: TH32CS_SNAPPROCESS ignores the process ID. Transfer ownership of
    // the successful snapshot to a single CloseHandle guard on all paths.
    let snapshot = unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if handle == INVALID_HANDLE_VALUE {
            return Clearance::Unknown;
        }
        OwnedHandle::from_raw_handle(handle)
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the snapshot remains live and the full entry is initialized.
    if unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } == 0 {
        return Clearance::Unknown;
    }
    loop {
        let status = check(&entry.szExeFile, entry.th32ProcessID);
        if status != Clearance::Clear {
            return status;
        }
        // SAFETY: same live snapshot and buffer. Only normal end of a nonempty
        // snapshot is a successful scan. Check last error before other calls.
        if unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } == 0 {
            return if unsafe { GetLastError() } == ERROR_NO_MORE_FILES {
                Clearance::Clear
            } else {
                Clearance::Unknown
            };
        }
    }
}

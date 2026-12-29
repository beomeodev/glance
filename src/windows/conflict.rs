//! One read-only process snapshot per check. No process handles or raw results.
use crate::{
    conflict::{classify, classify_bolt},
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
    scan_with(classify)
}

pub(super) fn scan_bolt() -> Clearance {
    scan_with(classify_bolt)
}

fn scan_with(check: fn(&[u16]) -> Clearance) -> Clearance {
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
        let status = check(&entry.szExeFile);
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

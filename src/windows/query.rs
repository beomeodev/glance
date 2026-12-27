//! P2 B never opens an ordinary input collection or enters software mode.
use super::{Endpoint, Snapshot, Stage, capabilities, conflict, io, snapshot};
use crate::{
    bragi::REPORT_LEN,
    probe::{self, BUDGET_MS, Transport},
    properties::{Clearance, candidate},
};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE, GetLastError, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING},
};

#[derive(Debug)]
pub enum ProbeError {
    Enumeration(Stage, u32),
    Reenumeration(Stage, u32),
    Descriptor,
    Controller(Clearance),
    ExclusiveOpen(u32),
    Recheck(u32),
    DeviceChanged,
    Query(probe::Error<io::Error>),
}

fn checked_snapshot(held: Option<(&Endpoint, &OwnedHandle)>) -> Result<Snapshot, ProbeError> {
    let view = snapshot(held).map_err(|(stage, code)| {
        if held.is_some() {
            ProbeError::Reenumeration(stage, code)
        } else {
            ProbeError::Enumeration(stage, code)
        }
    })?;
    if !candidate(&view.collections) || view.commands.len() != 1 {
        return Err(ProbeError::Descriptor);
    }
    let status = conflict::scan();
    if status != Clearance::Clear {
        return Err(ProbeError::Controller(status));
    }
    Ok(view)
}

/// A successful preflight is never cached or used as a grant for a later process.
pub fn preflight() -> Result<(), ProbeError> {
    checked_snapshot(None).map(drop)
}

fn exclusive(endpoint: &Endpoint) -> Result<OwnedHandle, ProbeError> {
    // SAFETY: device_path built a NUL-terminated UTF-16 path. Never change
    // sharing flags or try another interface when the command path is busy.
    let handle = unsafe {
        let raw = CreateFileW(
            endpoint.path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            null_mut(),
        );
        if raw == INVALID_HANDLE_VALUE {
            return Err(ProbeError::ExclusiveOpen(GetLastError()));
        }
        OwnedHandle::from_raw_handle(raw)
    };
    // capabilities also rechecks VID and PID on this exact handle.
    let caps = capabilities(&handle).map_err(ProbeError::Recheck)?;
    if (caps.UsagePage, caps.Usage) != (0xff42, 1)
        || usize::from(caps.InputReportByteLength) != REPORT_LEN
        || usize::from(caps.OutputReportByteLength) != REPORT_LEN
    {
        return Err(ProbeError::DeviceChanged);
    }
    Ok(handle)
}

struct Command {
    handle: io::Session,
    start: Instant,
}

impl Transport for Command {
    type Error = io::Error;
    fn elapsed_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn clearance(&self) -> Clearance {
        conflict::scan()
    }
    fn exchange(&mut self, request: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], Self::Error> {
        io::exchange(
            &mut self.handle,
            request,
            self.start + Duration::from_millis(BUDGET_MS),
        )
    }
}

pub fn properties() -> Result<probe::Info, ProbeError> {
    let before = checked_snapshot(None)?;
    let handle = exclusive(&before.commands[0])?;
    // Re-enumerate with the handle held. Stop on replug, duplicate, access
    // failure, or a different container even when the VID/PID stayed the same.
    let after = checked_snapshot(Some((&before.commands[0], &handle)))?;
    if before.commands != after.commands {
        return Err(ProbeError::DeviceChanged);
    }
    let mut command = Command {
        handle: io::Session::new(handle),
        start: Instant::now(),
    };
    probe::run(&after.collections, &mut command).map_err(ProbeError::Query)
}

//! Shared exclusive access checks for P2 B and C. Only the confirmed P2 C
//! trial can attempt a software mode transition.
use super::{Endpoint, Snapshot, Stage, capabilities, confirm, conflict, console, io, snapshot};
use crate::{
    bragi::REPORT_LEN,
    mode,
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
    Cancelled,
    ConsoleGuard(u32),
    Mode(mode::Error<io::Error>),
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

impl mode::Transport for Command {
    type Error = io::Error;
    fn now_ms(&self) -> u64 {
        self.elapsed_ms()
    }
    fn clearance(&self) -> Clearance {
        let status = conflict::scan();
        if console::interrupted() {
            Clearance::Unknown
        } else {
            status
        }
    }
    fn exchange_until(
        &mut self,
        request: &[u8; REPORT_LEN],
        deadline_ms: u64,
    ) -> Result<[u8; REPORT_LEN], Self::Error> {
        io::exchange(
            &mut self.handle,
            request,
            self.start + Duration::from_millis(deadline_ms),
        )
    }
}

fn open_command() -> Result<(Snapshot, Command), ProbeError> {
    let before = checked_snapshot(None)?;
    let handle = exclusive(&before.commands[0])?;
    // Re-enumerate with the handle held. Stop on replug, duplicate, access
    // failure, or a different container even when the VID/PID stayed the same.
    let after = checked_snapshot(Some((&before.commands[0], &handle)))?;
    if before.commands != after.commands {
        return Err(ProbeError::DeviceChanged);
    }
    let command = Command {
        handle: io::Session::new(handle),
        start: Instant::now(),
    };
    Ok((after, command))
}

pub fn properties() -> Result<probe::Info, ProbeError> {
    let (view, mut command) = open_command()?;
    probe::run(&view.collections, &mut command).map_err(ProbeError::Query)
}

pub fn mode_trial() -> Result<mode::Outcome, ProbeError> {
    if !confirm::confirm_round_trip() {
        return Err(ProbeError::Cancelled);
    }
    let (view, mut command) = open_command()?;
    // Repeat all of B on the very same handle. No GUI, logging or user input
    // is allowed to hold the trial open during the mode switch.
    probe::run(&view.collections, &mut command).map_err(ProbeError::Query)?;
    let guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    let result = mode::round_trip(&mut command);
    drop(guard);
    drop(command);
    if matches!(&result, Err(mode::Error::Restore { .. })) {
        confirm::recovery_warning();
    }
    result.map_err(ProbeError::Mode)
}

pub fn recover() -> Result<mode::Outcome, ProbeError> {
    if !confirm::confirm_recovery() {
        return Err(ProbeError::Cancelled);
    }
    // Recovery requires the same identity, exclusivity and PID checks but
    // cannot depend on optional firmware/layout queries in software mode.
    let (_, mut command) = open_command()?;
    mode::recover(&mut command).map_err(ProbeError::Mode)
}

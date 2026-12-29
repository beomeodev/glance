//! Read C548 metadata first. Only a new, explicit confirmation can open
//! the vendor collections for an exclusive one-shot pairing table query.
use super::{
    Endpoint, Stage, attributes, confirm, conflict, console, io, open_metadata, read_caps,
    visit_hid,
};
use crate::{
    bolt::{self, PID, Summary, VID},
    bolt_device::{self, Report, Role, Status},
    conflict::BoltControllers,
    devices::{Collection, Interface},
};
use std::collections::BTreeMap;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Devices::HumanInterfaceDevice::{
        DEVPKEY_DeviceInterface_HID_ProductId, DEVPKEY_DeviceInterface_HID_VendorId,
    },
    Foundation::{
        ERROR_INVALID_DATA, GENERIC_READ, GENERIC_WRITE, GetLastError, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING},
};

#[derive(Debug)]
pub enum BoltError {
    Enumeration(Stage, u32),
    Changed,
    Controller(BoltControllers),
    Cancelled,
    OpenShort(u32),
    OpenLong(u32),
    Console(u32),
    Io(io::Error),
    Worker,
    Deadline,
    Partial(Summary, Box<BoltError>),
}

pub struct BoltSnapshot {
    report: Report,
    short: Vec<Endpoint>,
    long: Vec<Endpoint>,
}

fn descriptor(handle: &OwnedHandle) -> Result<Interface, u32> {
    if attributes(handle)? != (VID, PID) {
        return Err(ERROR_INVALID_DATA);
    }
    let caps = read_caps(handle)?;
    Ok(Interface {
        mi: None,
        col: None,
        page: caps.UsagePage,
        usage: caps.Usage,
        input_bytes: caps.InputReportByteLength,
        output_bytes: caps.OutputReportByteLength,
    })
}

pub fn enumerate_bolt() -> Result<BoltSnapshot, BoltError> {
    snapshot(&[])
}

fn snapshot(held: &[(&Endpoint, &OwnedHandle)]) -> Result<BoltSnapshot, BoltError> {
    let mut groups = BTreeMap::new();
    let mut rows = Vec::new();
    let mut short = Vec::new();
    let mut long = Vec::new();
    visit_hid(|ids, entry| {
        let (mi, col) = match bolt_device::tags(ids) {
            Some(tags) => tags,
            None if entry.number(&DEVPKEY_DeviceInterface_HID_VendorId) == Some(VID)
                && entry.number(&DEVPKEY_DeviceInterface_HID_ProductId) == Some(PID) =>
            {
                (None, None)
            }
            None => return Ok(()),
        };
        let endpoint = Endpoint {
            path: entry.path()?,
            container: entry.container()?,
        };
        let next = groups.len() + 1;
        let container = *groups.entry(endpoint.container).or_insert(next);
        // Reuse our own exclusive handles during re-enumeration. Never turn
        // a sharing violation from another application into a skipped row.
        let held = held.iter().copied().find(|(e, _)| e.path == endpoint.path);
        let caps = endpoint
            .inspect(held, open_metadata, descriptor)
            .map_err(super::lookup_stage)?;
        let interface = Interface { mi, col, ..caps };
        match Role::of(interface) {
            Some(Role::Short) => short.push(endpoint),
            Some(Role::Long) => long.push(endpoint),
            None => {}
        }
        rows.push(Collection {
            vid: VID,
            pid: PID,
            container,
            interface,
        });
        Ok(())
    })
    .map_err(|(stage, code)| BoltError::Enumeration(stage, code))?;
    Ok(BoltSnapshot {
        report: bolt_device::inspect(&rows),
        short,
        long,
    })
}

fn exclusive(endpoint: &Endpoint, role: Role) -> Result<OwnedHandle, BoltError> {
    let access = match role {
        Role::Short => GENERIC_READ | GENERIC_WRITE,
        Role::Long => GENERIC_READ,
    };
    // SAFETY: a terminated SetupAPI path and a single owner on success.
    // Never fall back to shared access or open the generic mouse for I/O.
    let handle = unsafe {
        let raw = CreateFileW(
            endpoint.path.as_ptr(),
            access,
            0,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            null_mut(),
        );
        if raw == INVALID_HANDLE_VALUE {
            let code = GetLastError();
            return Err(match role {
                Role::Short => BoltError::OpenShort(code),
                Role::Long => BoltError::OpenLong(code),
            });
        }
        OwnedHandle::from_raw_handle(raw)
    };
    if !role.matches(descriptor(&handle).map_err(|_| BoltError::Changed)?) {
        return Err(BoltError::Changed);
    }
    Ok(handle)
}

fn check_controller() -> Result<(), BoltError> {
    conflict::scan_bolt()
        .require_clear()
        .map_err(BoltError::Controller)
}

impl BoltSnapshot {
    pub fn report(&self) -> &Report {
        &self.report
    }

    fn pair(&self) -> Result<(&Endpoint, &Endpoint), BoltError> {
        match (self.short.as_slice(), self.long.as_slice()) {
            ([short], [long])
                if self.report.status == Status::Ready
                    && short.container == long.container
                    && short.path != long.path =>
            {
                Ok((short, long))
            }
            _ => Err(BoltError::Changed),
        }
    }

    pub fn query(self) -> Result<Summary, BoltError> {
        self.pair()?;
        BoltControllers::before_prompt(conflict::scan_bolt, confirm::retry_bolt)
            .map_err(BoltError::Controller)?;
        if !confirm::confirm_bolt_get() {
            return Err(BoltError::Cancelled);
        }
        let _guard = console::Guard::install().map_err(BoltError::Console)?;
        check_controller()?;
        let after = enumerate_bolt()?;
        if after.pair()? != self.pair()? {
            return Err(BoltError::Changed);
        }
        let (a, b) = after.pair()?;
        let short = exclusive(a, Role::Short)?;
        let long = exclusive(b, Role::Long)?;
        let held = snapshot(&[(a, &short), (b, &long)])?;
        if held.pair()? != (a, b) {
            return Err(BoltError::Changed);
        }
        // The worker owns the handles, including while draining canceled I/O.
        // No retry, fallback or subsequent send after a timeout.
        let deadline = Instant::now() + Duration::from_secs(4);
        let (tx, rx) = sync_channel(1);
        std::thread::Builder::new()
            .spawn(move || {
                let mut receiver = Receiver {
                    short,
                    long,
                    deadline,
                };
                let result = bolt::scan(&mut receiver);
                drop(receiver);
                let _ = tx.send(result);
            })
            .map_err(|_| BoltError::Worker)?;
        let result = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|err| match err {
                std::sync::mpsc::RecvTimeoutError::Timeout => BoltError::Deadline,
                std::sync::mpsc::RecvTimeoutError::Disconnected => BoltError::Worker,
            })?;
        result.map_err(|(summary, error)| BoltError::Partial(summary, Box::new(error)))
    }
}

struct Receiver {
    short: OwnedHandle,
    long: OwnedHandle,
    deadline: Instant,
}

impl bolt::Transport for Receiver {
    type Error = BoltError;
    fn exchange(&mut self, request: &[u8; 7]) -> Result<bolt::Reply, BoltError> {
        check_controller()?;
        if console::interrupted() {
            return Err(BoltError::Cancelled);
        }
        let start = Instant::now();
        if start >= self.deadline {
            return Err(BoltError::Deadline);
        }
        let deadline = (start + Duration::from_millis(550)).min(self.deadline);
        let reply =
            io::receiver_get(&self.short, &self.long, request, deadline).map_err(BoltError::Io)?;
        if Instant::now() >= deadline {
            return Err(BoltError::Deadline);
        }
        Ok(reply)
    }
}

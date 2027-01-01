//! Serialized requests on an exclusively opened, overlapped HID command handle.

mod receiver;
pub(super) use receiver::{mouse_get, receiver_get, temporary_button};

use std::fmt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread::JoinHandle;
use std::time::Instant;
use windows_sys::Win32::{
    Devices::HumanInterfaceDevice::HidD_FlushQueue,
    Foundation::{
        ERROR_BAD_LENGTH, ERROR_GEN_FAILURE, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, GetLastError,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Storage::FileSystem::{ReadFile, WriteFile},
    System::{
        IO::{CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED},
        Threading::{CreateEventW, WaitForSingleObject},
    },
};

type Report = [u8; crate::bragi::REPORT_LEN];

/// Keep the worker even when the caller times out before cancellation finishes.
/// Its duplicate holds the device exclusively if the session itself is dropped.
pub(super) struct Session {
    handle: OwnedHandle,
    worker: Option<JoinHandle<()>>,
}

impl Session {
    pub(super) fn new(handle: OwnedHandle) -> Self {
        Self {
            handle,
            worker: None,
        }
    }

    fn drain_previous(&mut self, deadline: Instant) -> Result<(), Error> {
        let Some(worker) = &self.worker else {
            return Ok(());
        };
        // SAFETY: the JoinHandle owns this thread handle for the entire wait.
        // Only thread termination proves the worker has finished draining any
        // canceled I/O. Keep the handle on timeout or failure for future waits.
        match unsafe { WaitForSingleObject(worker.as_raw_handle(), remaining_ms(deadline)) } {
            WAIT_OBJECT_0 => {
                self.worker = None;
                Ok(())
            }
            WAIT_TIMEOUT => Err(Error::Timeout(Phase::Write)),
            _ => Err(Error::System(Phase::Write, unsafe { GetLastError() })),
        }
    }
}

fn remaining_ms(deadline: Instant) -> u32 {
    // Round up to a millisecond. Never pass the INFINITE sentinel.
    deadline
        .saturating_duration_since(Instant::now())
        .as_nanos()
        .div_ceil(1_000_000)
        .min(u128::from(u32::MAX - 1)) as u32
}

// One diagnostic command per process. Count submissions at the single HID
// write site, including immediate failures. Never reset between requests.
static WRITE_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);

/// Process-local attempts, not successful transfers or USB bus observations.
pub fn report_write_attempts() -> usize {
    WRITE_ATTEMPTS.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug)]
pub enum Phase {
    Write,
    Read,
}

#[derive(Debug)]
pub enum Error {
    Flush(u32),
    Timeout(Phase),
    System(Phase, u32),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Flush(code) => write!(f, "Flush (0x{code:08X})"),
            Self::Timeout(phase) => write!(f, "{phase:?} timeout"),
            Self::System(phase, code) => write!(f, "{phase:?} (0x{code:08X})"),
        }
    }
}

pub(super) fn exchange(
    session: &mut Session,
    request: &Report,
    deadline: Instant,
) -> Result<Report, Error> {
    exchange_with(session, request, deadline, true)
}

fn exchange_with(
    session: &mut Session,
    request: &Report,
    deadline: Instant,
    flush_hid: bool,
) -> Result<Report, Error> {
    // A recovery request has its own deadline. Wait here, before spawning
    // anything, so an expired request can never queue a delayed flush/write.
    session.drain_previous(deadline)?;
    if Instant::now() >= deadline {
        return Err(Error::Timeout(Phase::Write));
    }
    let setup_error = |e: std::io::Error| {
        Error::System(
            Phase::Write,
            e.raw_os_error().map_or(ERROR_GEN_FAILURE, |n| n as u32),
        )
    };
    // Duplicate the original file handle, never reopen a possibly replaced device.
    // If the driver defers cancellation, the worker retains all storage and the
    // duplicate until the kernel completes it. Neither timeout path joins it.
    let device = session.handle.try_clone().map_err(setup_error)?;
    let mut packet = *request;
    let (sent, write) = channel();
    let (received, read) = channel();
    let worker = std::thread::Builder::new()
        .spawn(move || {
            if Instant::now() >= deadline {
                let _ = sent.send(Err(Error::Timeout(Phase::Write)));
                return;
            }
            // SAFETY: this is the verified exclusive vendor command handle.
            // GET responses lack a property ID. Clear old reports before each
            // request. A failed flush must never be followed by a write.
            if flush_hid && !unsafe { HidD_FlushQueue(device.as_raw_handle()) } {
                let _ = sent.send(Err(Error::Flush(unsafe { GetLastError() })));
                return;
            }
            let result = transfer(&device, Phase::Write, &mut packet, deadline);
            let ok = result.is_ok();
            if sent.send(result).is_err() || !ok {
                return;
            }
            let mut response = [0u8; crate::bragi::REPORT_LEN];
            let result = transfer(&device, Phase::Read, &mut response, deadline);
            drop(device);
            let _ = received.send(result.map(|()| response));
        })
        .map_err(setup_error)?;
    session.worker = Some(worker);
    wait(write, Phase::Write, deadline)?;
    wait(read, Phase::Read, deadline)
}

fn wait<T>(rx: Receiver<Result<T, Error>>, phase: Phase, deadline: Instant) -> Result<T, Error> {
    let result = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    if Instant::now() >= deadline {
        return Err(Error::Timeout(phase));
    }
    result.map_err(|err| match err {
        RecvTimeoutError::Timeout => Error::Timeout(phase),
        RecvTimeoutError::Disconnected => Error::System(phase, ERROR_GEN_FAILURE),
    })?
}

fn event(phase: Phase) -> Result<OwnedHandle, Error> {
    // SAFETY: an unnamed manual-reset event, initially nonsignaled, owned by
    // this one transfer. OwnedHandle closes it only after completion.
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        return Err(Error::System(phase, unsafe { GetLastError() }));
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(event) })
}

fn transfer(
    device: &OwnedHandle,
    phase: Phase,
    packet: &mut [u8],
    deadline: Instant,
) -> Result<(), Error> {
    let event = event(phase)?;
    let mut state = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..Default::default()
    };
    let op = &raw mut state;
    let raw = device.as_raw_handle();
    let len = packet.len() as u32;
    if Instant::now() >= deadline {
        return Err(Error::Timeout(phase));
    }
    // SAFETY: stable, unique OVERLAPPED and packet storage for this operation.
    // The length matches the array exactly. No buffer access or return between
    // submitting a pending operation and observing its final completion.
    unsafe {
        let started = match phase {
            Phase::Write => {
                WRITE_ATTEMPTS.fetch_add(1, Ordering::Relaxed);
                WriteFile(raw, packet.as_ptr(), len, null_mut(), op)
            }
            Phase::Read => ReadFile(raw, packet.as_mut_ptr(), len, null_mut(), op),
        };
        if started == 0 {
            let code = GetLastError();
            if code != ERROR_IO_PENDING {
                return Err(Error::System(phase, code));
            }
        }
        let ms = remaining_ms(deadline);
        let mut bytes = 0;
        if GetOverlappedResultEx(raw, op, &mut bytes, ms, 0) == 0 {
            let code = GetLastError();
            // CancelIoEx only requests cancellation. Even ERROR_NOT_FOUND
            // can mean a racing completion. Drain on the worker in all cases.
            CancelIoEx(raw, op);
            GetOverlappedResult(raw, op, &mut bytes, 1);
            return Err(match code {
                WAIT_TIMEOUT | ERROR_IO_INCOMPLETE => Error::Timeout(phase),
                _ => Error::System(phase, code),
            });
        }
        if bytes != len {
            return Err(Error::System(phase, ERROR_BAD_LENGTH));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt, time::Duration};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OVERLAPPED,
    };

    #[test]
    fn expired_or_blocked_requests_never_write_and_the_session_can_recover() {
        // A temporary regular file exercises handle duplication, the complete
        // transfer path, and offset zero on each new OVERLAPPED without HID.
        let path = std::env::temp_dir().join(format!("glance-io-{}.tmp", std::process::id()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_OVERLAPPED | FILE_FLAG_DELETE_ON_CLOSE)
            .open(path)
            .unwrap();
        let mut session = Session::new(file.try_clone().unwrap().into());
        let packet = [0x5a; crate::bragi::REPORT_LEN];
        assert!(matches!(
            exchange(&mut session, &packet, Instant::now()),
            Err(Error::Timeout(Phase::Write))
        ));
        // Stand in for a worker still waiting on kernel cancellation. Multiple
        // deadlines must leave that same worker in place and queue no writes.
        let (release, blocked) = channel::<()>();
        session.worker = Some(std::thread::spawn(move || {
            let _ = blocked.recv_timeout(Duration::from_secs(5));
        }));
        let previous = session.worker.as_ref().unwrap().thread().id();
        for _ in 0..2 {
            let deadline = Instant::now() + Duration::from_millis(10);
            assert!(matches!(
                exchange_with(&mut session, &packet, deadline, false),
                Err(Error::Timeout(Phase::Write))
            ));
            assert_eq!(session.worker.as_ref().unwrap().thread().id(), previous);
        }
        assert_eq!(file.metadata().unwrap().len(), 0);
        assert_eq!(report_write_attempts(), 0);
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        assert_eq!(
            exchange_with(&mut session, &packet, deadline, false).unwrap(),
            packet
        );
        assert_eq!(report_write_attempts(), 1);
    }
}

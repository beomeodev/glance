//! P2 E uses only the verified read-only FF42:0002 collection. The command
//! session can restore hardware mode independently of a stalled input driver.
use super::console;
use crate::events::{REPORT_LEN, Summary, WINDOW_MS};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Devices::HumanInterfaceDevice::HidD_FlushQueue,
    Foundation::{
        ERROR_BAD_LENGTH, ERROR_GEN_FAILURE, ERROR_IO_PENDING, GetLastError, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Storage::FileSystem::ReadFile,
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject},
    },
};

type Packet = [u8; REPORT_LEN];
type Update = Result<Option<Packet>, Error>;
const REPORT_LIMIT: usize = 4096;
const CANCEL_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Debug)]
pub enum Error {
    Cancelled,
    NotStarted,
    ReportLimit,
    Setup(u32),
    Flush(u32),
    Read(u32),
}

struct Window {
    deadline: Instant,
    stop: OwnedHandle,
    submitted: AtomicBool,
}

impl Window {
    fn stopped(&self) -> Result<bool, Error> {
        // SAFETY: borrow the stop event for a nonblocking check before I/O.
        match unsafe { WaitForSingleObject(self.stop.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(Instant::now() >= self.deadline),
            _ => Err(Error::Read(unsafe { GetLastError() })),
        }
    }
}

fn event() -> Result<OwnedHandle, Error> {
    // SAFETY: unnamed manual-reset event, initially nonsignaled, owned once.
    let raw = unsafe { CreateEventW(null(), 1, 0, null()) };
    if raw.is_null() {
        return Err(Error::Setup(unsafe { GetLastError() }));
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

pub(super) fn capture(
    handle: &OwnedHandle,
    start: Instant,
    cancelled: impl Fn() -> bool,
) -> Result<Summary, Error> {
    if cancelled() || console::interrupted() {
        return Err(Error::Cancelled);
    }
    let window = Arc::new(Window {
        deadline: start + Duration::from_millis(WINDOW_MS),
        stop: event()?,
        submitted: AtomicBool::new(false),
    });
    let setup =
        |e: std::io::Error| Error::Setup(e.raw_os_error().map_or(ERROR_GEN_FAILURE, |n| n as u32));
    let device = handle.try_clone().map_err(setup)?;
    let worker = Arc::clone(&window);
    // Rendezvous only. Never accumulate a queue of input reports.
    let (sender, incoming) = sync_channel(0);
    std::thread::Builder::new()
        .spawn(move || {
            let result = listen(&device, &worker, &sender);
            let _ = sender.send(result.map(|()| None));
        })
        .map_err(setup)?;
    let result = collect(incoming, start, &window, cancelled);
    // SAFETY: the shared event remains live even if the worker is stuck in
    // ReadFile or draining cancellation. Never join on the restoration path.
    unsafe { SetEvent(window.stop.as_raw_handle()) };
    result
}

fn collect(
    incoming: Receiver<Update>,
    start: Instant,
    window: &Window,
    cancelled: impl Fn() -> bool,
) -> Result<Summary, Error> {
    let mut summary = Summary::default();
    loop {
        let remaining = window.deadline.saturating_duration_since(Instant::now());
        let update = incoming.recv_timeout(remaining.min(CANCEL_INTERVAL));
        if cancelled() || console::interrupted() {
            return Err(Error::Cancelled);
        }
        match update {
            Ok(Err(error)) => return Err(error),
            Err(RecvTimeoutError::Disconnected) => return Err(Error::Read(ERROR_GEN_FAILURE)),
            Ok(Ok(None)) => break,
            _ if Instant::now() >= window.deadline => break,
            Ok(Ok(Some(packet))) => summary.observe(&packet, start.elapsed().as_millis() as u64),
            Err(RecvTimeoutError::Timeout) => continue,
        }
    }
    // A silent collection is valid only after a read was actually submitted.
    if window.submitted.load(Ordering::Acquire) {
        Ok(summary)
    } else {
        Err(Error::NotStarted)
    }
}

fn listen(device: &OwnedHandle, window: &Window, sender: &SyncSender<Update>) -> Result<(), Error> {
    if window.stopped()? {
        return Err(Error::NotStarted);
    }
    // SAFETY: an owned duplicate of the verified input collection only.
    if !unsafe { HidD_FlushQueue(device.as_raw_handle()) } {
        return Err(Error::Flush(unsafe { GetLastError() }));
    }
    let ready = event()?;
    for _ in 0..REPORT_LIMIT {
        let Some(packet) = read(device, window, &ready)? else {
            return Ok(());
        };
        if Instant::now() >= window.deadline || sender.send(Ok(Some(packet))).is_err() {
            return Ok(());
        }
    }
    Err(Error::ReportLimit)
}

fn read(device: &OwnedHandle, window: &Window, ready: &OwnedHandle) -> Update {
    if window.stopped()? {
        return Ok(None);
    }
    let handles = [window.stop.as_raw_handle(), ready.as_raw_handle()];
    let raw = device.as_raw_handle();
    let mut packet = [0; REPORT_LEN];
    let len = packet.len() as u32;
    let mut state = OVERLAPPED {
        hEvent: handles[1],
        ..Default::default()
    };
    let op = &raw mut state;
    let mut bytes = 0;
    // SAFETY: only this worker uses the duplicate, packet and OVERLAPPED.
    // ReadFile resets the completion event. A single read is outstanding at
    // a time, and every pending path drains it before storage can be reused.
    unsafe {
        let pending = ReadFile(raw, packet.as_mut_ptr(), len, null_mut(), op) == 0;
        if pending {
            let code = GetLastError();
            if code != ERROR_IO_PENDING {
                return Err(Error::Read(code));
            }
        }
        window.submitted.store(true, Ordering::Release);
        if pending {
            let ms = window
                .deadline
                .saturating_duration_since(Instant::now())
                .as_nanos()
                .div_ceil(1_000_000)
                .min(u128::from(u32::MAX - 1)) as u32;
            // Stop wins if both events became signaled.
            let status = WaitForMultipleObjects(2, handles.as_ptr(), 0, ms);
            if status != WAIT_OBJECT_0 + 1 {
                let result = match status {
                    WAIT_OBJECT_0 | WAIT_TIMEOUT => Ok(None),
                    _ => Err(Error::Read(GetLastError())),
                };
                // Cancellation can race completion. Even ERROR_NOT_FOUND from
                // CancelIoEx must not free the packet before completion.
                CancelIoEx(raw, op);
                GetOverlappedResult(raw, op, &mut bytes, 1);
                return result;
            }
        }
        if GetOverlappedResult(raw, op, &mut bytes, 1) == 0 {
            return Err(Error::Read(GetLastError()));
        }
    }
    if bytes != len {
        return Err(Error::Read(ERROR_BAD_LENGTH));
    }
    Ok(Some(packet))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OVERLAPPED,
    };

    #[test]
    fn no_input_is_distinct_from_stalled_setup_or_cancellation() {
        let start = Instant::now();
        let window = Window {
            deadline: start,
            stop: event().unwrap(),
            submitted: AtomicBool::new(false),
        };
        let quiet = |cancel| {
            let (_sender, incoming) = sync_channel(0);
            collect(incoming, start, &window, || cancel)
        };
        assert!(matches!(quiet(false), Err(Error::NotStarted)));
        window.submitted.store(true, Ordering::Release);
        assert!(quiet(false).is_ok());
        assert!(matches!(quiet(true), Err(Error::Cancelled)));
    }

    #[test]
    fn regular_file_requires_a_full_report_and_respects_stop() {
        let path = std::env::temp_dir().join(format!("glance-events-{}.tmp", std::process::id()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_OVERLAPPED | FILE_FLAG_DELETE_ON_CLOSE)
            .open(path)
            .unwrap();
        let handle = file.try_clone().unwrap().into();
        let window = Window {
            deadline: Instant::now() + Duration::from_secs(5),
            stop: event().unwrap(),
            submitted: AtomicBool::new(false),
        };
        let ready = event().unwrap();
        file.set_len(REPORT_LEN as u64 - 1).unwrap();
        assert!(matches!(
            read(&handle, &window, &ready),
            Err(Error::Read(ERROR_BAD_LENGTH))
        ));
        file.set_len(REPORT_LEN as u64).unwrap();
        assert!(matches!(read(&handle, &window, &ready), Ok(Some(_))));
        // SAFETY: the window owns this event through the following read.
        unsafe { SetEvent(window.stop.as_raw_handle()) };
        assert!(matches!(read(&handle, &window, &ready), Ok(None)));
    }
}

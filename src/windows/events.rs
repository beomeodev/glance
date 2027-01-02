//! Bounded passive HID reads. P2 E uses the keyboard input collection and
//! P4 uses the already verified long Bolt handle. The worker never writes.
use super::console;
use crate::events::{REPORT_LEN, Summary, WINDOW_MS};
use std::cell::Cell;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Devices::HumanInterfaceDevice::HidD_FlushQueue,
    Foundation::{
        ERROR_BAD_LENGTH, ERROR_GEN_FAILURE, ERROR_IO_PENDING, ERROR_TIMEOUT, GetLastError,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Storage::FileSystem::ReadFile,
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject},
    },
};

type Update<const N: usize> = Result<Option<[u8; N]>, Error>;
const REPORT_LIMIT: usize = 4096;
const CANCEL_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug)]
pub enum Error {
    Cancelled,
    NotStarted,
    ReportLimit,
    PowerNotice(crate::mx_probe::NoticeError),
    Buttons(&'static str),
    NotificationQueue,
    Setup(u32),
    Flush(u32),
    Read(u32),
}

struct Window {
    deadline: Instant,
    stop: OwnedHandle,
    submitted: AtomicBool,
    announced: AtomicUsize,
}

impl Window {
    fn new(deadline: Instant) -> Result<Self, Error> {
        Ok(Self {
            deadline,
            stop: event()?,
            submitted: AtomicBool::new(false),
            announced: AtomicUsize::new(0),
        })
    }

    fn announce<const N: usize>(&self, sender: &SyncSender<Update<N>>, update: Update<N>) -> bool {
        // Publish before the rendezvous. The reader can be blocked sending a
        // release while the guide is inside an endpoint lookup. Include the
        // final status (including failure) in the same sequence.
        self.announced.fetch_add(1, Ordering::Release);
        sender.send(update).is_ok()
    }

    fn pending(&self, consumed: usize) -> bool {
        self.announced.load(Ordering::Acquire) != consumed
    }

    fn check_started(&self) -> Result<(), Error> {
        // A silent collection is valid only after a read was actually submitted.
        if self.submitted.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(Error::NotStarted)
        }
    }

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

const PASSIVE_WAIT: Duration = Duration::from_millis(500);

/// The worker owns the verified long Bolt handle until all I/O has drained.
/// The channel carries only first submission and final status, never reports.
pub(super) struct Passive {
    window: Arc<Window>,
    status: Receiver<Result<(), Error>>,
    completed: Cell<Option<Result<(), Error>>>,
}

impl Passive {
    fn stop(&self) -> Result<(), Error> {
        // SAFETY: the Arc keeps the manual-reset event alive on both threads.
        if unsafe { SetEvent(self.window.stop.as_raw_handle()) } == 0 {
            return Err(Error::Read(unsafe { GetLastError() }));
        }
        Ok(())
    }

    fn wait(&self, timeout: Duration) -> Result<(), Error> {
        self.status.recv_timeout(timeout).map_err(|e| match e {
            RecvTimeoutError::Timeout => Error::Read(ERROR_TIMEOUT),
            RecvTimeoutError::Disconnected => Error::Read(ERROR_GEN_FAILURE),
        })?
    }

    pub(super) fn check(&self) -> Result<(), Error> {
        if let Some(result) = self.completed.get() {
            return result;
        }
        let result = match self.status.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return self.window.check_started(),
            Err(TryRecvError::Disconnected) => Err(Error::Read(ERROR_GEN_FAILURE)),
        };
        self.completed.set(Some(result));
        result
    }

    /// Called after K100 cleanup. Success guarantees the long handle is closed.
    pub(super) fn finish(self) -> Result<(), Error> {
        self.stop()?;
        self.completed
            .get()
            .unwrap_or_else(|| self.wait(PASSIVE_WAIT))
    }
}

impl Drop for Passive {
    fn drop(&mut self) {
        // Never wait for a blocked driver on the keyboard restoration path.
        let _ = self.stop();
    }
}

pub(super) fn passive(
    handle: OwnedHandle,
    deadline: Instant,
    accept: impl FnMut(&[u8; 20]) -> Result<(), Error> + Send + 'static,
) -> Result<Passive, Error> {
    passive_with_stop(handle, deadline, false, false, accept, |_| {})
}

pub(super) fn passive_with_stop(
    handle: OwnedHandle,
    deadline: Instant,
    flush: bool,
    resident: bool,
    mut accept: impl FnMut(&[u8; 20]) -> Result<(), Error> + Send + 'static,
    stopped: impl FnOnce(bool) + Send + 'static,
) -> Result<Passive, Error> {
    if console::interrupted() {
        return Err(Error::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(Error::NotStarted);
    }
    let window = Arc::new(Window::new(deadline)?);
    let worker = Arc::clone(&window);
    let (send, status) = sync_channel(2);
    std::thread::Builder::new()
        .spawn(move || {
            let result = (|| {
                // A passive battery-only session preserves queued power changes.
                // A button trial must discard stale clicks before its first read.
                if flush {
                    flush_queue(&handle)?;
                }
                let ready = event()?;
                let mut started = Some(&send);
                let mut budget = crate::resident::ReportBudget::new(resident, REPORT_LIMIT);
                loop {
                    let Some(packet) = read_notifying(&handle, &worker, &ready, started.take())?
                    else {
                        return worker.check_started();
                    };
                    // A synchronous completion could have raced a stop request.
                    if worker.stopped()? {
                        return Ok(());
                    }
                    if !budget.accept(Instant::now()) {
                        return Err(Error::ReportLimit);
                    }
                    accept(&packet)?;
                    if budget.exhausted() {
                        return Err(Error::ReportLimit);
                    }
                }
            })();
            stopped(result.is_err());
            drop(handle);
            let _ = send.try_send(result);
        })
        .map_err(|e| Error::Setup(e.raw_os_error().map_or(ERROR_GEN_FAILURE, |n| n as u32)))?;
    let reader = Passive {
        window,
        status,
        completed: Cell::new(None),
    };
    reader.wait(
        deadline
            .saturating_duration_since(Instant::now())
            .min(PASSIVE_WAIT),
    )?;
    reader.check()?;
    if console::interrupted() || Instant::now() >= deadline {
        return Err(Error::Cancelled);
    }
    Ok(reader)
}

pub(super) fn capture(
    handle: &OwnedHandle,
    start: Instant,
    cancelled: impl Fn() -> bool,
) -> Result<Summary, Error> {
    let mut summary = Summary::default();
    watch::<REPORT_LEN>(
        handle,
        start,
        Duration::from_millis(WINDOW_MS),
        CANCEL_INTERVAL,
        cancelled,
        |packet, elapsed| {
            summary.observe(packet, elapsed);
            true
        },
    )?;
    Ok(summary)
}

/// Called on the guide's thread. The callback may end a trial immediately
/// on a malformed packet. The worker still drains the pending operation.
pub(super) fn watch<const N: usize>(
    handle: &OwnedHandle,
    start: Instant,
    duration: Duration,
    interval: Duration,
    mut cancelled: impl FnMut() -> bool,
    observe: impl FnMut(&[u8; N], u64) -> bool,
) -> Result<(), Error> {
    if cancelled() || console::interrupted() {
        return Err(Error::Cancelled);
    }
    with_reader(
        handle,
        start + duration,
        |_| false,
        |incoming, window| collect(incoming, start, window, interval, cancelled, observe),
    )
}

/// The first call (None) initializes the guide, with writes disabled. Then
/// deliver an input report or a requested wakeup, whichever comes first.
/// Only confirmed unrelated reports may be ignored by the reader.
/// Return the next absolute wakeup, or None to finish. Check the supplied
/// predicate immediately before writing, after any potentially slow lookup.
pub(super) fn watch_scheduled<const N: usize>(
    handle: &OwnedHandle,
    start: Instant,
    duration: Duration,
    ignore: impl Fn(&[u8; N]) -> bool + Send + 'static,
    mut step: impl FnMut(Option<&[u8; N]>, &dyn Fn() -> bool) -> Option<Instant>,
) -> Result<(), Error> {
    if console::interrupted() {
        return Err(Error::Cancelled);
    }
    let deadline = start + duration;
    if Instant::now() >= deadline {
        return Err(Error::NotStarted);
    }
    let Some(next) = step(None, &|| false) else {
        return Ok(());
    };
    with_reader(handle, deadline, ignore, |incoming, window| {
        collect_scheduled(incoming, window, next, step)
    })
}

fn with_reader<const N: usize>(
    handle: &OwnedHandle,
    deadline: Instant,
    ignore: impl Fn(&[u8; N]) -> bool + Send + 'static,
    consume: impl FnOnce(Receiver<Update<N>>, &Window) -> Result<(), Error>,
) -> Result<(), Error> {
    let window = Arc::new(Window::new(deadline)?);
    let setup =
        |e: std::io::Error| Error::Setup(e.raw_os_error().map_or(ERROR_GEN_FAILURE, |n| n as u32));
    let device = handle.try_clone().map_err(setup)?;
    let worker = Arc::clone(&window);
    // Rendezvous only. Never accumulate a queue of input reports.
    let (sender, incoming) = sync_channel(0);
    std::thread::Builder::new()
        .spawn(move || {
            let result = listen(&device, &worker, &sender, ignore);
            worker.announce(&sender, result.map(|()| None));
        })
        .map_err(setup)?;
    let result = consume(incoming, &window);
    // SAFETY: the shared event remains live even if the worker is stuck in
    // ReadFile or draining cancellation. Never join on the restoration path.
    unsafe { SetEvent(window.stop.as_raw_handle()) };
    result
}

fn collect<const N: usize>(
    incoming: Receiver<Update<N>>,
    start: Instant,
    window: &Window,
    interval: Duration,
    mut cancelled: impl FnMut() -> bool,
    mut observe: impl FnMut(&[u8; N], u64) -> bool,
) -> Result<(), Error> {
    loop {
        let remaining = window.deadline.saturating_duration_since(Instant::now());
        let update = incoming.recv_timeout(remaining.min(interval));
        if cancelled() || console::interrupted() {
            return Err(Error::Cancelled);
        }
        match update {
            Ok(Err(error)) => return Err(error),
            Err(RecvTimeoutError::Disconnected) => return Err(Error::Read(ERROR_GEN_FAILURE)),
            Ok(Ok(None)) => break,
            _ if Instant::now() >= window.deadline => break,
            Ok(Ok(Some(packet))) => {
                if !observe(&packet, start.elapsed().as_millis() as u64) {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => continue,
        }
    }
    window.check_started()
}

fn collect_scheduled<const N: usize>(
    incoming: Receiver<Update<N>>,
    window: &Window,
    mut next: Instant,
    mut step: impl FnMut(Option<&[u8; N]>, &dyn Fn() -> bool) -> Option<Instant>,
) -> Result<(), Error> {
    let mut consumed = 0;
    loop {
        // A sender that already announced its result can be descheduled
        // before send(). Block for it instead of spinning on a past timer.
        let now = Instant::now();
        let wake = if window.pending(consumed) {
            now + CANCEL_INTERVAL
        } else {
            next
        };
        let update =
            incoming.recv_timeout(wake.min(window.deadline).saturating_duration_since(now));
        if console::interrupted() {
            return Err(Error::Cancelled);
        }
        let packet = match update {
            Ok(Err(error)) => return Err(error),
            Err(RecvTimeoutError::Disconnected) => return Err(Error::Read(ERROR_GEN_FAILURE)),
            Ok(Ok(None)) => break,
            _ if Instant::now() >= window.deadline => break,
            Ok(Ok(Some(packet))) => {
                consumed += 1;
                Some(packet)
            }
            Err(RecvTimeoutError::Timeout) => {
                if Instant::now() < next || window.pending(consumed) {
                    continue;
                }
                None
            }
        };
        let current = || {
            window.submitted.load(Ordering::Acquire)
                && !console::interrupted()
                && Instant::now() < window.deadline
                && !window.pending(consumed)
        };
        let Some(wakeup) = step(packet.as_ref(), &current) else {
            break;
        };
        next = wakeup;
    }
    window.check_started()
}

fn flush_queue(device: &OwnedHandle) -> Result<(), Error> {
    // SAFETY: the worker owns the verified HID handle and has no pending read.
    if !unsafe { HidD_FlushQueue(device.as_raw_handle()) } {
        return Err(Error::Flush(unsafe { GetLastError() }));
    }
    Ok(())
}

fn listen<const N: usize>(
    device: &OwnedHandle,
    window: &Window,
    sender: &SyncSender<Update<N>>,
    ignore: impl Fn(&[u8; N]) -> bool,
) -> Result<(), Error> {
    if window.stopped()? {
        return Err(Error::NotStarted);
    }
    flush_queue(device)?;
    let ready = event()?;
    forward_reports(window, sender, ignore, || read(device, window, &ready))
}

fn forward_reports<const N: usize>(
    window: &Window,
    sender: &SyncSender<Update<N>>,
    ignore: impl Fn(&[u8; N]) -> bool,
    mut receive: impl FnMut() -> Update<N>,
) -> Result<(), Error> {
    for _ in 0..REPORT_LIMIT {
        let Some(packet) = receive()? else {
            return Ok(());
        };
        if Instant::now() >= window.deadline {
            return Ok(());
        }
        // Ignore before announcing so these packets cannot invalidate a
        // pending write or delay the next read behind a rendezvous. They
        // still consume the same report and wall-clock budgets.
        if ignore(&packet) {
            continue;
        }
        if !window.announce(sender, Ok(Some(packet))) {
            return Ok(());
        }
    }
    Err(Error::ReportLimit)
}

fn read<const N: usize>(device: &OwnedHandle, window: &Window, ready: &OwnedHandle) -> Update<N> {
    read_notifying(device, window, ready, None)
}

fn read_notifying<const N: usize>(
    device: &OwnedHandle,
    window: &Window,
    ready: &OwnedHandle,
    started: Option<&SyncSender<Result<(), Error>>>,
) -> Update<N> {
    if window.stopped()? {
        return Ok(None);
    }
    let handles = [window.stop.as_raw_handle(), ready.as_raw_handle()];
    let raw = device.as_raw_handle();
    let mut packet = [0; N];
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
        if let Some(sender) = started {
            // Signal only after ReadFile succeeded or returned IO_PENDING.
            // Even when startup timed out, continue through the drain below.
            let _ = sender.try_send(Ok(()));
        }
        if pending {
            let status = loop {
                let ms = window
                    .deadline
                    .saturating_duration_since(Instant::now())
                    .as_nanos()
                    .div_ceil(1_000_000)
                    .min(u128::from(u32::MAX - 1)) as u32;
                // Stop wins if both events became signaled.
                let status = WaitForMultipleObjects(2, handles.as_ptr(), 0, ms);
                if status != WAIT_TIMEOUT || Instant::now() >= window.deadline {
                    break status;
                }
            };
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
    fn passive_check_requires_submission_and_preserves_terminal_errors() {
        for result in [Ok(()), Err(Error::ReportLimit), Err(Error::Read(123))] {
            let window = Arc::new(Window::new(Instant::now() + Duration::from_secs(5)).unwrap());
            let (send, status) = sync_channel(2);
            let reader = Passive {
                window: window.clone(),
                status,
                completed: Cell::new(None),
            };
            assert!(matches!(reader.check(), Err(Error::NotStarted)));
            window.submitted.store(true, Ordering::Release);
            reader.check().unwrap();
            send.try_send(result).unwrap();
            drop(send);
            for observed in [reader.check(), reader.check(), reader.finish()] {
                assert!(matches!(
                    (result, observed),
                    (Ok(()), Ok(()))
                        | (Err(Error::ReportLimit), Err(Error::ReportLimit))
                        | (Err(Error::Read(123)), Err(Error::Read(123)))
                ));
            }
            assert!(window.stopped().unwrap());
        }
    }

    #[test]
    fn passive_reader_releases_the_long_handle_before_reporting_rejection() {
        let path = std::env::temp_dir().join(format!("glance-passive-{}.tmp", std::process::id()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_OVERLAPPED | FILE_FLAG_DELETE_ON_CLOSE)
            .open(&path)
            .unwrap();
        file.set_len(20).unwrap();
        let (send, received) = sync_channel(1);
        let deadline = Instant::now() + Duration::from_secs(5);
        let reader = passive(file.into(), deadline, move |bytes| {
            let _ = send.try_send(*bytes);
            Err(Error::NotificationQueue)
        });
        assert_eq!(
            received.recv_timeout(Duration::from_secs(2)).unwrap(),
            [0; 20]
        );
        // Rejection can win the race with the first post-submission check.
        assert!(matches!(
            reader.and_then(Passive::finish),
            Err(Error::NotificationQueue)
        ));
        assert!(!path.exists());
    }

    #[test]
    fn ignored_packets_do_not_mask_a_release_or_read_error() {
        for fail in [false, true] {
            let window = Window::new(Instant::now() + Duration::from_secs(5)).unwrap();
            window.submitted.store(true, Ordering::Release);
            let (sender, incoming) = sync_channel(4);
            let mut calls = 0;
            let result = collect_scheduled(incoming, &window, Instant::now(), |packet, current| {
                calls += 1;
                if let Some(packet) = packet {
                    assert_eq!(packet, &[0]); // release
                    assert!(current());
                    return None;
                }
                assert_eq!(calls, 1);
                let last = if fail {
                    Err(Error::Read(ERROR_BAD_LENGTH))
                } else {
                    Ok(Some([0]))
                };
                let mut reads = [Ok(Some([1])), Ok(Some([1])), last].into_iter();
                let end = forward_reports(
                    &window,
                    &sender,
                    |packet| packet == &[1],
                    || {
                        let Some(update) = reads.next() else {
                            return Ok(None);
                        };
                        // Nothing may be pending until the last read.
                        assert!(current());
                        update
                    },
                );
                if let Err(error) = end {
                    assert!(window.announce(&sender, Err(error)));
                }
                assert!(!current());
                Some(Instant::now())
            });
            if fail {
                assert!(matches!(result, Err(Error::Read(ERROR_BAD_LENGTH))));
                assert_eq!(calls, 1);
            } else {
                result.unwrap();
                assert_eq!(calls, 2);
            }
        }
    }

    #[test]
    fn ignored_packets_still_consume_the_report_budget() {
        let window = Window::new(Instant::now() + Duration::from_secs(5)).unwrap();
        let (sender, _incoming) = sync_channel(1);
        let mut reads = 0;
        let result = forward_reports(
            &window,
            &sender,
            |_| true,
            || {
                reads += 1;
                Ok(Some([1]))
            },
        );
        assert!(matches!(result, Err(Error::ReportLimit)));
        assert_eq!(reads, REPORT_LIMIT);
        assert!(!window.pending(0));
    }

    #[test]
    fn newly_announced_release_invalidates_a_tick_even_during_a_lookup() {
        let window = Window::new(Instant::now() + Duration::from_secs(5)).unwrap();
        window.submitted.store(true, Ordering::Release);
        // One test-only slot lets the callback simulate the worker publishing
        // an update without relying on relative thread timing.
        let (sender, incoming) = sync_channel(1);
        let mut calls = 0;
        collect_scheduled(incoming, &window, Instant::now(), |packet, current| {
            calls += 1;
            assert!(current());
            match calls {
                1 => {
                    assert!(packet.is_none());
                    assert!(window.announce(&sender, Ok(Some([0]))));
                    assert!(!current());
                    Some(Instant::now())
                }
                2 => {
                    assert_eq!(packet, Some(&[0]));
                    None
                }
                _ => unreachable!(),
            }
        })
        .unwrap();
        assert_eq!(calls, 2);
    }

    #[test]
    fn a_later_error_or_end_prevents_writes_for_the_consumed_report() {
        for fail in [false, true] {
            let window = Window::new(Instant::now() + Duration::from_secs(5)).unwrap();
            window.submitted.store(true, Ordering::Release);
            let (sender, incoming) = sync_channel(2);
            assert!(window.announce(&sender, Ok(Some([1]))));
            let result = if fail {
                Err(Error::ReportLimit)
            } else {
                Ok(None)
            };
            assert!(window.announce(&sender, result));
            let mut calls = 0;
            let result = collect_scheduled(incoming, &window, Instant::now(), |packet, current| {
                calls += 1;
                assert_eq!(packet, Some(&[1]));
                assert!(!current());
                Some(Instant::now())
            });
            assert_eq!(calls, 1);
            if fail {
                assert!(matches!(result, Err(Error::ReportLimit)));
            } else {
                result.unwrap();
            }
        }
    }

    #[test]
    fn disconnected_reader_or_expired_trial_never_dispatches_a_tick() {
        for expired in [false, true] {
            let start = Instant::now();
            let deadline = if expired {
                start
            } else {
                start + Duration::from_secs(5)
            };
            let window = Window::new(deadline).unwrap();
            window.submitted.store(true, Ordering::Release);
            let (sender, incoming) = sync_channel(0);
            let sender = expired.then_some(sender);
            let result = collect_scheduled::<1>(incoming, &window, start, |_, _| unreachable!());
            drop(sender);
            if expired {
                result.unwrap();
            } else {
                assert!(matches!(result, Err(Error::Read(ERROR_GEN_FAILURE))));
            }
        }
    }

    #[test]
    fn no_input_is_distinct_from_stalled_setup_or_cancellation() {
        let start = Instant::now();
        let window = Window::new(start).unwrap();
        let quiet = |cancel| {
            let (_sender, incoming) = sync_channel(0);
            collect::<REPORT_LEN>(
                incoming,
                start,
                &window,
                CANCEL_INTERVAL,
                || cancel,
                |_, _| true,
            )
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
        let window = Window::new(Instant::now() + Duration::from_secs(5)).unwrap();
        let ready = event().unwrap();
        file.set_len(REPORT_LEN as u64 - 1).unwrap();
        assert!(matches!(
            read::<REPORT_LEN>(&handle, &window, &ready),
            Err(Error::Read(ERROR_BAD_LENGTH))
        ));
        file.set_len(REPORT_LEN as u64).unwrap();
        assert!(matches!(
            read::<REPORT_LEN>(&handle, &window, &ready),
            Ok(Some(_))
        ));
        // The MX watch uses a different exact packet size.
        file.set_len(20).unwrap();
        assert!(matches!(read::<20>(&handle, &window, &ready), Ok(Some(_))));
        // SAFETY: the window owns this event through the following read.
        unsafe { SetEvent(window.stop.as_raw_handle()) };
        assert!(matches!(
            read::<REPORT_LEN>(&handle, &window, &ready),
            Ok(None)
        ));
    }
}

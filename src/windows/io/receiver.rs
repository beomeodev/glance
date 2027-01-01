//! One receiver exchange. Success and error arrive on different Windows collections.
use super::*;
use crate::bolt::{self, Reply};
use crate::mx_probe::temporary::{Cleanup, Incoming};
use crate::mx_probe::{Packet, Request};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_DATA, ERROR_OPERATION_ABORTED},
    System::Threading::WaitForMultipleObjects,
};

pub(in crate::windows) fn receiver_get(
    short: &OwnedHandle,
    long: &OwnedHandle,
    request: &[u8; 7],
    deadline: Instant,
    cleanup: Option<&Cleanup>,
) -> Result<Reply, Error> {
    // Restrict the only receiver write site to a read of one pairing record.
    let [0x10, 0xff, 0x83, 0xb5, sub @ 0x51..=0x56, 0, 0] = *request else {
        return Err(Error::System(Phase::Write, ERROR_INVALID_DATA));
    };
    flush(short, long)?;
    let mut packet = *request;
    transfer(short, Phase::Write, &mut packet, deadline)?;
    let response = read_reply(short, long, deadline, cleanup)?;
    Ok(bolt::decode(sub - 0x50, response.bytes()))
}

// The only constructor for Request is the typed read list in mx_probe.
// A long report is sent only through the separately verified long handle.
pub(in crate::windows) fn mouse_get(
    short: &OwnedHandle,
    long: &OwnedHandle,
    request: &mut Request,
    deadline: Instant,
    cleanup: Option<&Cleanup>,
) -> Result<Packet, Error> {
    flush(short, long)?;
    match *request.packet() {
        Packet::Short(mut bytes) => transfer(short, Phase::Write, &mut bytes, deadline)?,
        Packet::Long(mut bytes) => transfer(long, Phase::Write, &mut bytes, deadline)?,
    }
    // Use exactly one bounded filter. During teardown the original verified
    // routing table is available even before the first ping.
    if cleanup.is_some() {
        read_reply(short, long, deadline, cleanup)
    } else {
        request.receive(|| read_reply(short, long, deadline, None))
    }
}

// Separate from the GET-only transport. Only 1B04 functions 2/3 on a
// validated device, with an exact CID allowlist and no mapping or high flags.
pub(in crate::windows) fn temporary_button(
    short: &OwnedHandle,
    long: &OwnedHandle,
    request: &crate::mx_probe::temporary::Command,
    deadline: Instant,
    cleanup: Option<&Cleanup>,
) -> Result<Packet, Error> {
    let cleaning = cleanup.is_some();
    let mut packet = request
        .checked_bytes(cleaning)
        .ok_or(Error::System(Phase::Write, ERROR_INVALID_DATA))?;
    flush(short, long)?;
    if !cleaning && super::super::console::interrupted() {
        return Err(Error::System(Phase::Write, ERROR_OPERATION_ABORTED));
    }
    transfer(long, Phase::Write, &mut packet, deadline)?;
    read_reply(short, long, deadline, cleanup)
}

fn flush(short: &OwnedHandle, long: &OwnedHandle) -> Result<(), Error> {
    for device in [short, long] {
        // SAFETY: both handles are exclusive, with no outstanding reads.
        if !unsafe { HidD_FlushQueue(device.as_raw_handle()) } {
            return Err(Error::Flush(unsafe { GetLastError() }));
        }
    }
    Ok(())
}

fn read_reply(
    short: &OwnedHandle,
    long: &OwnedHandle,
    deadline: Instant,
    cleanup: Option<&Cleanup>,
) -> Result<Packet, Error> {
    Cleanup::receive(
        cleanup,
        || {
            if Instant::now() >= deadline {
                return Err(Error::Timeout(Phase::Read));
            }
            read_collections(short, long, deadline)
        },
        || Error::System(Phase::Read, ERROR_INVALID_DATA),
    )
}

fn read_collections(
    short: &OwnedHandle,
    long: &OwnedHandle,
    deadline: Instant,
) -> Result<Incoming, Error> {
    let a = event(Phase::Read)?;
    let b = event(Phase::Read)?;
    let events = [a.as_raw_handle(), b.as_raw_handle()];
    let devices = [short.as_raw_handle(), long.as_raw_handle()];
    let mut states = events.map(|event| OVERLAPPED {
        hEvent: event,
        ..Default::default()
    });
    let mut small = [0u8; 7];
    let mut large = [0u8; 20];
    let buffers = [small.as_mut_ptr(), large.as_mut_ptr()];
    let lengths = [small.len() as u32, large.len() as u32];
    let ops = [&raw mut states[0], &raw mut states[1]];
    let mut started = 0;
    let mut failure = None;
    let mut completed = [false; 2];

    // SAFETY: event, buffer and OVERLAPPED storage stays live and stationary
    // until both operations are drained. No early returns, even on failure to
    // start the second read. Cancellation is advisory; late success counts.
    unsafe {
        for i in 0..2 {
            if ReadFile(devices[i], buffers[i], lengths[i], null_mut(), ops[i]) == 0 {
                let code = GetLastError();
                if code != ERROR_IO_PENDING {
                    failure = Some(Error::System(Phase::Read, code));
                    break;
                }
            }
            started += 1;
        }
        let winner = if started == 2 {
            let result = WaitForMultipleObjects(2, events.as_ptr(), 0, remaining_ms(deadline));
            match result {
                WAIT_OBJECT_0 => Some(0),
                1 => Some(1),
                WAIT_TIMEOUT => {
                    failure = Some(Error::Timeout(Phase::Read));
                    None
                }
                _ => {
                    failure = Some(Error::System(Phase::Read, GetLastError()));
                    None
                }
            }
        } else {
            None
        };
        for i in 0..started {
            if winner != Some(i) {
                CancelIoEx(devices[i], ops[i]);
            }
        }
        for i in 0..started {
            let mut bytes = 0;
            if GetOverlappedResult(devices[i], ops[i], &mut bytes, 1) == 0 {
                let code = GetLastError();
                if code != ERROR_OPERATION_ABORTED || winner == Some(i) {
                    failure.get_or_insert(Error::System(Phase::Read, code));
                }
            } else if bytes != lengths[i] {
                failure.get_or_insert(Error::System(Phase::Read, ERROR_BAD_LENGTH));
            } else {
                completed[i] = true;
            }
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(Incoming {
        short: completed[0].then_some(small),
        long: completed[1].then_some(large),
    })
}

//! Single, bounded P2 D sequence. Every frame replaces the previous frame.
use crate::{
    bragi::{DecodeError, REPORT_LEN},
    mode,
    properties::Clearance,
    rgb::{self, Step},
};

const SEQUENCE: [Step; 6] = [
    Step::Top3,
    Step::Pad3,
    Step::G1,
    Step::G6,
    Step::Sides,
    Step::Dial,
];
const HOLD_MS: u64 = 1_500;
const TOTAL_MS: u64 = 12_000;
const REQUEST_MS: u64 = 1_000;

pub trait Display: mode::Transport {
    fn wait_ms(&mut self, ms: u64);
}

#[derive(Debug)]
pub enum Failure<E> {
    Timeout,
    Controller(Clearance),
    Transport(E),
    Response(DecodeError),
}

#[derive(Debug)]
pub enum Error<E> {
    Mode(mode::Error<E>),
    Open(Failure<E>),
    Frame(Step, Failure<E>),
    Close {
        frame_error: Option<(Step, Failure<E>)>,
        reason: Failure<E>,
    },
}

fn check<T: Display>(io: &T) -> Result<(), Failure<T::Error>> {
    match io.clearance() {
        Clearance::Clear => Ok(()),
        status => Err(Failure::Controller(status)),
    }
}

fn send<T: Display>(
    io: &mut T,
    request: &[u8; REPORT_LEN],
    end: u64,
) -> Result<(), Failure<T::Error>> {
    let now = io.now_ms();
    let deadline = now.saturating_add(REQUEST_MS).min(end);
    if now >= deadline {
        return Err(Failure::Timeout);
    }
    let response = io
        .exchange_until(request, deadline)
        .map_err(Failure::Transport)?;
    if io.now_ms() >= deadline {
        return Err(Failure::Timeout);
    }
    rgb::check(request, &response).map_err(Failure::Response)
}

fn show<T: Display>(io: &mut T, step: Step, end: u64) -> Result<(), Failure<T::Error>> {
    check(io)?;
    // Never delay closure to finish a dwell after a slow transfer.
    send(io, &rgb::frame(step), end.saturating_sub(HOLD_MS))?;
    io.wait_ms(HOLD_MS);
    if io.now_ms() >= end {
        return Err(Failure::Timeout);
    }
    Ok(())
}

fn sequence<T: Display>(io: &mut T) -> Result<(), Error<T::Error>> {
    let end = io.now_ms().saturating_add(TOTAL_MS);
    check(io).map_err(Error::Open)?;
    send(io, &rgb::open(), end).map_err(Error::Open)?;
    // Only unbind handle 0 after a successful OPEN. Give CLOSE its own budget
    // even on cancellation, a failed frame or expiry. Never retry a frame.
    let frames = SEQUENCE
        .into_iter()
        .try_for_each(|step| show(io, step, end).map_err(|reason| (step, reason)));
    let frames = frames.and_then(|()| check(io).map_err(|reason| (Step::Dial, reason)));
    let close_by = io.now_ms().saturating_add(REQUEST_MS);
    if let Err(reason) = send(io, &rgb::close(), close_by) {
        return Err(Error::Close {
            frame_error: frames.err(),
            reason,
        });
    }
    frames.map_err(|(step, reason)| Error::Frame(step, reason))
}

pub fn run<T: Display>(io: &mut T) -> Result<(), Error<T::Error>> {
    // A failed hardware return takes precedence over any lighting error.
    mode::with_software(io, sequence).map_err(Error::Mode)?
}

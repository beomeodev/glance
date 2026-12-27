//! Bounded P2 D sequence and a separate static lighting observation.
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
pub const STATIC_MS: u64 = 75_000;

pub trait Display: mode::Transport {
    fn wait_ms(&mut self, ms: u64);
}

#[derive(Debug)]
pub enum Failure<E> {
    Cancelled,
    Timeout,
    Controller(Clearance),
    Transport(E),
    Response(DecodeError),
}

impl<E> From<mode::Error<E>> for Error<E> {
    fn from(error: mode::Error<E>) -> Self {
        Self::Mode(error)
    }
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
    close(io, frames)
}

fn close<T: Display>(
    io: &mut T,
    frames: Result<(), (Step, Failure<T::Error>)>,
) -> Result<(), Error<T::Error>> {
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

pub trait HoldGuide {
    fn begin(&self) -> bool;
    fn cancelled(&self) -> bool;
}

#[derive(Debug)]
pub struct Hold {
    pub elapsed_ms: u64,
    pub stopped: bool,
    pub already_hardware: bool,
}

impl Hold {
    pub fn expected_attempts(&self) -> usize {
        // Properties, entry, OPEN + frame, post-hold mode read. Only a
        // still-active session needs CLOSE + hardware SET and GET.
        let through_readback = 3 + 4 + 2 + 1;
        through_readback + if self.already_hardware { 0 } else { 3 }
    }
}

fn single_frame<T: Display>(io: &mut T, guide: &impl HoldGuide) -> Result<(), Error<T::Error>> {
    let end = io.now_ms().saturating_add(2 * REQUEST_MS);
    check(io).map_err(Error::Open)?;
    if guide.cancelled() {
        return Err(Error::Open(Failure::Cancelled));
    }
    send(io, &rgb::open(), end).map_err(Error::Open)?;
    let frame = check(io).and_then(|()| {
        if guide.cancelled() {
            return Err(Failure::Cancelled);
        }
        send(io, &rgb::frame(Step::G1), end)
    });
    if let Err(reason) = frame {
        return close(io, Err((Step::G1, reason)));
    }
    Ok(())
}

/// No HID calls while the frame is held. The 200ms bound is for local
/// cancellation only. A monotonic deadline prevents scheduler drift.
fn observe<T: Display>(io: &mut T, guide: &impl HoldGuide) -> Result<Hold, Failure<T::Error>> {
    let start = io.now_ms();
    let started = guide.begin();
    let mut next_check = 5_000;
    loop {
        let elapsed_ms = io.now_ms().saturating_sub(start);
        let stopped = !started || guide.cancelled();
        if elapsed_ms >= STATIC_MS + REQUEST_MS {
            return Err(Failure::Timeout);
        }
        if !stopped && elapsed_ms >= next_check {
            check(io)?;
            next_check = elapsed_ms + 5_000;
            continue;
        }
        if stopped || elapsed_ms >= STATIC_MS {
            return Ok(Hold {
                elapsed_ms,
                stopped,
                already_hardware: false,
            });
        }
        io.wait_ms((STATIC_MS - elapsed_ms).min(200));
    }
}

pub fn hold<T: Display>(io: &mut T, guide: &impl HoldGuide) -> Result<Hold, Error<T::Error>> {
    // Preserve cancellation, oversleep or conflict until the independent
    // mode check and all applicable cleanup have run on the same session.
    let (observed, already_hardware) = mode::with_idle_readback(
        io,
        || guide.cancelled(),
        |io| {
            single_frame(io, guide)?;
            Ok(observe(io, guide))
        },
        |io| close(io, Ok(())),
    )?;
    let mut result = observed.map_err(|reason| Error::Frame(Step::G1, reason))?;
    result.already_hardware = already_hardware;
    Ok(result)
}

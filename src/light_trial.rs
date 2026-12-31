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
pub(crate) const REQUEST_MS: u64 = 1_000;
pub const STATIC_MS: u64 = 75_000;
pub const CHECKPOINTS_MS: [u64; 3] = [24_000, 48_000, 72_000];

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

pub(crate) fn check<T: mode::Transport>(io: &T) -> Result<(), Failure<T::Error>> {
    match io.clearance() {
        Clearance::Clear => Ok(()),
        status => Err(Failure::Controller(status)),
    }
}

pub(crate) fn send<T: mode::Transport>(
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

pub(crate) fn close<T: Display>(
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
    /// Successful intermediate Software replies, excluding the terminal read.
    pub software_checks: usize,
}

impl Hold {
    pub fn expected_attempts(&self) -> usize {
        // Properties, entry, OPEN + frame, post-hold mode read. Only a
        // still-active session needs CLOSE + hardware SET and GET.
        let through_readback = 3 + 4 + 2 + self.software_checks + 1;
        through_readback + if self.already_hardware { 0 } else { 3 }
    }
}

pub(crate) fn single_frame<T: Display>(
    io: &mut T,
    guide: &impl HoldGuide,
) -> Result<(), Error<T::Error>> {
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

struct Observation {
    start: u64,
    started: bool,
    next_scan: u64,
}

/// Deadlines are relative to the single frame ACK. A late wake must never
/// replay several missed reads or stretch the 75-second observation.
fn observe<T: Display>(
    io: &mut T,
    guide: &impl HoldGuide,
    state: &mut Observation,
    software_checks: usize,
    due: u64,
) -> mode::IdleRead<Result<Hold, Failure<T::Error>>> {
    use mode::IdleRead::{Checkpoint, Terminal};
    loop {
        let mut elapsed_ms = io.now_ms().saturating_sub(state.start);
        let mut stopped = !state.started || guide.cancelled();
        // Check for another controller before a scheduled request. Include
        // the scan in the time budget and honor cancellation during the scan.
        if !stopped && (elapsed_ms >= state.next_scan || elapsed_ms >= due) {
            if let Err(reason) = check(io) {
                return Terminal(Err(reason));
            }
            elapsed_ms = io.now_ms().saturating_sub(state.start);
            stopped = guide.cancelled();
            state.next_scan = elapsed_ms.saturating_add(5_000);
        }
        if elapsed_ms >= due + REQUEST_MS {
            return Terminal(Err(Failure::Timeout));
        }
        if stopped || elapsed_ms >= due {
            let sample = Ok(Hold {
                elapsed_ms,
                stopped,
                already_hardware: false,
                software_checks,
            });
            return if stopped || due == STATIC_MS {
                Terminal(sample)
            } else {
                Checkpoint(sample)
            };
        }
        io.wait_ms((due - elapsed_ms).min(200));
    }
}

/// Baseline with no HID requests between the frame and final mode read.
pub fn hold<T: Display>(io: &mut T, guide: &impl HoldGuide) -> Result<Hold, Error<T::Error>> {
    observe_frame(io, guide, &[])
}

/// Compare the same frame and duration, adding only known GET_MODE requests.
pub fn hold_with_checks<T: Display>(
    io: &mut T,
    guide: &impl HoldGuide,
) -> Result<Hold, Error<T::Error>> {
    observe_frame(io, guide, &CHECKPOINTS_MS)
}

fn observe_frame<T: Display>(
    io: &mut T,
    guide: &impl HoldGuide,
    schedule: &[u64],
) -> Result<Hold, Error<T::Error>> {
    let (observed, already_hardware) = mode::with_idle_readback(
        io,
        || guide.cancelled(),
        |io| {
            single_frame(io, guide)?;
            Ok(Observation {
                start: io.now_ms(),
                started: guide.begin(),
                next_scan: 5_000,
            })
        },
        |io, state, checks| {
            let due = schedule.get(checks).copied().unwrap_or(STATIC_MS);
            observe(io, guide, state, checks, due)
        },
        |io| close(io, Ok(())),
    )?;
    let mut result = observed.map_err(|reason| Error::Frame(Step::G1, reason))?;
    result.already_hardware = already_hardware;
    Ok(result)
}

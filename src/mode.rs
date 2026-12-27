//! P2 C/D mode transitions. No other settings, profile writes or key mappings.
//! The adapter owns one exclusive session and serializes all I/O, including
//! cancellation. Deadlines are absolute milliseconds from its monotonic clock.
use crate::{
    bragi::{self, DecodeError, REPORT_LEN},
    devices::K100_OPX,
    properties::{Clearance, Property},
};

const GET: u8 = 2;
const SET: u8 = 1;
const OPERATING_MODE: u8 = 3;
const STEP_MS: u64 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Hardware = 1,
    Software = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    RoundTrip,
    AlreadyHardware,
    Recovered,
}

#[derive(Debug)]
pub enum Failure<E> {
    Controller(Clearance),
    Timeout,
    Transport(E),
    Response(DecodeError),
    WrongProduct,
    UnknownMode,
    NotHardware,
    NotSoftware,
    UnexpectedAck,
}

#[derive(Debug)]
pub enum Error<E> {
    BeforeChange(Failure<E>),
    /// The transition failed, but the return to hardware was acknowledged and read back.
    Entry(Failure<E>),
    /// At least one of the restoration checks failed. Require manual inspection.
    Restore {
        entry: Option<Failure<E>>,
        set: Option<Failure<E>>,
        verify: Option<Failure<E>>,
    },
}

pub trait Transport {
    type Error;
    fn now_ms(&self) -> u64;
    fn clearance(&self) -> Clearance;
    fn exchange_until(
        &mut self,
        request: &[u8; REPORT_LEN],
        deadline_ms: u64,
    ) -> Result<[u8; REPORT_LEN], Self::Error>;
}

fn clear<T: Transport>(io: &T) -> Result<(), Failure<T::Error>> {
    match io.clearance() {
        Clearance::Clear => Ok(()),
        status => Err(Failure::Controller(status)),
    }
}

fn exchange<T: Transport>(
    io: &mut T,
    request: &[u8; REPORT_LEN],
    deadline: u64,
) -> Result<u32, Failure<T::Error>> {
    if io.now_ms() >= deadline {
        return Err(Failure::Timeout);
    }
    let report = io
        .exchange_until(request, deadline)
        .map_err(Failure::Transport)?;
    if io.now_ms() >= deadline {
        return Err(Failure::Timeout);
    }
    bragi::response_word(request[2], &report).map_err(Failure::Response)
}

fn read_mode<T: Transport>(io: &mut T, deadline: u64) -> Result<Mode, Failure<T::Error>> {
    let mut request = [0; REPORT_LEN];
    request[..4].copy_from_slice(&[0, 8, GET, OPERATING_MODE]);
    match exchange(io, &request, deadline)? {
        1 => Ok(Mode::Hardware),
        2 => Ok(Mode::Software),
        _ => Err(Failure::UnknownMode),
    }
}

fn set_mode<T: Transport>(io: &mut T, mode: Mode, deadline: u64) -> Result<(), Failure<T::Error>> {
    let mut request = [0; REPORT_LEN];
    request[..6].copy_from_slice(&[0, 8, SET, OPERATING_MODE, 0, mode as u8]);
    match exchange(io, &request, deadline)? {
        0 => Ok(()),
        _ => Err(Failure::UnexpectedAck),
    }
}

fn initial<T: Transport>(io: &mut T) -> Result<Mode, Failure<T::Error>> {
    // A layout GET can also return 1. Separate it from mode with a fresh PID
    // check on this handle. Never trust an observation from an earlier process.
    let deadline = io.now_ms().saturating_add(2 * STEP_MS);
    clear(io)?;
    let pid = exchange(io, &bragi::request(Property::ProductId), deadline)?;
    if pid != u32::from(K100_OPX) {
        return Err(Failure::WrongProduct);
    }
    clear(io)?;
    let mode = read_mode(io, deadline)?;
    clear(io)?;
    if io.now_ms() >= deadline {
        return Err(Failure::Timeout);
    }
    Ok(mode)
}

fn restore<T: Transport, R>(
    io: &mut T,
    result: Result<R, Failure<T::Error>>,
) -> Result<R, Error<T::Error>> {
    // Reserve independent time for both operations even if the entry or its
    // acknowledgement timed out. Never open another device to do this.
    let deadline = io.now_ms().saturating_add(STEP_MS);
    let set = set_mode(io, Mode::Hardware, deadline).err();
    let deadline = io.now_ms().saturating_add(STEP_MS);
    let verify = match read_mode(io, deadline) {
        Ok(Mode::Hardware) => None,
        Ok(Mode::Software) => Some(Failure::NotHardware),
        Err(error) => Some(error),
    };
    if set.is_some() || verify.is_some() {
        return Err(Error::Restore {
            entry: result.err(),
            set,
            verify,
        });
    }
    result.map_err(Error::Entry)
}

pub fn round_trip<T: Transport>(io: &mut T) -> Result<Outcome, Error<T::Error>> {
    with_software(io, |_| Outcome::RoundTrip)
}

/// Only the two fixed trials in this crate can run between the confirmed
/// transition and the mandatory return. No UI or arbitrary user callbacks.
pub(crate) fn with_software<T: Transport, R>(
    io: &mut T,
    trial: impl FnOnce(&mut T) -> R,
) -> Result<R, Error<T::Error>> {
    if initial(io).map_err(Error::BeforeChange)? != Mode::Hardware {
        return Err(Error::BeforeChange(Failure::NotHardware));
    }
    let deadline = io.now_ms().saturating_add(STEP_MS);
    // Do not propagate an error or call the UI between SET and restore.
    // Missing ACKs cannot tell us whether the device changed modes.
    let entry =
        set_mode(io, Mode::Software, deadline).and_then(|()| match read_mode(io, deadline)? {
            Mode::Software => Ok(()),
            Mode::Hardware => Err(Failure::NotSoftware),
        });
    let result = entry.map(|()| trial(io));
    restore(io, result)
}

/// Separate, user-confirmed recovery after a failed Glance trial. Never enter
/// software mode, and never SET when already in hardware mode.
pub fn recover<T: Transport>(io: &mut T) -> Result<Outcome, Error<T::Error>> {
    if initial(io).map_err(Error::BeforeChange)? == Mode::Hardware {
        return Ok(Outcome::AlreadyHardware);
    }
    restore(io, Ok(Outcome::Recovered))
}

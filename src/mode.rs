//! P2 mode transitions. No other settings, profile writes or key mappings.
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
    Cancelled,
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
    /// Could not read the mode after a quiet interval. Hardware return verified.
    IdleReadback(Failure<E>),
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

/// Only fixed trials in this crate can run between the confirmed transition
/// and the mandatory return. No blocking prompts or user callbacks.
pub(crate) fn with_software<T: Transport, R>(
    io: &mut T,
    trial: impl FnOnce(&mut T) -> R,
) -> Result<R, Error<T::Error>> {
    with_software_unless_cancelled(io, || false, trial)
}

/// Check the UI after the potentially slow identity and mode queries.
/// Once entry has been attempted, cancellation must never suppress recovery.
pub(crate) fn with_software_unless_cancelled<T: Transport, R>(
    io: &mut T,
    cancelled: impl FnOnce() -> bool,
    trial: impl FnOnce(&mut T) -> R,
) -> Result<R, Error<T::Error>> {
    enter(io, cancelled)?;
    let result = trial(io);
    restore(io, Ok(result))
}

fn enter<T: Transport>(
    io: &mut T,
    cancelled: impl FnOnce() -> bool,
) -> Result<(), Error<T::Error>> {
    if initial(io).map_err(Error::BeforeChange)? != Mode::Hardware {
        return Err(Error::BeforeChange(Failure::NotHardware));
    }
    if cancelled() {
        return Err(Error::BeforeChange(Failure::Cancelled));
    }
    let deadline = io.now_ms().saturating_add(STEP_MS);
    // Do not propagate an error or wait for UI between SET and restore.
    // Missing ACKs cannot tell us whether the device changed modes.
    let entry =
        set_mode(io, Mode::Software, deadline).and_then(|()| match read_mode(io, deadline)? {
            Mode::Software => Ok(()),
            Mode::Hardware => Err(Failure::NotSoftware),
        });
    match entry {
        Ok(()) => Ok(()),
        Err(reason) => restore(io, Err(reason)),
    }
}

/// Both cases require a fresh mode read. Only an intermediate Software
/// reply authorizes continuing the observation.
pub(crate) enum IdleRead<R> {
    Checkpoint(R),
    Terminal(R),
}

/// An idle firmware timeout can invalidate a lighting handle. Never re-enter
/// software mode or acquire a new handle. Stop at the first Hardware reply.
pub(crate) fn with_idle_readback<T: Transport, S, R, E: From<Error<T::Error>>>(
    io: &mut T,
    cancelled: impl FnOnce() -> bool,
    prepare: impl FnOnce(&mut T) -> Result<S, E>,
    wait: impl Fn(&mut T, &mut S, usize) -> IdleRead<R>,
    release: impl FnOnce(&mut T) -> Result<(), E>,
) -> Result<(R, bool), E> {
    enter(io, cancelled)?;
    let mut state = match prepare(io) {
        Ok(value) => value,
        Err(error) => {
            // The trial failed before entering the quiet interval.
            restore(io, Ok(()))?;
            return Err(error);
        }
    };
    let mut software_checks = 0;
    loop {
        let next = wait(io, &mut state, software_checks);
        let deadline = io.now_ms().saturating_add(STEP_MS);
        match (read_mode(io, deadline), next) {
            (Ok(Mode::Hardware), IdleRead::Checkpoint(value) | IdleRead::Terminal(value)) => {
                return Ok((value, true));
            }
            (Ok(Mode::Software), IdleRead::Checkpoint(_)) => software_checks += 1,
            (Ok(Mode::Software), IdleRead::Terminal(value)) => {
                let released = release(io);
                restore(io, Ok(()))?;
                released?;
                return Ok((value, false));
            }
            (Err(reason), _) => {
                // Never CLOSE a handle whose ownership is now uncertain.
                restore(io, Ok(()))?;
                return Err(Error::IdleReadback(reason).into());
            }
        }
    }
}

/// Separate, user-confirmed recovery after a failed Glance trial. Never enter
/// software mode, and never SET when already in hardware mode.
pub fn recover<T: Transport>(io: &mut T) -> Result<Outcome, Error<T::Error>> {
    if initial(io).map_err(Error::BeforeChange)? == Mode::Hardware {
        return Ok(Outcome::AlreadyHardware);
    }
    restore(io, Ok(Outcome::Recovered))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::WINDOW_MS;

    #[derive(Default)]
    struct Device {
        now: u64,
        commands: usize,
        fail_restore: bool,
    }

    impl Transport for Device {
        type Error = ();
        fn now_ms(&self) -> u64 {
            self.now
        }
        fn clearance(&self) -> Clearance {
            Clearance::Clear
        }
        fn exchange_until(
            &mut self,
            request: &[u8; REPORT_LEN],
            deadline: u64,
        ) -> Result<[u8; REPORT_LEN], ()> {
            assert!(deadline > self.now);
            let (op, property, value, reply) = [
                (GET, 0x12, 0, K100_OPX),
                (GET, 3, 0, 1),
                (SET, 3, 2, 0),
                (GET, 3, 0, 2),
                (SET, 3, 1, 0),
                (GET, 3, 0, 1),
            ][self.commands];
            self.commands += 1;
            assert_eq!(request[..6], [0, 8, op, property, 0, value]);
            if self.fail_restore && self.commands == 5 {
                return Err(());
            }
            let mut response = [0; REPORT_LEN];
            response[2] = op;
            response[4..6].copy_from_slice(&reply.to_le_bytes());
            Ok(response)
        }
    }

    #[test]
    fn stop_during_initial_checks_prevents_any_mode_write() {
        let mut io = Device::default();
        let result = with_software_unless_cancelled(&mut io, || true, |_| panic!("started"));
        assert!(matches!(
            result,
            Err(Error::BeforeChange(Failure::Cancelled))
        ));
        assert_eq!(io.commands, 2);
    }

    #[test]
    fn capture_error_still_returns_and_failed_recovery_takes_priority() {
        for fail_restore in [false, true] {
            let mut io = Device {
                fail_restore,
                ..Default::default()
            };
            let result = with_software_unless_cancelled(
                &mut io,
                || false,
                |device| {
                    assert_eq!(device.commands, 4);
                    device.now += WINDOW_MS;
                    Err::<(), _>("capture stopped")
                },
            );
            assert_eq!(io.commands, 6);
            if fail_restore {
                assert!(matches!(result, Err(Error::Restore { set: Some(_), .. })));
            } else {
                assert!(matches!(result, Ok(Err("capture stopped"))));
            }
        }
    }
}

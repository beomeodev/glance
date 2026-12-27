use std::collections::VecDeque;

use glance::{
    mode::{Error, Outcome, Transport, recover, round_trip},
    properties::Clearance,
};

#[derive(Clone, Copy)]
enum Reply {
    Get(u32),
    LateGet(u32),
    Ack,
    Corrupt(usize, u8),
    Failure,
    Timeout,
}
use Reply::*;

type Step = ([u8; 6], Reply);
const PID: Step = ([0, 8, 2, 0x12, 0, 0], Get(0x1b7c));
const MODE: [u8; 6] = [0, 8, 2, 3, 0, 0];
const HW: Step = (MODE, Get(1));
const SW: Step = (MODE, Get(2));
const ENTER: Step = ([0, 8, 1, 3, 0, 2], Ack);
const RESTORE: Step = ([0, 8, 1, 3, 0, 1], Ack);

struct Fake {
    steps: VecDeque<Step>,
    now: u64,
    clearance_at_end: Clearance,
}

impl Fake {
    fn new<const N: usize>(steps: [Step; N]) -> Self {
        Self {
            steps: steps.into(),
            now: 123,
            clearance_at_end: Clearance::Clear,
        }
    }

    fn run<E>(mut self, operation: fn(&mut Self) -> Result<Outcome, E>) -> Result<Outcome, E> {
        let result = operation(&mut self);
        assert!(self.steps.is_empty(), "missing expected exchanges");
        result
    }
}

impl Transport for Fake {
    type Error = ();

    fn now_ms(&self) -> u64 {
        self.now
    }

    fn clearance(&self) -> Clearance {
        if self.steps.is_empty() {
            self.clearance_at_end
        } else {
            Clearance::Clear
        }
    }

    fn exchange_until(&mut self, request: &[u8; 1025], deadline_ms: u64) -> Result<[u8; 1025], ()> {
        let (expected, reply) = self.steps.pop_front().expect("unexpected exchange");
        assert_eq!(request[..6], expected);
        assert!(request[6..].iter().all(|&b| b == 0));
        assert!(deadline_ms > self.now, "expired budget reused");
        self.now += 1;
        let mut report = [0; 1025];
        match reply {
            Get(value) | LateGet(value) => {
                if matches!(reply, LateGet(_)) {
                    self.now = deadline_ms;
                }
                report[2] = 2;
                report[4..8].copy_from_slice(&value.to_le_bytes());
            }
            Ack => report[2] = 1,
            Corrupt(offset, byte) => {
                report[2] = request[2];
                report[4] = u8::from(request[2] == 2);
                report[offset] = byte;
            }
            Failure => return Err(()),
            Timeout => {
                self.now = deadline_ms;
                return Err(());
            }
        }
        Ok(report)
    }
}

#[test]
fn one_round_trip_requires_both_readbacks() {
    let io = Fake::new([PID, HW, ENTER, SW, RESTORE, HW]);
    assert!(matches!(io.run(round_trip), Ok(Outcome::RoundTrip)));
}

#[test]
fn neither_operation_writes_on_wrong_pid_or_invalid_mode() {
    for operation in [round_trip::<Fake>, recover::<Fake>] {
        for pid in [0x1bc5, 0x11b7c] {
            assert!(Fake::new([(PID.0, Get(pid))]).run(operation).is_err());
        }
        for bad in [
            Get(0),
            Get(3),
            Get(0x101),
            Get(0x1b7c),
            LateGet(1),
            Ack,
            Corrupt(3, 1),
            Corrupt(1024, 1),
        ] {
            assert!(Fake::new([PID, (MODE, bad)]).run(operation).is_err());
        }
    }
    assert!(Fake::new([PID, SW]).run(round_trip).is_err());
}

#[test]
fn conflict_or_unknown_clearance_blocks_entry_even_after_reads() {
    for clearance in [Clearance::Conflict, Clearance::Unknown] {
        for mut io in [Fake::new([]), Fake::new([PID]), Fake::new([PID, HW])] {
            io.clearance_at_end = clearance;
            assert!(io.run(round_trip).is_err());
        }
    }
}

#[test]
fn failed_entry_still_restores_and_verifies_without_hiding_the_error() {
    for bad in [Failure, Timeout, Get(1), Corrupt(3, 1), Corrupt(4, 1)] {
        let io = Fake::new([PID, HW, (ENTER.0, bad), RESTORE, HW]);
        assert!(matches!(io.run(round_trip), Err(Error::Entry(_))));
    }
    for bad in [Failure, Timeout, LateGet(2), Get(1), Ack] {
        let io = Fake::new([PID, HW, ENTER, (MODE, bad), RESTORE, HW]);
        assert!(matches!(io.run(round_trip), Err(Error::Entry(_))));
    }
}

#[test]
fn restoration_needs_a_valid_ack_and_hardware_readback() {
    for bad in [Failure, Timeout, Corrupt(3, 1), Get(1)] {
        let io = Fake::new([PID, HW, ENTER, SW, (RESTORE.0, bad), HW]);
        assert!(matches!(
            io.run(round_trip),
            Err(Error::Restore { set: Some(_), .. })
        ));
    }
    for bad in [Get(2), Failure, Timeout, LateGet(1), Ack] {
        let io = Fake::new([PID, HW, ENTER, SW, RESTORE, (MODE, bad)]);
        assert!(matches!(
            io.run(round_trip),
            Err(Error::Restore {
                verify: Some(_),
                ..
            })
        ));
    }
}

#[test]
fn loss_of_all_three_replies_requires_manual_recovery() {
    let io = Fake::new([
        PID,
        HW,
        (ENTER.0, Timeout),
        (RESTORE.0, Timeout),
        (MODE, Timeout),
    ]);
    assert!(matches!(
        io.run(round_trip),
        Err(Error::Restore {
            entry: Some(_),
            set: Some(_),
            verify: Some(_),
        })
    ));
}

#[test]
fn recovery_never_enters_software_or_changes_existing_hardware_mode() {
    assert!(matches!(
        Fake::new([PID, HW]).run(recover),
        Ok(Outcome::AlreadyHardware)
    ));
    assert!(matches!(
        Fake::new([PID, SW, RESTORE, HW]).run(recover),
        Ok(Outcome::Recovered)
    ));
    assert!(Fake::new([PID, SW, RESTORE, SW]).run(recover).is_err());
}

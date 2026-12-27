use std::collections::VecDeque;

use glance::{
    bragi::REPORT_LEN,
    light_trial::{Display, Error, Failure, run},
    mode::{self, Transport},
    properties::Clearance,
    rgb::{self, Step::*},
};

#[derive(Clone, Copy)]
enum Reply {
    Word(u32),
    Reject,
    WrongOpcode,
    Timeout,
    LateAck,
}
use Reply::*;

type Exchange = ([u8; REPORT_LEN], Reply);
const ACK: Reply = Word(0);

fn command(prefix: [u8; 6]) -> [u8; REPORT_LEN] {
    let mut request = [0; REPORT_LEN];
    request[..6].copy_from_slice(&prefix);
    request
}

fn entry() -> Vec<Exchange> {
    vec![
        (command([0, 8, 2, 0x12, 0, 0]), Word(0x1b7c)),
        (command([0, 8, 2, 3, 0, 0]), Word(1)),
        (command([0, 8, 1, 3, 0, 2]), ACK),
        (command([0, 8, 2, 3, 0, 0]), Word(2)),
    ]
}

fn restore() -> [Exchange; 2] {
    [
        (command([0, 8, 1, 3, 0, 1]), ACK),
        (command([0, 8, 2, 3, 0, 0]), Word(1)),
    ]
}

#[derive(Default)]
struct Fake {
    remaining: VecDeque<Exchange>,
    now: u64,
    needs_dwell: bool,
    dwelled: bool,
    after_dwell: Option<Clearance>,
    oversleep_ms: u64,
}

impl Fake {
    fn check(mut self, script: Vec<Exchange>) -> Result<(), Error<()>> {
        self.remaining = script.into();
        self.now = 45_000;
        let result = run(&mut self);
        assert!(self.remaining.is_empty(), "missing expected exchanges");
        assert!(!self.needs_dwell, "last frame was not held");
        result
    }
}

impl Transport for Fake {
    type Error = ();

    fn now_ms(&self) -> u64 {
        self.now
    }

    fn clearance(&self) -> Clearance {
        if self.dwelled {
            self.after_dwell.unwrap_or(Clearance::Clear)
        } else {
            Clearance::Clear
        }
    }

    fn exchange_until(
        &mut self,
        request: &[u8; REPORT_LEN],
        deadline_ms: u64,
    ) -> Result<[u8; REPORT_LEN], ()> {
        assert!(!self.needs_dwell, "next request before dwell");
        assert!(deadline_ms > self.now, "expired budget reused");
        let (expected, reply) = self.remaining.pop_front().expect("unexpected exchange");
        assert_eq!(request, &expected);
        self.now += 1;
        let mut response = [0; REPORT_LEN];
        response[2] = request[2];
        match reply {
            Word(value) => {
                response[4..8].copy_from_slice(&value.to_le_bytes());
                self.needs_dwell = request[2] == 6;
            }
            Reject => response[3] = 1,
            WrongOpcode => response[2] = 2,
            Timeout => {
                self.now = deadline_ms;
                return Err(());
            }
            LateAck => self.now = deadline_ms,
        }
        Ok(response)
    }
}

impl Display for Fake {
    fn wait_ms(&mut self, ms: u64) {
        assert!(self.needs_dwell, "dwell without acknowledged frame");
        assert_eq!(ms, 1500);
        self.needs_dwell = false;
        self.dwelled = true;
        self.now += ms + self.oversleep_ms;
    }
}

fn six_frames(close: Reply) -> Vec<Exchange> {
    let mut script = entry();
    script.push((rgb::open(), ACK));
    for step in [Top3, Pad3, G1, G6, Sides, Dial] {
        script.push((rgb::frame(step), ACK));
    }
    script.push((rgb::close(), close));
    script
}

#[test]
fn six_distinct_frames_each_held_once_then_close_and_verify_hardware() {
    let mut script = six_frames(ACK);
    script.extend(restore());
    Fake::default().check(script).unwrap();
}

#[test]
fn failed_close_is_reported_and_unverified_hardware_return_has_priority() {
    let mut script = six_frames(WrongOpcode);
    script.extend(restore());
    assert!(matches!(
        Fake::default().check(script),
        Err(Error::Close {
            frame_error: None,
            ..
        })
    ));

    let mut script = six_frames(Timeout);
    let mut cleanup = restore();
    cleanup[0].1 = Timeout;
    cleanup[1].1 = Word(2);
    script.extend(cleanup);
    assert!(matches!(
        Fake::default().check(script),
        Err(Error::Mode(mode::Error::Restore {
            set: Some(_),
            verify: Some(_),
            ..
        }))
    ));
}

#[test]
fn wrong_pid_or_preexisting_software_mode_prevents_all_writes() {
    for (length, value) in [(1, 0x1bc5), (2, 2)] {
        let mut script = entry();
        script.truncate(length);
        script.last_mut().unwrap().1 = Word(value);
        assert!(matches!(
            Fake::default().check(script),
            Err(Error::Mode(mode::Error::BeforeChange(_)))
        ));
    }
}

#[test]
fn ambiguous_entry_or_failed_open_restores_without_closing_an_unowned_handle() {
    for (length, reply) in [
        (3, Timeout),
        (4, Word(1)),
        (5, Reject),
        (5, WrongOpcode),
        (5, Timeout),
        (5, LateAck),
    ] {
        let mut script = entry();
        script.push((rgb::open(), ACK));
        script.truncate(length);
        script.last_mut().unwrap().1 = reply;
        script.extend(restore());
        assert!(Fake::default().check(script).is_err());
    }
}

#[test]
fn bad_write_stops_immediately_and_reserves_time_for_each_cleanup_attempt() {
    for bad in [Reject, WrongOpcode, Timeout, LateAck] {
        for close in [ACK, Timeout] {
            let mut script = entry();
            script.extend([
                (rgb::open(), ACK),
                (rgb::frame(Top3), bad),
                (rgb::close(), close),
            ]);
            script.extend(restore());
            let err = Fake::default().check(script).unwrap_err();
            if matches!(close, Timeout) {
                assert!(matches!(
                    err,
                    Error::Close {
                        frame_error: Some((Top3, _)),
                        ..
                    }
                ));
            } else {
                assert!(matches!(err, Error::Frame(Top3, _)));
            }
        }
    }
}

#[test]
fn controller_or_expired_trial_after_first_dwell_prevents_another_frame() {
    for io in [
        Fake {
            after_dwell: Some(Clearance::Conflict),
            ..Fake::default()
        },
        Fake {
            after_dwell: Some(Clearance::Unknown),
            ..Fake::default()
        },
        Fake {
            oversleep_ms: 10_500,
            ..Fake::default()
        },
    ] {
        let mut script = entry();
        script.extend([
            (rgb::open(), ACK),
            (rgb::frame(Top3), ACK),
            (rgb::close(), ACK),
        ]);
        script.extend(restore());
        let interrupt = io.after_dwell;
        let err = io.check(script).unwrap_err();
        if let Some(expected) = interrupt {
            assert!(
                matches!(err, Error::Frame(Pad3, Failure::Controller(status)) if status == expected)
            );
        } else {
            assert!(matches!(err, Error::Frame(Top3, Failure::Timeout)));
        }
    }
}

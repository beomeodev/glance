use std::cell::Cell;

use glance::{
    bragi::REPORT_LEN,
    light_trial::{Display, Error, Hold, HoldGuide, STATIC_MS, hold, hold_with_checks},
    mode::{self, Transport},
    properties::Clearance,
    rgb::{self, Step},
};

type Packet = [u8; REPORT_LEN];
type Exchange = (Packet, u32);
const TIMEOUT: u32 = u32::MAX;
const START: u64 = 45_000;

fn command(op: u8, property: u8, data: u8) -> Packet {
    let mut packet = [0; REPORT_LEN];
    packet[..6].copy_from_slice(&[0, 8, op, property, 0, data]);
    packet
}

// Exact packets, including padding. Any repeated frame or keep-alive fails.
fn normal() -> Vec<Exchange> {
    let mode = command(2, 3, 0);
    vec![
        (command(2, 0x12, 0), 0x1b7c),
        (mode, 1),
        (command(1, 3, 2), 0),
        (mode, 2),
        (rgb::open(), 0),
        (rgb::frame(Step::G1), 0),
        (mode, 2),
        (rgb::close(), 0),
        (command(1, 3, 1), 0),
        (mode, 1),
    ]
}

#[derive(Default)]
struct Guide {
    now: Cell<u64>,
    started: Cell<bool>,
    stop_after: Option<u64>,
}

impl HoldGuide for Guide {
    fn begin(&self) -> bool {
        assert_eq!(self.now.get(), START + 6, "start only after frame ACK");
        assert!(!self.started.replace(true), "timer restarted");
        true
    }

    fn cancelled(&self) -> bool {
        self.stop_after
            .is_some_and(|ms| self.now.get() >= START + ms)
    }
}

struct Device<'a> {
    guide: &'a Guide,
    script: std::vec::IntoIter<Exchange>,
    oversleep: u64,
    waited: u64,
    conflict: bool,
    // When present, trace the issue time of each exchange after the frame ACK.
    after_ack: Option<Vec<u64>>,
}

impl Transport for Device<'_> {
    type Error = ();

    fn now_ms(&self) -> u64 {
        self.guide.now.get()
    }

    fn clearance(&self) -> Clearance {
        if self.conflict && self.waited >= 1_000 {
            Clearance::Conflict
        } else {
            Clearance::Clear
        }
    }

    fn exchange_until(&mut self, packet: &Packet, deadline: u64) -> Result<Packet, ()> {
        let (expected, reply) = self.script.next().expect("unexpected exchange");
        assert_eq!(packet, &expected);
        assert!(deadline > self.now_ms(), "expired cleanup deadline");
        if self.guide.started.get()
            && let Some(times) = &mut self.after_ack
        {
            times.push(self.guide.now.get() - START - 6);
        }
        if reply == TIMEOUT {
            self.guide.now.set(deadline);
            return Err(());
        }
        self.guide.now.set(self.now_ms() + 1);
        let mut response = [0; REPORT_LEN];
        response[2] = packet[2];
        response[4..8].copy_from_slice(&reply.to_le_bytes());
        Ok(response)
    }
}

impl Display for Device<'_> {
    fn wait_ms(&mut self, ms: u64) {
        assert!(self.guide.started.get());
        // Each completed query costs 1ms. The quiet control still allows none.
        let query_ms = self.after_ack.as_ref().map_or(0, Vec::len) as u64;
        let elapsed = self.waited + query_ms;
        assert_eq!(
            self.now_ms(),
            START + 6 + elapsed,
            "unexpected I/O during hold"
        );
        assert!((1..=200).contains(&ms));
        assert!(elapsed + ms <= STATIC_MS, "deadline drift");
        self.waited += ms;
        // Inject small jitter on the first wait or a stall at the first read.
        let first_read = if self.after_ack.is_some() {
            24_000
        } else {
            STATIC_MS
        };
        if elapsed + ms == first_read || self.oversleep < 200 {
            self.waited += std::mem::take(&mut self.oversleep);
        }
        self.guide.now.set(START + 6 + self.waited + query_ms);
    }
}

fn run(script: Vec<Exchange>, stop_after: Option<u64>, oversleep: u64) -> Result<Hold, Error<()>> {
    execute(script, stop_after, oversleep, None)
}

fn execute(
    script: Vec<Exchange>,
    stop_after: Option<u64>,
    oversleep: u64,
    read_times: Option<&[u64]>,
) -> Result<Hold, Error<()>> {
    let expected_attempts = script.len() + 3; // Three property queries precede hold().
    let guide = Guide {
        now: Cell::new(START),
        stop_after,
        ..Default::default()
    };
    let mut io = Device {
        guide: &guide,
        script: script.into_iter(),
        waited: 0,
        oversleep,
        conflict: false,
        after_ack: read_times.map(|_| Vec::new()),
    };
    let result = if let Some(expected) = read_times {
        let result = hold_with_checks(&mut io, &guide);
        let times = io.after_ack.as_ref().unwrap();
        // Ignore the timestamps of any cleanup packets following the reads.
        assert_eq!(&times[..expected.len()], expected);
        result
    } else {
        hold(&mut io, &guide)
    };
    assert_eq!(io.script.len(), 0, "missing exchanges");
    if let Ok(report) = &result {
        if read_times.is_none() {
            assert_eq!(report.elapsed_ms, io.waited);
            assert_eq!(report.software_checks, 0);
        }
        assert_eq!(report.expected_attempts(), expected_attempts);
    }
    result
}

#[test]
fn new_controller_mid_hold_interrupts_but_never_skips_cleanup() {
    let guide = Guide {
        now: Cell::new(START),
        ..Default::default()
    };
    let mut io = Device {
        guide: &guide,
        script: normal().into_iter(),
        oversleep: 0,
        waited: 0,
        conflict: true,
        after_ack: None,
    };
    assert!(matches!(
        hold(&mut io, &guide),
        Err(Error::Frame(
            Step::G1,
            glance::light_trial::Failure::Controller(Clearance::Conflict)
        ))
    ));
    assert_eq!(io.script.len(), 0);
    assert!((1_000..STATIC_MS).contains(&io.waited));
}

#[test]
fn one_frame_kept_for_75_seconds_with_no_intervening_exchange() {
    for jitter in [0, 37] {
        let report = run(normal(), None, jitter).unwrap();
        assert_eq!(report.elapsed_ms, 75_000);
        assert!(!report.stopped && !report.already_hardware);
    }
}

#[test]
fn wrong_pid_or_cancellation_before_entry_never_sets_mode() {
    let mut script = normal();
    script[0].1 = 0x1bc5;
    assert!(run(script[..1].to_vec(), None, 0).is_err());
    assert!(run(normal()[..2].to_vec(), Some(2), 0).is_err());
}

#[test]
fn cancellation_before_frame_releases_only_a_confirmed_open() {
    for (cancel_at, omitted) in [(4, 4..8), (5, 5..7)] {
        let mut script = normal();
        script.drain(omitted);
        assert!(run(script, Some(cancel_at), 0).is_err());
    }
}

#[test]
fn stop_mid_hold_still_checks_mode_closes_and_restores() {
    let report = run(normal(), Some(6 + 31_001), 0).unwrap();
    assert!(report.stopped && !report.already_hardware);
    assert!((31_001..=31_201).contains(&report.elapsed_ms));
}

#[test]
fn autonomous_return_must_not_close_stale_handle_or_set_mode_again() {
    let mut script = normal();
    script[6].1 = 1;
    script.truncate(7);
    let report = run(script, None, 0).unwrap();
    assert!(report.already_hardware);
    assert_eq!(report.elapsed_ms, STATIC_MS);
}

#[test]
fn unconfirmed_open_or_failed_frame_still_restores() {
    // Failed OPEN never owns a handle. Failed WRITE still needs CLOSE.
    for (index, omitted) in [(4, 5..8), (5, 6..7)] {
        let mut script = normal();
        script[index].1 = TIMEOUT;
        script.drain(omitted);
        assert!(run(script, None, 0).is_err());
    }
}

#[test]
fn invalid_final_mode_skips_close_and_prioritizes_failed_recovery() {
    for reply in [0, 3, TIMEOUT] {
        let mut script = normal();
        script[6].1 = reply;
        script.remove(7);
        assert!(matches!(
            run(script.clone(), None, 0),
            Err(Error::Mode(mode::Error::IdleReadback(_)))
        ));
        script[7].1 = TIMEOUT;
        script[8].1 = 2;
        assert!(matches!(
            run(script, None, 0),
            Err(Error::Mode(mode::Error::Restore {
                set: Some(_),
                verify: Some(_),
                ..
            }))
        ));
    }
}

#[test]
fn overslept_end_and_failed_close_cannot_pass() {
    assert!(run(normal(), None, 4_000).is_err());
    let mut script = normal();
    script[7].1 = TIMEOUT;
    assert!(run(script, None, 0).is_err());
}

const READS: [u64; 4] = [24_000, 48_000, 72_000, 75_000];

fn checked(software_checks: usize) -> Vec<Exchange> {
    let mut script = normal();
    script.splice(6..6, vec![(command(2, 3, 0), 2); software_checks]);
    script
}

#[test]
fn three_software_checks_share_the_original_frame_deadline() {
    for jitter in [0, 37] {
        let report = execute(checked(3), None, jitter, Some(&READS)).unwrap();
        assert_eq!(report.elapsed_ms, 75_000);
        assert_eq!(report.software_checks, 3);
        assert_eq!(report.expected_attempts(), 16);
        assert!(!report.stopped && !report.already_hardware);
    }
}

#[test]
fn first_hardware_reply_ends_the_trial_without_a_second_read_or_mode_write() {
    for (count, &at) in READS.iter().enumerate() {
        let mut script = checked(count);
        script[6 + count].1 = 1;
        script.truncate(7 + count);
        let report = execute(script, None, 0, Some(&READS[..=count])).unwrap();
        assert!(report.already_hardware && !report.stopped);
        assert!((at..=at + 1).contains(&report.elapsed_ms));
        assert_eq!(report.software_checks, count);
        assert_eq!(report.expected_attempts(), 10 + count);
    }
}

#[test]
fn cancellation_at_a_checkpoint_only_issues_the_cleanup_read() {
    for (count, &at) in READS[..3].iter().enumerate() {
        let report = execute(checked(count), Some(6 + at), 0, Some(&READS[..=count])).unwrap();
        assert!(report.stopped && !report.already_hardware);
        assert_eq!(report.software_checks, count);
        assert_eq!(report.expected_attempts(), 13 + count);
    }
}

#[test]
fn failed_intermediate_check_skips_close_and_never_masks_failed_return() {
    for reply in [0, 3, TIMEOUT] {
        let mut script = checked(1);
        script[7].1 = reply;
        script.remove(8); // Never release an unverified lighting handle.
        assert!(execute(script.clone(), None, 0, Some(&READS[..2])).is_err());
        script[8].1 = TIMEOUT;
        script[9].1 = 2;
        assert!(matches!(
            execute(script, None, 0, Some(&READS[..2])),
            Err(Error::Mode(mode::Error::Restore {
                set: Some(_),
                verify: Some(_),
                ..
            }))
        ));
    }
}

#[test]
fn missed_checkpoint_window_does_not_replay_overdue_reads() {
    for stall in [1_000, 25_000] {
        assert!(execute(normal(), None, stall, Some(&[24_000 + stall])).is_err());
    }
}

use super::*;
use std::cell::{Cell, RefCell};

fn trial(initial: u8) -> Trial {
    Trial::new(Arc::new(Reports::new(2, 9, None, None)), initial)
}

const BACK: u8 = 0x53;
const FORWARD: u8 = 0x56;

fn packet(button: u8) -> [u8; 20] {
    let mut bytes = [0; 20];
    bytes[..6].copy_from_slice(&[0x11, 2, 9, 0, 0, button]);
    bytes[12..].copy_from_slice(b"private!");
    bytes
}

#[derive(Default)]
struct Audio {
    writes: RefCell<Vec<u8>>,
    reads: Cell<usize>,
    write_result: Cell<Option<Result<u8, ()>>>,
    read_result: Cell<Option<Result<u8, ()>>>,
}

impl Output for Audio {
    type Error = ();

    fn set(&self, value: u8) -> Result<u8, ()> {
        self.writes.borrow_mut().push(value);
        self.write_result.take().unwrap_or(Ok(value))
    }

    fn read(&self) -> Result<u8, ()> {
        self.reads.set(self.reads.get() + 1);
        self.read_result
            .take()
            .unwrap_or_else(|| Ok(*self.writes.borrow().last().unwrap()))
    }
}

fn one_second(t: &mut Trial, out: &Audio, start: u64, button: u8) {
    assert!(t.step(start, Some(&packet(button)), out).unwrap());
    for elapsed in [350, 445, 540, 635, 730, 825, 920] {
        assert_eq!(t.deadline_ms(), Some(start + elapsed));
        assert!(t.step(start + elapsed, None, out).unwrap());
    }
    let writes = out.writes.borrow().len();
    assert!(t.step(start + 1000, Some(&packet(0)), out).unwrap());
    assert_eq!(t.mouse.deadline_ms(), None);
    assert_eq!(t.deadline_ms(), Some(start + 1450));
    assert!(t.step(start + 1449, None, out).unwrap());
    assert_eq!(out.writes.borrow().len(), writes);
}

fn finished(t: &mut Trial, out: &Audio, passed: bool) {
    let before = (out.writes.borrow().len(), out.reads.get());
    assert_eq!(t.deadline_ms(), None);
    assert_eq!(t.mouse.deadline_ms(), None);
    for cid in [0, BACK, 0, FORWARD, 0] {
        assert_eq!(t.step(19_999, Some(&packet(cid)), out), Ok(false));
    }
    assert_eq!(t.step(20_000, None, out), Ok(false));
    assert_eq!(t.passed(), passed);
    assert_eq!(before, (out.writes.borrow().len(), out.reads.get()));
}

#[test]
fn two_one_second_holds_distinguish_real_changes_from_ticks_at_limits() {
    for initial in 2..=100 {
        let mut t = trial(initial);
        let out = Audio::default();
        assert_eq!(t.stage(), Stage::Back);
        one_second(&mut t, &out, 100, BACK);
        assert_eq!(t.stage(), Stage::Wait);
        assert_eq!(out.reads.get(), 0);
        assert!(t.step(1550, None, &out).unwrap());
        assert_eq!(t.stage(), Stage::Forward);
        assert_eq!(out.reads.get(), 1);
        one_second(&mut t, &out, 2000, FORWARD);
        assert_eq!(t.stage(), Stage::Checking);
        assert_eq!(out.reads.get(), 1);
        assert!(!t.passed());
        assert!(!t.step(3450, None, &out).unwrap());
        assert_eq!(out.reads.get(), 2);
        assert_eq!(t.level(), initial);
        finished(&mut t, &out, true);

        let steps = usize::from(initial.min(3));
        let writes = out.writes.borrow();
        assert_eq!(writes.len(), 2 * steps);
        assert!(writes[..steps].windows(2).all(|w| w[1] < w[0]));
        assert!(writes[steps - 1..].windows(2).all(|w| w[1] > w[0]));
        assert!(
            writes
                .iter()
                .all(|&v| (initial.saturating_sub(6)..=initial).contains(&v))
        );
        let report = t.to_string();
        assert!(report.contains("sequence=MATCH"));
        assert!(report.contains("stage=Done | repeat=MATCH"));
        assert!(!report.contains("private"));
        if initial == 2 {
            assert_eq!(*writes, [1, 0, 1, 2]);
            assert!(report.contains("Volume readback: 2 -> 1 -> 0 -> 1 -> 2"));
            assert_eq!(
                report
                    .matches("held=1000ms firstRepeat=350ms ticks=7 writes=2 quiet450ms=true")
                    .count(),
                2
            );
        }
    }
}

#[test]
fn duplicate_reports_and_late_timer_never_restart_or_replay_a_hold() {
    let mut t = trial(34);
    let out = Audio::default();
    for now in [0, 20, 348, 350] {
        assert!(t.step(now, Some(&packet(BACK)), &out).unwrap());
        assert_eq!(t.deadline_ms(), Some(350));
    }
    assert_eq!(*out.writes.borrow(), [32]);
    assert!(t.step(700, None, &out).unwrap());
    assert_eq!(t.deadline_ms(), Some(795));
    assert!(t.step(794, None, &out).unwrap());
    assert_eq!(*out.writes.borrow(), [32, 30]);
    // A release wins over the second repeat while still above the floor.
    assert!(t.step(795, Some(&packet(0)), &out).unwrap());
    assert!(t.step(800, Some(&packet(0)), &out).unwrap());
    assert_eq!(t.deadline_ms(), Some(1245));
    assert!(t.step(1245, None, &out).unwrap());
    assert_eq!(*out.writes.borrow(), [32, 30]);
    assert_eq!(t.holds[0].first_repeat_ms, Some(700));
}

#[test]
fn short_back_allows_explicit_restoration_without_claiming_repeat() {
    for release in [100, 350] {
        let mut t = trial(11);
        let out = Audio::default();
        assert!(t.step(0, Some(&packet(BACK)), &out).unwrap());
        assert!(t.step(release, Some(&packet(0)), &out).unwrap());
        assert!(t.step(release + 450, None, &out).unwrap());
        assert_eq!(*out.writes.borrow(), [10]);
        one_second(&mut t, &out, 1000, FORWARD);
        assert!(!t.step(2450, None, &out).unwrap());
        assert_eq!(*out.writes.borrow(), [10, 11]);
        assert!(t.to_string().contains("stage=Done | repeat=CHECK"));
        finished(&mut t, &out, false);
    }
}

#[test]
fn premature_forward_extra_button_and_incomplete_restore_are_not_success() {
    for step in 0..3 {
        let mut t = trial(34);
        let out = Audio::default();
        one_second(&mut t, &out, 0, BACK);
        if step == 0 {
            assert!(!t.step(1449, Some(&packet(FORWARD)), &out).unwrap());
            assert!(t.to_string().contains("stopped=TooEarly"));
            assert_eq!(*out.writes.borrow(), [32, 30, 28]);
        } else {
            assert!(t.step(1450, None, &out).unwrap());
            assert!(t.step(1600, Some(&packet(FORWARD)), &out).unwrap());
            assert!(t.step(1950, None, &out).unwrap());
            assert!(t.step(2045, Some(&packet(0)), &out).unwrap());
            if step == 1 {
                assert!(!t.step(2100, Some(&packet(FORWARD)), &out).unwrap());
            } else {
                assert!(!t.step(2495, None, &out).unwrap());
            }
            assert_eq!(*out.writes.borrow(), [32, 30, 28, 30, 32]);
        }
        finished(&mut t, &out, false);
    }
}

#[test]
fn invalid_or_foreign_notification_cancels_before_any_due_repeat() {
    let mut foreign = packet(0);
    foreign[1] = 3;
    let mut feature = packet(0);
    feature[2] = 8;
    let mut overlap = packet(BACK);
    overlap[7] = FORWARD;
    for invalid in [
        &foreign[..],
        &feature,
        &overlap,
        &packet(0)[..6],
        &packet(0xc3),
        &packet(FORWARD),
    ] {
        let mut t = trial(34);
        let out = Audio::default();
        assert!(t.step(100, Some(&packet(BACK)), &out).unwrap());
        assert!(!t.step(450, Some(invalid), &out).unwrap());
        assert_eq!(*out.writes.borrow(), [32]);
        finished(&mut t, &out, false);
    }
}

#[test]
fn invalid_start_or_wrong_first_button_never_writes() {
    for (initial, first) in [
        (0, BACK),
        (1, BACK),
        (101, BACK),
        (255, BACK),
        (2, FORWARD),
        (2, 0xc3),
    ] {
        let mut t = trial(initial);
        let out = Audio::default();
        assert!(!t.step(0, Some(&packet(first)), &out).unwrap());
        assert!(out.writes.borrow().is_empty());
        finished(&mut t, &out, false);
    }
}

#[test]
fn missing_release_and_trial_deadline_are_hard_write_limits() {
    for (start, end, reason) in [(200, 3200, "MissingRelease"), (19_650, 20_000, "Deadline")] {
        let mut t = trial(30);
        let out = Audio::default();
        assert_eq!(t.write_limit_ms(start), end);
        assert!(t.step(start, Some(&packet(BACK)), &out).unwrap());
        assert_eq!(t.write_limit_ms(end - 1), end);
        assert!(!t.step(end, None, &out).unwrap());
        assert_eq!(*out.writes.borrow(), [28]);
        assert!(t.to_string().contains(reason));
        finished(&mut t, &out, false);
    }
}

#[test]
fn audio_errors_and_readback_mismatches_never_trigger_a_retry_or_restore() {
    for result in [Err(()), Ok(99)] {
        for at_release in [false, true] {
            let mut t = trial(34);
            let out = Audio::default();
            assert!(t.step(0, Some(&packet(BACK)), &out).unwrap());
            let when = if at_release {
                assert!(t.step(100, Some(&packet(0)), &out).unwrap());
                out.read_result.set(Some(result));
                550
            } else {
                out.write_result.set(Some(result));
                350
            };
            assert_eq!(t.step(when, None, &out), result.map(|_| false));
            assert_eq!(t.level(), 32);
            assert_eq!(out.writes.borrow().len(), if at_release { 1 } else { 2 });
            finished(&mut t, &out, false);
        }
    }
}

fn background(index: u8, code: u8) -> [u8; 20] {
    let mut p = packet(0);
    p[2..4].copy_from_slice(&[index, code]);
    p
}

fn battery() -> [u8; 20] {
    let mut p = background(8, 0);
    p[4..8].copy_from_slice(&[95, 8, 0, 0]);
    p
}

fn wheel() -> [u8; 20] {
    // Fixture only: the real wheel index must come from this session's GET.
    let mut p = background(17, 0);
    p[8..10].copy_from_slice(&[2, 0x06]);
    p
}

fn raising() -> (Trial, Audio) {
    // Model the observed 14e9c33 prefix. The previous log did not include
    // the unexpected report. All reports after the prefix are synthetic.
    let mut t = Trial::new(Arc::new(Reports::new(2, 9, Some(8), Some(17))), 48);
    let out = Audio::default();
    assert!(t.step(0, Some(&packet(BACK)), &out).unwrap());
    for ms in [355, 450, 545, 640] {
        assert!(t.step(ms, None, &out).unwrap());
    }
    assert!(t.step(765, Some(&packet(0)), &out).unwrap());
    assert!(t.step(1215, None, &out).unwrap());
    assert!(t.step(1600, Some(&packet(FORWARD)), &out).unwrap());
    assert_eq!(t.levels, [48, 46, 44, 42, 44]);
    (t, out)
}

#[test]
fn verified_background_reports_do_not_change_button_state_or_repeat_time() {
    let (mut t, out) = raising();
    for p in [battery(), wheel(), background(9, 0x10), background(9, 0x20)] {
        assert!(t.step(1950, Some(&p), &out).unwrap());
        assert_eq!(t.deadline_ms(), Some(1950));
        assert_eq!(t.level(), 44);
        assert!(t.capture.held());
    }
    assert!(t.step(1950, None, &out).unwrap());
    assert!(t.step(2045, None, &out).unwrap());
    assert!(t.step(2400, Some(&packet(0)), &out).unwrap());
    assert!(t.step(2650, Some(&wheel()), &out).unwrap());
    assert_eq!(t.deadline_ms(), Some(2850));
    assert!(!t.step(2850, None, &out).unwrap());
    assert_eq!(t.levels, [48, 46, 44, 42, 44, 46, 48]);
    assert!(t.to_string().contains("battery=1 thumbWheel=2 buttonAux=2"));
    finished(&mut t, &out, true);
}

#[test]
fn worker_skips_only_background_and_release_wins_a_due_tick() {
    let (mut t, out) = raising();
    let filter = Arc::clone(&t.reports);
    for p in [battery(), wheel(), packet(0)] {
        if !filter.background(&p) {
            assert!(t.step(1950, Some(&p), &out).unwrap());
        }
    }
    assert_eq!(t.stage(), Stage::Checking);
    assert_eq!(t.deadline_ms(), Some(2400));
    assert_eq!(t.mouse.deadline_ms(), None);
    assert_eq!(t.level(), 44);
    assert!(!t.step(2400, None, &out).unwrap());
    finished(&mut t, &out, false);
}

#[test]
fn wrong_or_unknown_reports_stop_at_44_without_storing_their_content() {
    let mut foreign = battery();
    foreign[1] = 3;
    let mut malformed = wheel();
    malformed[0] = 0x10;
    let mut invalid = battery();
    invalid[4] = 101;
    let mut invalid_wheel = wheel();
    invalid_wheel[8] = 4;
    for (p, why) in [
        (foreign, "SlotMismatch"),
        (malformed, "Format"),
        (invalid, "InvalidEvent index=8 code=0x00"),
        (invalid_wheel, "InvalidEvent index=17 code=0x00"),
        (background(18, 0), "UnknownFeature index=18 code=0x00"),
        (background(8, 0x18), "Reply index=8 code=0x18"),
        (background(17, 0x10), "InvalidEvent index=17 code=0x10"),
        (background(9, 0x08), "Reply index=9 code=0x08"),
        (background(0x41, 0), "Reserved index=65"),
        (background(0xff, 0), "Reserved index=255"),
    ] {
        let (mut t, out) = raising();
        assert!(!t.reports.background(&p));
        assert!(!t.step(1950, Some(&p), &out).unwrap());
        let log = t.to_string();
        assert!(log.contains(why), "{log}");
        assert!(!log.contains("private"));
        assert_eq!(t.level(), 44);
        assert_eq!(out.writes.borrow().len(), 4);
        finished(&mut t, &out, false);
    }
}

#[test]
fn no_fixed_indices_or_loose_slot_and_software_id_checks() {
    let reports = Reports::new(5, 8, Some(11), Some(9));
    let mut r = battery();
    assert!(!reports.background(&r));
    r[1] = 5;
    assert!(!reports.background(&r)); // 8 is the live button index
    r[2] = 11;
    assert!(reports.background(&r));
    for code in 1..=255 {
        r[3] = code;
        assert!(!reports.background(&r));
    }
    for (buttons, bat, wh) in [(9, None, None), (9, Some(9), None), (9, Some(8), Some(8))] {
        let reports = Reports::new(2, buttons, bat, wh);
        assert!(!reports.background(&battery()));
        assert!(!reports.background(&packet(0)));
        assert!(!reports.background(&wheel()));
    }
}

#[test]
fn both_holds_restore_44_with_the_observed_mixed_notifications() {
    // 012d761 supplied totals and first-repeat times, not packet timestamps.
    // Simulate one possible ordering around the repeat and release deadlines.
    let mut t = Trial::new(Arc::new(Reports::new(2, 9, Some(8), Some(16))), 44);
    let out = Audio::default();
    let mut wheel = wheel();
    wheel[2] = 16;
    let aux = background(9, 0x20);
    for (start, button, first, held, events) in [
        (0, BACK, 351, 831, &[wheel, aux, aux][..]),
        (1700, FORWARD, 361, 877, &[wheel, aux, wheel, aux][..]),
    ] {
        assert!(t.step(start, Some(&packet(button)), &out).unwrap());
        for tick in 0..5 {
            let due = start + first + 108 * tick; // include scheduling latency
            if let Some(event) = events.get(tick as usize) {
                assert!(t.step(due - 20, Some(event), &out).unwrap());
            }
            assert!(t.step(due, None, &out).unwrap());
        }
        assert!(t.step(start + held, Some(&packet(0)), &out).unwrap());
        assert_eq!(
            t.step(start + held + 450, None, &out).unwrap(),
            button == BACK
        );
    }
    assert_eq!(t.levels, [44, 42, 40, 38, 40, 42, 44]);
    assert!(t.to_string().contains("battery=0 thumbWheel=3 buttonAux=4"));
    assert_eq!(
        t.to_string()
            .matches("ticks=5 writes=3 quiet450ms=true")
            .count(),
        2
    );
    finished(&mut t, &out, true);
}

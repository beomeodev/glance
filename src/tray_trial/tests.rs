use super::*;
use crate::{rgb, status_trial::mock::Device};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

#[derive(Default)]
struct Fake {
    clock: Rc<Cell<u64>>,
    events: RefCell<VecDeque<(u64, Result<Event, u32>)>>,
    states: RefCell<Vec<(u64, bool)>>,
    waits: RefCell<Vec<u64>>,
    fail_icon: Cell<Option<bool>>,
    cancel: Cell<bool>,
}

impl Fake {
    fn new(events: &[(u64, Event)]) -> Self {
        let guide = Self::default();
        for &(at, event) in events {
            guide.events.borrow_mut().push_back((at, Ok(event)));
        }
        guide
    }
    fn device(&self) -> Device {
        let mut device = Device::default();
        device.guide.clock = self.clock.clone();
        device
    }
    fn simulate(&self) -> (Summary, Vec<Device>) {
        let mut devices = vec![];
        let report = run(
            self,
            || {
                let mut device = self.device();
                let result = active(&mut device, self).unwrap();
                assert!(!device.software);
                assert_eq!(device.frames, [rgb::frame(rgb::Step::G1)]);
                devices.push(device);
                Ok(result)
            },
            |e| e,
        )
        .unwrap();
        let actual: usize = devices.iter().map(|d| 3 + d.writes.len()).sum();
        assert_eq!(report.expected_attempts(), actual);
        (report, devices)
    }
}

impl HoldGuide for Fake {
    fn begin(&self) -> bool {
        !self.cancelled()
    }
    fn cancelled(&self) -> bool {
        self.cancel.get() || self.remaining_ms() == 0
    }
}

impl Guide for Fake {
    fn remaining_ms(&self) -> u64 {
        LIMIT_MS.saturating_sub(self.clock.get())
    }

    fn wait(&self, ms: u64) -> Result<Event, u32> {
        assert!(ms > 0 && ms <= self.remaining_ms());
        self.waits.borrow_mut().push(ms);
        let until = self.clock.get() + ms;
        let mut events = self.events.borrow_mut();
        if let Some(&(at, event)) = events.front()
            && at <= until
        {
            assert!(at >= self.clock.get());
            self.clock.set(at);
            events.pop_front();
            return event;
        }
        self.clock.set(until);
        Ok(Event::Timeout)
    }

    fn set_active(&self, active: bool) -> Result<(), u32> {
        if self.fail_icon.get() == Some(active) {
            return Err(91);
        }
        self.states.borrow_mut().push((self.clock.get(), active));
        Ok(())
    }
}

#[test]
fn tray_11b1b5b_matches_both_hardware_returns_without_intermediate_reads() {
    // Only the order and totals were observed. The event times are synthetic.
    let g = Fake::new(&[
        (3_000, Event::Pause),
        (6_000, Event::Resume),
        (9_000, Event::Exit),
    ]);
    let (report, devices) = g.simulate();
    assert!(report.passed());
    assert_eq!(devices.len(), 2);
    assert_eq!(report.checks, 0);
    let mut lines = include_str!("../../tests/fixtures/tray-11b1b5b.txt").lines();
    // The mutex check is a Windows-only observation, not part of the replay.
    assert_eq!(
        lines.next(),
        Some("Session mutex duplicate check passed (same process)")
    );
    assert_eq!(
        lines.by_ref().take(2).collect::<Vec<_>>().join("\n"),
        report.to_string()
    );
    assert_eq!(
        lines.next().unwrap(),
        format!("Glance HID write attempts={}", report.expected_attempts())
    );
    assert_eq!(lines.next_back(), Some("ExitCode=0"));
}

#[test]
fn one_frame_per_acquisition_and_no_device_until_explicit_resume() {
    let g = Fake::new(&[
        (1000, Event::Pause),
        (51_000, Event::Resume),
        (55_000, Event::Exit),
    ]);
    let (r, devices) = g.simulate();
    assert!(r.passed());
    assert_eq!(r.expected_attempts(), 26);
    assert_eq!(devices.len(), 2);
    assert_eq!(
        *g.states.borrow(),
        [(0, true), (1_000, false), (51_000, true)]
    );
    assert_eq!(*g.waits.borrow(), [5000, 89_000, 5000]);
    assert_eq!(devices[0].writes.last().unwrap().0, 1000);
    assert_eq!(devices[1].writes[0].0, 51_000);
    assert!(
        r.to_string()
            .contains("Hardware returns verified=2 | result=MATCH")
    );
}

#[test]
fn checks_do_not_repaint_and_schedule_restarts_on_resume() {
    let g = Fake::new(&[
        (49_000, Event::Pause),
        (52_000, Event::Resume),
        (78_000, Event::Exit),
    ]);
    let (r, devices) = g.simulate();
    assert!(r.passed());
    assert_eq!(r.checks, 3);
    assert_eq!(r.expected_attempts(), 29);
    assert_eq!(&devices[0].writes[6..8], &[(24_000, 2, 0), (48_000, 2, 0)]);
    assert_eq!(devices[1].writes[6], (76_000, 2, 0));
}

#[test]
fn deadline_and_wrong_sequences_never_start_a_third_interval() {
    use Event::*;
    for (events, end, count) in [
        (vec![], End::Deadline, 1),
        (vec![(300, Pause)], End::Deadline, 1),
        (vec![(300, Exit)], End::Exit, 1),
        (vec![(300, Resume)], End::Unexpected, 1),
        (vec![(300, Settings)], End::Unexpected, 1),
        (vec![(300, Pause), (700, Settings)], End::Unexpected, 1),
        (vec![(300, Pause), (500, Exit)], End::Exit, 1),
        (vec![(300, Pause), (500, Interrupted)], End::Interrupted, 1),
        (vec![(300, Pause), (500, Pause)], End::Unexpected, 1),
        (
            vec![(300, Pause), (500, Resume), (700, Pause)],
            End::Unexpected,
            2,
        ),
        (
            vec![(300, Pause), (500, Resume), (700, Interrupted)],
            End::Interrupted,
            2,
        ),
        (vec![(300, Pause), (LIMIT_MS, Resume)], End::Deadline, 1),
    ] {
        let (r, devices) = Fake::new(&events).simulate();
        assert!(!r.passed());
        assert_eq!(r.end, end);
        assert_eq!(devices.len(), count);
    }
}

#[test]
fn cancelled_before_start_never_opens_the_device() {
    let g = Fake::default();
    g.cancel.set(true);
    let (r, devices) = g.simulate();
    assert!(!r.passed());
    assert!(devices.is_empty());
    assert_eq!(r.expected_attempts(), 0);
}

#[test]
fn spontaneous_hardware_return_never_closes_a_stale_rgb_handle_or_reenters() {
    let g = Fake::new(&[(30_000, Event::Pause), (35_000, Event::Resume)]);
    let mut d = g.device();
    d.reverted = true;
    let r = run(&g, || Ok(active(&mut d, &g).unwrap()), |code| code).unwrap();
    assert_eq!(r.end, End::HardwareEarly);
    assert_eq!(r.expected_attempts(), d.writes.len() + 3);
    assert!(!r.passed() && !d.software);
    assert_eq!(d.writes.last(), Some(&(24_000, 2, 0)));
    assert!(!d.writes.iter().any(|p| p.1 == 5));
    assert_eq!(g.events.borrow().len(), 2);
}

#[test]
fn errors_at_every_request_do_not_skip_hardware_cleanup_after_entry() {
    for n in 1..=10 {
        let g = Fake::new(&[(1000, Event::Pause)]);
        let mut d = g.device();
        d.fail = Some(n);
        let failure = active(&mut d, &g).err().unwrap();
        if n >= 9 {
            assert!(matches!(
                failure,
                light_trial::Error::Mode(mode::Error::Restore { .. })
            ));
        }
        if n >= 3 {
            assert_eq!(d.writes[d.writes.len() - 2].1, 1);
            assert_eq!(d.writes.last().unwrap().1, 2);
        }
        if n != 9 {
            assert!(!d.software);
        }
    }
}

#[test]
fn notification_failure_always_releases_and_never_resumes() {
    for error in [Some(true), Some(false), None] {
        let g = Fake::new(&[(1_000, Event::Pause), (2_000, Event::Resume)]);
        g.fail_icon.set(error);
        if error.is_none() {
            g.events.borrow_mut().push_front((500, Err(91)));
        }
        let mut d = g.device();
        let r = run(&g, || Ok(active(&mut d, &g).unwrap()), |e| e);
        assert_eq!(r.err(), Some(91));
        assert!(!d.software);
        assert_eq!(d.frames.len(), 1);
        assert_eq!(d.writes.len(), 10);
    }
}

#[test]
fn failed_reacquisition_stops_without_retry() {
    let g = Fake::new(&[(500, Event::Pause), (600, Event::Resume)]);
    let mut n = 0;
    let r = run(
        &g,
        || {
            n += 1;
            if n == 1 {
                Ok(active(&mut g.device(), &g).unwrap())
            } else {
                Err(17)
            }
        },
        |code| code,
    );
    assert_eq!(r.err(), Some(17));
    assert_eq!(n, 2);
    assert_eq!(*g.states.borrow(), [(0, true), (500, false)]);
}

#[test]
fn exit_at_the_deadline_is_not_a_completed_round_trip() {
    let g = Fake::new(&[
        (500, Event::Pause),
        (1_000, Event::Resume),
        (LIMIT_MS, Event::Exit),
    ]);
    let (r, devices) = g.simulate();
    assert!(!r.passed());
    assert_eq!(r.end, End::Deadline);
    assert_eq!(devices.len(), 2);
}

#[test]
fn missed_checkpoint_releases_without_reusing_the_lighting_handle() {
    let g = Fake::new(&[(30_000, Event::Pause)]);
    let mut d = g.device();
    d.fail = Some(7);
    assert!(matches!(
        active(&mut d, &g),
        Err(light_trial::Error::Mode(mode::Error::IdleReadback(_)))
    ));
    assert_eq!(d.writes.len(), 9);
    assert_eq!(d.writes.last(), Some(&(24_000, 2, 0)));
    assert!(!d.software);
    assert!(!d.writes.iter().any(|row| row.1 == 5));
}

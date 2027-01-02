// Scripted K100 transport and a separate source lifetime. Only the test
// clock advances. No OS calls, hardware, files or sleeps are needed.
use super::*;
use crate::{
    bragi::REPORT_LEN, config::Config, light_trial::HoldGuide, properties::Clearance,
    status_trial::mock::Device, tray_trial::Guide,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};

const METRICS: [Option<f64>; 3] = [Some(20.), Some(30.), Some(80.)];
const BATTERY: Power = Power {
    percent: Some(95),
    status: 0,
    external: Some(0),
};
const CHARGING: Power = Power {
    status: 1,
    external: Some(1),
    ..BATTERY
};

fn lights(brightness_pct: u8) -> Lights {
    let mut value = Config::default().lights;
    value.brightness_pct = brightness_pct;
    value.unassigned_white_pct = 20;
    value.charge_half_period_ms = 500;
    value.colors.blue = [40, 100, 200];
    value.colors.green = [25, 175, 50];
    value.colors.red = [200, 0, 25];
    value
}

fn pixel(frame: &[u8; REPORT_LEN], index: usize) -> &[u8] {
    &frame[10 + 3 * index..13 + 3 * index]
}

struct Desk {
    limit: u64,
    automatic: Option<(Instant, RefCell<crate::stability::Schedule>)>,
    clock: Rc<Cell<u64>>,
    events: RefCell<VecDeque<(u64, Event)>>,
    active: RefCell<Vec<(u64, bool)>>,
    editor: RefCell<Vec<(u64, bool)>>,
    devices: RefCell<Vec<Device>>,
    opened: Cell<usize>,
    finished: Cell<usize>,
    frame_acks: Cell<usize>,
    input: Cell<bool>,
    gating: RefCell<Vec<(u64, bool)>>,
    waits: Cell<usize>,
    initial: Power,
    ambient: Option<fn(u64) -> Desktop>,
    lights: Lights,
    fresh: Option<[Option<f64>; 3]>,
    device_change: Cell<Option<u64>>,
    failed_check_at: Option<u64>,
    fail_finish: bool,
    fail_io: Option<usize>,
    delay_io: Option<usize>,
    interrupt_at: Option<u64>,
    reverted: bool,
}

impl Desk {
    fn new(events: &[(u64, Event)]) -> Self {
        Self {
            limit: LIMIT_MS,
            automatic: None,
            clock: Rc::default(),
            events: RefCell::new(events.iter().copied().collect()),
            active: RefCell::default(),
            editor: RefCell::default(),
            devices: RefCell::default(),
            opened: Cell::default(),
            finished: Cell::default(),
            frame_acks: Cell::default(),
            input: Cell::default(),
            gating: RefCell::default(),
            waits: Cell::default(),
            initial: BATTERY,
            ambient: None,
            lights: lights(80),
            fresh: Some(METRICS),
            device_change: Cell::default(),
            failed_check_at: None,
            fail_finish: false,
            fail_io: None,
            delay_io: None,
            interrupt_at: None,
            reverted: false,
        }
    }

    fn stability(events: &[(u64, Event)]) -> Self {
        let mut desk = Self::new(events);
        desk.limit = crate::stability::LIMIT_SECS * 1_000;
        desk.automatic = Some((Instant::now(), RefCell::default()));
        desk
    }

    fn stability_report(&self) -> crate::stability::Report {
        let desk = self.finish();
        let automatic = self.automatic.as_ref().unwrap().1.borrow();
        assert_eq!(automatic.returned(), desk.pauses());
        let resumed = desk.sessions() - 1;
        let measurements = if resumed == crate::stability::CYCLES {
            let &(at, true) = self.active.borrow().last().unwrap() else {
                panic!("last acquisition must be active");
            };
            crate::pilot_metrics::StabilitySummary::scripted(Duration::from_millis(
                self.clock.get() - at,
            ))
        } else {
            Default::default()
        };
        crate::stability::Report {
            pilot: crate::pilot_trial::Summary {
                require_brightness: false,
                desk,
                actions: Default::default(),
                setup_notices: 0,
                resources: Default::default(),
                win_down_at_end: false,
            },
            startup: Ok(()),
            measurements,
            releases: vec![Default::default(); resumed],
            automatic_end: automatic.finished(),
        }
    }

    fn released(&self) {
        assert_eq!(self.devices.borrow().len(), self.opened.get());
        assert_eq!(self.finished.get(), self.opened.get());
        assert!(self.devices.borrow().iter().all(|device| !device.software));
    }

    fn simulate(&self) -> Option<Summary> {
        run(self, self.lights, |generation| {
            self.released();
            assert_eq!(generation, self.opened.get() + 1);
            self.opened.set(generation);
            self.frame_acks.set(0);
            let mut io = Device {
                fail: self.fail_io,
                reverted: self.reverted,
                ..Device::default()
            };
            io.guide.clock = self.clock.clone();
            Ok((
                Keyboard { io, desk: self },
                Feed {
                    desk: self,
                    next: Cell::new(self.clock.get() + 3000),
                },
            ))
        })
        .ok()
    }

    fn finish(&self) -> Summary {
        let report = self.simulate().expect("trial cleanup");
        self.released();
        // Windows also issues 10 Bolt requests and 3 K100 properties per acquisition.
        let actual: usize = self
            .devices
            .borrow()
            .iter()
            .map(|d| 13 + d.writes.len())
            .sum();
        assert_eq!(report.expected_attempts(), actual);
        report
    }
}

struct Keyboard<'a> {
    io: Device,
    desk: &'a Desk,
}

impl Drop for Keyboard<'_> {
    fn drop(&mut self) {
        self.desk
            .devices
            .borrow_mut()
            .push(std::mem::take(&mut self.io));
    }
}

impl Transport for Keyboard<'_> {
    type Error = ();
    fn now_ms(&self) -> u64 {
        self.io.now_ms()
    }
    fn clearance(&self) -> Clearance {
        self.io.clearance()
    }
    fn exchange_until(
        &mut self,
        packet: &[u8; REPORT_LEN],
        deadline: u64,
    ) -> Result<[u8; REPORT_LEN], ()> {
        // Only a lighting update can occur with side-button input enabled.
        if packet[2] != 6 {
            assert!(!self.desk.input.get());
        }
        let reply = self.io.exchange_until(packet, deadline)?;
        if self.desk.delay_io == Some(self.io.writes.len()) {
            self.desk.clock.set(self.now_ms() + 1);
        }
        if packet[2] == 6 {
            self.desk.frame_acks.set(self.desk.frame_acks.get() + 1);
        }
        Ok(reply)
    }
}

struct Feed<'a> {
    desk: &'a Desk,
    next: Cell<u64>,
}

impl Sources for Feed<'_> {
    type Error = u32;
    fn initial(&self) -> (Power, [Option<f64>; 3]) {
        (self.desk.initial, METRICS)
    }
    fn topology_changed(&self) -> bool {
        if self
            .desk
            .device_change
            .get()
            .is_some_and(|at| self.desk.clock.get() >= at)
        {
            self.desk.device_change.take();
            return true;
        }
        false
    }
    fn desktop(&self) -> Option<Desktop> {
        self.desk.ambient.map(|read| read(self.desk.clock.get()))
    }

    fn metrics(&self) -> Option<[Option<f64>; 3]> {
        let now = self.desk.clock.get();
        if now < self.next.get() {
            return None;
        }
        self.next.set(now + 3000);
        self.desk.fresh
    }
    fn check(&self) -> Result<(), u32> {
        if self
            .desk
            .failed_check_at
            .is_some_and(|at| self.desk.clock.get() >= at)
        {
            Err(91)
        } else {
            Ok(())
        }
    }
    fn arm(&self) {
        assert!(self.desk.frame_acks.get() > 0);
        assert!(!self.desk.input.replace(true));
        self.desk
            .gating
            .borrow_mut()
            .push((self.desk.clock.get(), true));
    }
    fn suspend(&self) {
        self.disarm();
    }
    fn disarm(&self) {
        if self.desk.input.replace(false) {
            self.desk
                .gating
                .borrow_mut()
                .push((self.desk.clock.get(), false));
        }
    }
    fn finish(self) -> Result<(), u32> {
        assert!(!self.desk.input.get());
        // Do not block keyboard restoration on the receiver worker.
        assert_eq!(self.desk.devices.borrow().len(), self.desk.opened.get());
        self.desk.finished.set(self.desk.finished.get() + 1);
        if self.desk.fail_finish {
            Err(92)
        } else {
            Ok(())
        }
    }
}

impl HoldGuide for Desk {
    fn begin(&self) -> bool {
        !self.cancelled()
    }
    fn cancelled(&self) -> bool {
        self.remaining_ms() == 0 || self.interrupt_at.is_some_and(|at| self.clock.get() >= at)
    }
}

impl Guide for Desk {
    fn remaining_ms(&self) -> u64 {
        self.limit.saturating_sub(self.clock.get())
    }
    fn wait(&self, ms: u64) -> Result<Event, u32> {
        assert!(ms > 0 && ms <= self.remaining_ms());
        self.waits.set(self.waits.get() + 1);
        let mut until = self.clock.get() + ms;
        if let Some((start, schedule)) = &self.automatic {
            let (due, _) = schedule.borrow().timing().unwrap();
            until = until.min((due - *start).as_millis() as u64);
        }
        let mut events = self.events.borrow_mut();
        if let Some(&(at, event)) = events.front()
            && at <= until
        {
            assert!(at >= self.clock.get());
            self.clock.set(at);
            events.pop_front();
            return Ok(event);
        }
        self.clock.set(until);
        if let Some((start, schedule)) = &self.automatic
            && let Some(step) = schedule
                .borrow_mut()
                .advance(*start + Duration::from_millis(until))
        {
            use crate::stability::Step;
            return Ok(match step {
                Step::Pause => Event::Pause,
                Step::Resume => Event::Resume,
                Step::Finish => Event::Exit,
            });
        }
        Ok(Event::Timeout)
    }
    fn set_active(&self, active: bool) -> Result<(), u32> {
        if active {
            assert!(self.frame_acks.get() > 0);
        } else {
            self.released();
        }
        self.active.borrow_mut().push((self.clock.get(), active));
        if let Some((start, schedule)) = &self.automatic {
            schedule
                .borrow_mut()
                .acknowledge(active, *start + Duration::from_millis(self.clock.get()))
                .unwrap();
        }
        Ok(())
    }
}

impl TuneGuide for Desk {
    fn editing(&self, open: bool) -> Result<(), u32> {
        self.editor.borrow_mut().push((self.clock.get(), open));
        Ok(())
    }
}

#[test]
fn steady_desktop_holds_one_frame_for_the_full_window() {
    let desk = Desk::new(&[]);
    let report = desk.finish();
    assert!(report.passed());
    assert_eq!(report.expected_attempts(), 24);
    assert!(
        report
            .to_string()
            .contains("battery notices=0 charge changes=0 | charging notice seen=false")
    );
    assert_eq!(desk.clock.get(), 45_000);
    // Even counting separate 3 s metric, 5 s safety and 24 s mode wakes,
    // the static trial never needs a fast polling loop.
    assert!(desk.waits.get() <= 25);
    assert_eq!(*desk.active.borrow(), [(0, true)]);
    assert!(desk.editor.borrow().is_empty());
    let io = &desk.devices.borrow()[0];
    assert_eq!(io.frames.len(), 1);
    assert_eq!(io.writes[6], (24_000, 2, 0));
    for idx in 0..193 {
        let expected = match idx {
            4..=39 | 44..=49 | 51..=56 | 97 => [32, 80, 160],
            58 | 62..=63 => [20, 140, 40],
            66..=69 => [160, 0, 20],
            160..=189 => [41; 3],
            _ => [0; 3],
        };
        assert_eq!(pixel(&io.frames[0], idx), expected, "index {idx}");
    }
}

#[test]
fn unchanged_bars_suppress_frames_and_a_boundary_updates_only_the_usage_row() {
    let mut desk = Desk::new(&[(8_000, Event::Exit)]);
    desk.fresh = Some([Some(25.), Some(35.), Some(90.)]);
    assert!(desk.finish().passed());
    let io = &desk.devices.borrow()[0];
    assert_eq!(io.frames.len(), 2);
    let changed: Vec<_> = (0..193)
        .filter(|&i| pixel(&io.frames[0], i) != pixel(&io.frames[1], i))
        .collect();
    assert_eq!(changed, [59]);
}

#[test]
fn charge_events_blink_only_the_digits_then_restore_a_single_percent_digit() {
    let unplug = Power {
        percent: Some(75),
        ..BATTERY
    };
    let desk = Desk::new(&[
        (1_000, Event::Power(1, CHARGING)),
        (1_300, Event::Power(1, CHARGING)),
        (2_200, Event::Power(1, unplug)),
        (2_400, Event::Power(1, unplug)),
        (6_500, Event::Exit),
    ]);
    let report = desk.finish();
    assert!(report.passed());
    assert!(
        report
            .to_string()
            .contains("battery notices=4 charge changes=2 | charging notice seen=true")
    );
    let io = &desk.devices.borrow()[0];
    let times: Vec<_> = io
        .writes
        .iter()
        .filter_map(|&(at, op, _)| (op == 6).then_some(at))
        .collect();
    assert_eq!(times, [0, 1000, 1500, 2000, 2200]);
    for i in 0..193 {
        if (89..=98).contains(&i) {
            assert_eq!(pixel(&io.frames[1], i), [20, 140, 40]);
            assert_eq!(pixel(&io.frames[2], i), [0; 3]);
            assert_eq!(pixel(&io.frames[3], i), [20, 140, 40]);
            assert_eq!(pixel(&io.frames[4], i) != [0; 3], i == 95);
        } else {
            assert!(
                io.frames
                    .iter()
                    .all(|frame| pixel(frame, i) == pixel(&io.frames[0], i))
            );
        }
    }
}

#[test]
fn pause_releases_both_sources_and_resume_rejects_stale_power() {
    let desk = Desk::new(&[
        (6_200, Event::Pause),
        (8_000, Event::Power(1, CHARGING)),
        (18_000, Event::Resume),
        (18_500, Event::Power(1, CHARGING)),
        (
            19_500,
            Event::Power(
                2,
                Power {
                    percent: Some(80),
                    ..BATTERY
                },
            ),
        ),
        (24_500, Event::Exit),
    ]);
    assert!(desk.finish().passed());
    assert_eq!(
        *desk.active.borrow(),
        [(0, true), (6200, false), (18_000, true)]
    );
    let sessions = desk.devices.borrow();
    assert_eq!(sessions[0].frames.len(), 1);
    assert_eq!(sessions[1].frames.len(), 2);
    assert_eq!(sessions[0].frames[0], sessions[1].frames[0]);
    assert_eq!(pixel(&sessions[1].frames[1], 96), [32, 80, 160]);
    assert_eq!(sessions[0].writes.last().unwrap().0, 6200);
    assert_eq!(sessions[1].writes[0].0, 18_000);
}

#[test]
fn settings_are_optional_and_only_changed_saves_refresh_after_mode_readback() {
    let desk = Desk::new(&[
        (1_000, Event::Settings),
        (1_500, Event::Discarded),
        (2_000, Event::Settings),
        (2_500, Event::Saved(lights(40))),
        (4_000, Event::Settings),
        (4_500, Event::Saved(lights(40))),
        (7_000, Event::Exit),
    ]);
    let report = desk.finish();
    assert!(report.passed());
    assert_eq!(report.saves, 2);
    assert_eq!(report.brightness().requests, 0);
    assert_eq!(
        *desk.editor.borrow(),
        [
            (1000, true),
            (1500, false),
            (2000, true),
            (2500, false),
            (4000, true),
            (4500, false)
        ]
    );
    let io = &desk.devices.borrow()[0];
    assert_eq!(io.frames.len(), 2);
    assert_eq!(&io.writes[6..8], &[(2500, 2, 0), (2500, 6, 2)]);
    assert_eq!(pixel(&io.frames[1], 4), [16, 40, 80]);
    assert_eq!(pixel(&io.frames[1], 97), [16, 40, 80]);
}

#[test]
fn pilot_requires_a_changed_brightness_ack_even_after_verified_device_returns() {
    for outcome in [
        Event::Discarded,
        Event::Brightness(80),
        Event::Brightness(40),
    ] {
        let desk = Desk::new(&[
            (1_000, Event::Settings),
            (2_000, outcome),
            (4_000, Event::Exit),
        ]);
        let pilot = crate::pilot_trial::Summary {
            require_brightness: true,
            desk: desk.finish(),
            actions: Default::default(),
            setup_notices: 0,
            resources: Default::default(),
            win_down_at_end: false,
        };
        let changed = outcome == Event::Brightness(40);
        assert!(pilot.desk.passed());
        assert_eq!(pilot.desk.saves, 0);
        assert_eq!(pilot.passed(), changed);
        assert_eq!(pilot.expected_attempts(), if changed { 85 } else { 83 });
        let text = crate::pilot_trial::record::summary_text(&pilot, pilot.expected_attempts());
        assert_eq!(*desk.editor.borrow(), [(1_000, true), (2_000, false)]);
        if changed {
            let expected = "Temporary brightness | opened=1 requests=1 changedACKs=1 \
                            unchanged=0 cancelled=0 | result=MATCH";
            assert!(text.lines().any(|line| line == expected));
            assert!(text.ends_with("ExitCode=0"));
            let io = &desk.devices.borrow()[0];
            assert_eq!(&io.writes[6..8], &[(2_000, 2, 0), (2_000, 6, 2)]);
            assert_eq!(pixel(&io.frames[1], 4), [16, 40, 80]);
        } else {
            let edit = pilot.desk.brightness();
            assert_eq!(edit.cancelled, usize::from(outcome == Event::Discarded));
            assert_eq!(edit.unchanged, usize::from(outcome != Event::Discarded));
            assert_eq!(edit.applied, 0);
            assert!(text.ends_with("ExitCode=3"));
        }
    }
}

#[test]
fn brightness_keeps_sources_live_and_survives_verified_pause_without_a_save() {
    let desk = Desk::new(&[
        (500, Event::Settings),
        (1_000, Event::Power(1, CHARGING)),
        (2_000, Event::Power(1, BATTERY)),
        (3_500, Event::Brightness(0)),
        (4_000, Event::Pause),
        (5_000, Event::Resume),
        (6_000, Event::Settings),
        (6_500, Event::Brightness(100)),
        (9_000, Event::Exit),
    ]);
    let summary = desk.finish();
    assert!(summary.passed());
    assert_eq!((summary.saves, summary.pauses(), summary.checks), (0, 1, 2));
    assert_eq!(
        (summary.live, summary.notices, summary.transitions),
        (2, 2, 2)
    );
    assert_eq!(
        summary.brightness(),
        Brightness {
            opened: 2,
            requests: 2,
            applied: 2,
            ..Default::default()
        }
    );
    assert_eq!(
        *desk.gating.borrow(),
        [
            (0, true),
            (3_500, false),
            (3_500, true),
            (4_000, false),
            (5_000, true),
            (6_500, false),
            (6_500, true),
            (9_000, false),
        ]
    );
    let sessions = desk.devices.borrow();
    assert_eq!(sessions[0].frames.last(), sessions[1].frames.first());
    assert_eq!(pixel(&sessions[1].frames[0], 4), [0; 3]);
    assert_eq!(pixel(&sessions[1].frames[1], 4), [40, 100, 200]);
}

#[test]
fn identical_rgb_at_a_different_percent_cannot_claim_a_metric_frame() {
    let mut desk = Desk::new(&[
        (1_000, Event::Settings),
        (2_999, Event::Brightness(81)),
        (4_000, Event::Exit),
    ]);
    // The mode read crosses the sample boundary. Both levels round to
    // the same RGB, so the only output difference comes from the sample.
    desk.delay_io = Some(7);
    desk.lights.unassigned_white_pct = 0;
    desk.lights.colors.blue = [1, 0, 0];
    desk.lights.colors.green = [0, 1, 0];
    desk.lights.colors.red = [0, 0, 1];
    desk.fresh = Some([Some(25.), Some(35.), Some(90.)]);
    let report = desk.finish();
    assert_eq!((report.checks, report.frames), (1, 2));
    assert_eq!(report.brightness().applied, 0);
    assert_eq!(report.brightness().unchanged, 1);
}

#[test]
fn exit_while_editing_interrupts_without_applying_or_rearming() {
    let desk = Desk::new(&[(1_000, Event::Settings), (4_000, Event::Interrupted)]);
    let report = desk.finish();
    assert_eq!(report.end, End::Interrupted);
    assert_eq!(
        report.brightness(),
        Brightness {
            opened: 1,
            ..Default::default()
        }
    );
    assert_eq!(report.frames, 1);
    assert_eq!(*desk.gating.borrow(), [(0, true), (4_000, false)]);
}

#[test]
fn failed_brightness_readback_or_frame_never_rearms_input() {
    for failed in [7, 8] {
        let mut desk = Desk::new(&[(1_000, Event::Settings), (4_000, Event::Brightness(40))]);
        desk.fail_io = Some(failed);
        assert!(desk.simulate().is_none());
        desk.released();
        assert_eq!(desk.devices.borrow()[0].frames.len(), 1);
        assert_eq!(*desk.gating.borrow(), [(0, true), (4_000, false)]);
        assert_eq!(*desk.editor.borrow(), [(1_000, true)]);
    }
    let mut desk = Desk::new(&[(1_000, Event::Settings), (16_000, Event::Brightness(40))]);
    desk.reverted = true;
    let report = desk.finish();
    assert_eq!(report.end, End::HardwareEarly);
    assert_eq!(report.brightness().requests, 1);
    assert_eq!(report.brightness().applied, 0);
    assert_eq!(report.frames, 1);
    assert_eq!(*desk.gating.borrow(), [(0, true), (16_000, false)]);
}

#[test]
fn pending_second_change_fails_on_expiry_or_interruption_during_mode_read_or_write() {
    for (write, interrupted) in [(9, false), (9, true), (10, false), (10, true)] {
        let mut desk = Desk::new(&[
            (3_400, Event::Settings),
            (3_500, Event::Brightness(40)),
            (4_500, Event::Settings),
            (4_999, Event::Brightness(20)),
        ]);
        desk.delay_io = Some(write);
        if interrupted {
            desk.interrupt_at = Some(5_000);
        } else {
            desk.limit = 5_000;
        }
        let report = desk.finish();
        assert!(!report.passed());
        assert_eq!(report.brightness().requests, 2);
        assert_eq!(report.brightness().applied, 1);
        assert_eq!(report.brightness().unchanged, 0);
        assert_eq!(report.frames, if write == 9 { 2 } else { 3 });
        assert_eq!(
            *desk.gating.borrow(),
            [(0, true), (3_500, false), (3_500, true), (4_999, false)]
        );
        assert_eq!(
            *desk.editor.borrow(),
            [(3_400, true), (3_500, false), (4_500, true)]
        );
    }
}

#[test]
fn invalid_or_out_of_order_brightness_never_repaints() {
    for events in [
        vec![(1_000, Event::Brightness(40))],
        vec![(1_000, Event::Settings), (2_000, Event::Brightness(101))],
        vec![
            (1_000, Event::Settings),
            (2_000, Event::Discarded),
            (2_001, Event::Brightness(40)),
        ],
        vec![(1_000, Event::Pause), (2_000, Event::Brightness(40))],
        vec![(1_000, Event::Settings), (2_000, Event::Pause)],
    ] {
        let desk = Desk::new(&events);
        assert!(desk.simulate().is_none());
        desk.released();
        assert_eq!(desk.devices.borrow()[0].frames.len(), 1);
    }
}

#[test]
fn insufficient_fresh_data_cannot_pass_on_the_initial_snapshot_alone() {
    let early = Desk::new(&[(1_000, Event::Exit)]);
    assert!(!early.finish().passed());
    let mut stale = Desk::new(&[(6_500, Event::Exit)]);
    stale.fresh = None;
    assert!(!stale.finish().passed());
}

#[test]
fn both_source_failure_paths_release_the_keyboard() {
    for fail_finish in [false, true] {
        let mut desk = Desk::new(&[(9_000, Event::Exit)]);
        desk.fail_finish = fail_finish;
        desk.failed_check_at = (!fail_finish).then_some(1_000);
        assert!(desk.simulate().is_none());
        desk.released();
    }
}

#[test]
fn failed_intermediate_readback_stops_refresh_and_verifies_hardware() {
    let mut desk = Desk::new(&[]);
    desk.fail_io = Some(7);
    assert!(desk.simulate().is_none());
    desk.released();
    let io = &desk.devices.borrow()[0];
    assert_eq!(io.frames.len(), 1);
    assert!(!io.writes.iter().any(|w| w.1 == 5));
    assert_eq!(&io.writes[7..], &[(24_000, 1, 1), (24_000, 2, 0)]);
}

#[test]
fn early_hardware_reply_during_quiet_window_prevents_close_and_reentry() {
    let mut desk = Desk::new(&[]);
    desk.reverted = true;
    assert!(!desk.finish().passed());
    assert_eq!(desk.opened.get(), 1);
    let io = &desk.devices.borrow()[0];
    assert_eq!(io.frames.len(), 1);
    assert_eq!(io.writes.last(), Some(&(24_000, 2, 0)));
}

#[test]
fn missing_percent_unknown_charge_or_absent_gpu_prevents_a_match() {
    for initial in [
        Power {
            percent: None,
            ..BATTERY
        },
        Power {
            external: None,
            ..BATTERY
        },
    ] {
        let mut desk = Desk::new(&[(6_500, Event::Exit)]);
        desk.initial = initial;
        assert!(!desk.finish().passed());
    }
    let mut desk = Desk::new(&[(6_500, Event::Exit)]);
    desk.fresh = Some([Some(20.), Some(30.), None]);
    assert!(!desk.finish().passed());
}

#[test]
fn interruption_during_charge_stops_before_the_next_blink() {
    let mut desk = Desk::new(&[(3_200, Event::Interrupted)]);
    desk.initial = CHARGING;
    assert!(!desk.finish().passed());
    let io = &desk.devices.borrow()[0];
    assert_eq!(io.frames.len(), 7);
    assert_eq!(io.writes.last().unwrap().0, 3_200);
}

#[test]
fn desk_df4c29c_matches_windows_summary_and_write_budget() {
    // Only aggregate results were logged. One initial sample in the single
    // session leaves 14 live samples. No packet order or timing is assumed.
    let report = Summary {
        sessions: 1,
        pauses: 0,
        frames: 35,
        checks: 1,
        suppressed: 20,
        samples: 15,
        valid: [15; 3],
        live: 14,
        stale: false,
        last: Some(BATTERY),
        notices: 3,
        transitions: 3,
        charging_notice: true,
        saves: 0,
        brightness: Brightness::default(),
        end: End::Complete,
    };
    let mut lines = include_str!("../../tests/fixtures/desk-df4c29c.txt").lines();
    assert_eq!(
        report.to_string(),
        lines.by_ref().take(3).collect::<Vec<_>>().join("\n")
    );
    // Bolt GETs, fixed K100 requests, frame writes and the intermediate GET_MODE.
    assert_eq!(report.expected_attempts(), 10 + 12 + 35 + 1);
    assert_eq!(
        lines.next().unwrap(),
        format!("Glance HID write attempts={}", report.expected_attempts())
    );
    assert!(report.passed());
    assert_eq!(lines.next_back(), Some("ExitCode=0"));
}

#[test]
fn short_audio_round_trip_waits_for_a_fresh_sample_without_an_extra_keyboard_write() {
    let desk = Desk::new(&[(1_950, Event::MixDone)]);
    let report = crate::mix_trial::Summary {
        desk: desk.finish(),
        audio: crate::mix_trial::AudioResult {
            levels: [34, 32, 34].map(Some),
            displayed: 2,
        },
    };
    assert!(report.passed());
    assert_eq!(report.expected_attempts(), 24 + 12 + 1);
    assert_eq!(desk.clock.get(), 3000);
    assert_eq!(report.desk.samples, 2);
    assert!(
        report
            .to_string()
            .contains("34 -> 32 -> 34 | OSD=2/2 | mix=MATCH")
    );
}

#[test]
fn mix_keeps_charge_events_live_and_disables_clicks_for_intermediate_mode_reads() {
    let desk = Desk::new(&[
        (1_000, Event::Power(1, CHARGING)),
        (2_200, Event::Power(1, BATTERY)),
        (25_000, Event::MixDone),
    ]);
    let report = desk.finish();
    assert!(report.passed());
    assert_eq!(report.transitions, 2);
    assert_eq!(report.checks, 1);
    assert_eq!(
        *desk.gating.borrow(),
        [(0, true), (24_000, false), (24_000, true), (25_000, false)]
    );
    assert_eq!(desk.clock.get(), 25_000);
}

#[test]
fn mix_failure_never_opens_or_reopens_the_click_gate() {
    for (failed, gates) in [
        (6, vec![]),                           // First frame
        (7, vec![(0, true), (24_000, false)]), // Checkpoint
    ] {
        let mut desk = Desk::new(&[]);
        desk.fail_io = Some(failed);
        assert!(desk.simulate().is_none());
        desk.released();
        assert_eq!(*desk.gating.borrow(), gates);
    }
    let mut conflict = Desk::new(&[(4_000, Event::MixDone)]);
    conflict.failed_check_at = Some(3_900);
    assert!(conflict.simulate().is_none());
    conflict.released();
    assert_eq!(*conflict.gating.borrow(), [(0, true), (4_000, false)]);
}

#[test]
fn mix_ddac37f_matches_windows_summary_and_write_budget() {
    // The timestamp is synthetic. The Windows log records only aggregates,
    // so this reproduces one fresh sample and two suppressed frames.
    let desk = Desk::new(&[(3_500, Event::MixDone)]);
    let report = crate::mix_trial::Summary {
        desk: desk.finish(),
        audio: crate::mix_trial::AudioResult {
            levels: [47, 45, 47].map(Some),
            displayed: 2,
        },
    };
    let mut lines = include_str!("../../tests/fixtures/mix-ddac37f.txt").lines();
    assert_eq!(
        report.to_string(),
        lines.by_ref().take(4).collect::<Vec<_>>().join("\n")
    );
    assert!(report.passed());
    assert_eq!(report.expected_attempts(), 24 + 12 + 1);
    assert_eq!(
        lines.next().unwrap(),
        format!("Glance HID write attempts={}", report.expected_attempts())
    );
    assert_eq!(lines.next_back(), Some("ExitCode=0"));
}

#[test]
fn pilot_pause_resume_exit_accounts_for_two_entire_device_lifecycles() {
    let desk = Desk::new(&[
        (7_000, Event::Pause),
        (7_100, Event::Power(1, CHARGING)),
        (14_000, Event::Resume),
        (16_000, Event::Power(1, CHARGING)),
        (22_000, Event::Exit),
    ]);
    let pilot = crate::pilot_trial::Summary {
        require_brightness: false,
        desk: desk.finish(),
        actions: Default::default(),
        setup_notices: 0,
        resources: Default::default(),
        win_down_at_end: false,
    };
    assert_eq!(pilot.desk.notices, 0);
    assert_eq!(pilot.desk.end, End::Exit);
    assert!(pilot.passed());
    assert_eq!(
        *desk.gating.borrow(),
        [(0, true), (7000, false), (14000, true), (22000, false)]
    );
    assert_eq!(pilot.expected_attempts(), 2 * (70 + 12 + 1));
    let saved = crate::pilot_trial::record::summary_text(&pilot, 166);
    assert!(saved.contains("MX lifecycle | restored=6/6"));
    assert!(saved.contains("Hardware returns verified=2 mode checks=0 | end=Exit result=MATCH"));
    assert!(saved.contains("sessions=2 pausesVerified=1 resumes=1 MX returns verified=2"));
    assert!(saved.ends_with("ExitCode=0"));
    assert!(crate::pilot_trial::record::summary_text(&pilot, 106).ends_with("ExitCode=1"));
}

#[test]
fn exit_or_deadline_while_paused_never_reopens_devices() {
    for event in [Event::Exit, Event::Timeout, Event::Interrupted] {
        let desk = Desk::new(&[(7_000, Event::Pause), (12_000, event)]);
        let state = desk.finish();
        assert_eq!((state.sessions(), state.pauses()), (1, 1));
        assert_eq!(state.passed(), event != Event::Interrupted);
        assert_eq!(*desk.gating.borrow(), [(0, true), (7000, false)]);
        assert_eq!(desk.devices.borrow()[0].writes.last().unwrap().0, 7000);
    }
}

#[test]
fn failed_return_prevents_pause_acknowledgement_and_reacquisition() {
    for keyboard in [true, false] {
        let mut desk = Desk::new(&[(7000, Event::Pause), (8000, Event::Resume)]);
        desk.fail_finish = !keyboard;
        // Fail the final GET_MODE readback after the hardware SET.
        desk.fail_io = keyboard.then_some(10);
        assert!(desk.simulate().is_none());
        assert_eq!(*desk.active.borrow(), [(0, true)]);
        assert_eq!(desk.opened.get(), 1);
        assert_eq!(desk.finished.get(), 1);
        assert!(!desk.input.get());
    }
}

#[test]
fn pilot_completes_without_button_activity_for_two_minutes_with_one_static_frame() {
    let mut desk = Desk::new(&[]);
    desk.limit = crate::pilot_trial::SECONDS * 1000;
    let summary = desk.finish();
    assert_eq!(desk.clock.get(), 120_000);
    assert_eq!(summary.checks, 4);
    assert_eq!(summary.samples, 40);
    assert_eq!(summary.frames, 1);
    assert_eq!(summary.sessions, 1);
    assert!(!desk.input.get());
    assert!(desk.waits.get() <= 70);
    let mut pilot = crate::pilot_trial::Summary {
        require_brightness: false,
        desk: summary,
        actions: Default::default(),
        setup_notices: 2,
        resources: Default::default(),
        win_down_at_end: false,
    };
    assert!(pilot.passed());
    assert_eq!(pilot.expected_attempts(), 70 + 12 + 4 + 1);
    assert!(
        pilot
            .to_string()
            .contains("volume down=0 up=0 Taskbar.Invoke=0 fromDesktop=0 expired=0 blocked=0")
    );
    let record = crate::pilot_trial::record::summary_text(&pilot, 87);
    assert!(record.starts_with("MX lifecycle | restored=3/3\n"));
    assert!(record.contains(&pilot.to_string()));
    assert!(record.contains("MX setup | skipped notices=2"));
    assert!(record.ends_with("Glance HID write attempts=87\nExitCode=0"));
    assert!(crate::pilot_trial::record::summary_text(&pilot, 86).ends_with("ExitCode=1"));
    pilot.win_down_at_end = true;
    let warning = crate::pilot_trial::record::summary_text(&pilot, 87);
    assert!(!pilot.passed());
    assert!(warning.contains("Win key down detected | start=false end=true | CHECK"));
    assert!(warning.ends_with("ExitCode=3"));
}

#[test]
fn pilot_counts_accepted_and_skipped_actions_without_changing_the_hid_budget() {
    let mut desk = Desk::new(&[]);
    desk.limit = crate::pilot_trial::SECONDS * 1000;
    let pilot = crate::pilot_trial::Summary {
        require_brightness: false,
        desk: desk.finish(),
        actions: crate::pilot_trial::Actions {
            volume: [4, 5],
            taskbar: 3,
            from_desktop: 1,
            expired: 2,
            blocked: 6,
        },
        setup_notices: 0,
        resources: Default::default(),
        win_down_at_end: false,
    };
    assert!(pilot.passed());
    assert_eq!(pilot.expected_attempts(), 87);
    let record = crate::pilot_trial::record::summary_text(&pilot, 87);
    let expected = "Optional actions | volume down=4 up=5 Taskbar.Invoke=3 \
                    fromDesktop=1 expired=2 blocked=6 | wheel=Native (no injection)";
    assert!(record.lines().any(|line| line == expected));
    assert!(record.ends_with("ExitCode=0"));
}

#[test]
fn pilot_4037194_matches_device_results_and_total_requests_without_actions() {
    // The Windows log contains aggregates only. One initial gauge sample
    // leaves 39 refreshes. Don't infer individual CPU or memory observations.
    let pilot = crate::pilot_trial::Summary {
        require_brightness: false,
        desk: Summary {
            sessions: 1,
            frames: 23,
            checks: 4,
            suppressed: 41,
            samples: 40,
            valid: [40; 3],
            live: 39,
            last: Some(BATTERY),
            end: End::Complete,
            ..Default::default()
        },
        actions: Default::default(),
        setup_notices: 0,
        resources: Default::default(),
        win_down_at_end: false,
    };
    let recorded = include_str!("../../tests/fixtures/pilot-4037194-complete.txt");
    let mut lines = recorded.lines().skip(2);
    let summary = pilot.to_string();
    let (devices, _) = summary.split_once("\nGlance self |").unwrap();
    // Compare the idle run using its original desktop action label.
    let historical = devices.replacen(
        "Taskbar.Invoke=0 fromDesktop=0 expired=0 blocked=0",
        "Shell.ToggleDesktop=0",
        1,
    );
    assert_eq!(
        historical,
        lines.by_ref().take(6).collect::<Vec<_>>().join("\n")
    );
    assert!(pilot.passed());
    let attempts = pilot.expected_attempts();
    assert_eq!(attempts, 70 + 12 + 23 + 4);
    let report = crate::pilot_trial::record::summary_text(&pilot, attempts);
    let ending = lines.skip(2).collect::<Vec<_>>().join("\n");
    assert_eq!(ending, "Glance HID write attempts=109\nExitCode=0");
    assert!(report.ends_with(&ending));
}

#[test]
fn pilot_ab670a0_two_taskbar_actions_match_device_and_report_totals() {
    let recorded = include_str!("../../tests/fixtures/pilot-ab670a0-complete.txt");
    let mut lines = recorded.lines().skip(3);
    let pilot = crate::pilot_trial::Summary {
        require_brightness: false,
        desk: Summary {
            sessions: 1,
            frames: 3,
            checks: 4,
            suppressed: 60,
            samples: 40,
            valid: [40; 3],
            live: 39,
            last: Some(BATTERY),
            end: End::Complete,
            ..Default::default()
        },
        actions: crate::pilot_trial::Actions {
            taskbar: 2,
            from_desktop: 1,
            ..Default::default()
        },
        setup_notices: 0,
        resources: Default::default(),
        win_down_at_end: false,
    };
    // The console has only aggregate resource measurements, not the
    // underlying snapshots. The two desktop calls are not HID writes.
    let summary = pilot.to_string();
    let (devices, _) = summary.split_once("\nGlance self |").unwrap();
    assert_eq!(
        devices,
        lines.by_ref().take(6).collect::<Vec<_>>().join("\n")
    );
    assert!(pilot.passed());
    let attempts = pilot.expected_attempts();
    assert_eq!(attempts, 70 + 12 + 3 + 4);
    let ending = lines.skip(2).collect::<Vec<_>>().join("\n");
    assert_eq!(ending, "Glance HID write attempts=89\nExitCode=0");
    let report = crate::pilot_trial::record::summary_text(&pilot, attempts);
    assert!(report.contains(devices));
    assert!(report.ends_with(&ending));
    assert!(crate::pilot_trial::record::summary_text(&pilot, attempts + 2).ends_with("ExitCode=1"));
}

#[test]
fn pilot_d32eb03_matches_verified_pause_resume_and_tray_exit() {
    // Simulated intervals exercise the recorded totals. The console did not
    // contain individual input times, resource snapshots or a pause duration.
    let desk = Desk::new(&[
        (4_000, Event::Pause),
        (10_000, Event::Resume),
        (17_000, Event::Exit),
    ]);
    let pilot = crate::pilot_trial::Summary {
        require_brightness: false,
        desk: desk.finish(),
        actions: Default::default(),
        setup_notices: 0,
        resources: Default::default(),
        win_down_at_end: false,
    };
    assert!(pilot.passed());
    let attempts = pilot.expected_attempts();
    assert_eq!(attempts, 2 * (70 + 12) + 2);
    let recorded = include_str!("../../tests/fixtures/pilot-d32eb03-exit.txt");
    let mut lines = recorded.lines().skip(5);
    let console = pilot.to_string();
    let (device_lines, _) = console.split_once("\nGlance self |").unwrap();
    assert_eq!(
        device_lines,
        lines.by_ref().take(6).collect::<Vec<_>>().join("\n")
    );
    assert!(lines.next().unwrap().starts_with("Glance self |"));
    assert!(
        lines
            .next()
            .unwrap()
            .starts_with("Sampled first/last/max |")
    );
    let sessions = lines.next().unwrap();
    assert_eq!(console.lines().last(), Some(sessions));
    let ending = lines.collect::<Vec<_>>().join("\n");
    assert_eq!(
        ending,
        format!("Glance HID write attempts={attempts}\nExitCode=0")
    );
    let report = crate::pilot_trial::record::summary_text(&pilot, attempts);
    assert!(report.starts_with("MX lifecycle | restored=6/6\n"));
    assert!(report.ends_with(&format!(
        "{sessions}\nExpected HID write attempts={attempts}\n{ending}"
    )));
}

#[test]
fn pilot_bb3f114_matches_verified_brightness_change_and_tray_exit() {
    // Only aggregates were observed. Synthetic times and a test brightness
    // reproduce the counts without inferring actual levels or raw snapshots.
    let desk = Desk::new(&[
        (4_000, Event::Settings),
        (10_500, Event::Brightness(50)),
        (22_000, Event::Exit),
    ]);
    let pilot = crate::pilot_trial::Summary {
        require_brightness: true,
        desk: desk.finish(),
        actions: Default::default(),
        setup_notices: 0,
        resources: Default::default(),
        win_down_at_end: false,
    };
    assert!(pilot.passed());
    assert_eq!(pilot.desk.end, End::Exit);
    assert_eq!(pilot.desk.brightness().applied, 1);
    let attempts = pilot.expected_attempts();
    assert_eq!(attempts, 70 + 12 + 2 + 1);

    let recorded = include_str!("../../tests/fixtures/pilot-bb3f114-exit.txt");
    let mut lines = recorded.lines();
    assert_eq!(
        lines.nth(1),
        Some("MX lifecycle | enabled=3/3 | restored=3/3 | result=MATCH")
    );
    assert_eq!(
        lines.nth(1),
        Some("Pilot report saved beside Glance-Recover.cmd in Glance-Pilot.txt")
    );
    let console = pilot.to_string();
    let (devices, _) = console.split_once("\nGlance self |").unwrap();
    assert_eq!(
        devices,
        lines.by_ref().take(7).collect::<Vec<_>>().join("\n")
    );
    assert!(lines.next().unwrap().starts_with("Glance self |"));
    assert!(
        lines
            .next()
            .unwrap()
            .starts_with("Sampled first/last/max |")
    );
    let sessions = lines.next().unwrap();
    assert_eq!(console.lines().last(), Some(sessions));
    assert_eq!(lines.next(), Some("Glance HID write attempts=85"));
    assert_eq!(
        lines.next(),
        Some(
            "Check the Temporary brightness result, normal typing and mouse controls. No repeat needed."
        )
    );
    assert_eq!(lines.next(), Some("ExitCode=0"));
    assert_eq!(lines.next(), None);

    let report = crate::pilot_trial::record::summary_text(&pilot, attempts);
    assert!(report.starts_with("MX lifecycle | restored=3/3\n"));
    assert!(report.ends_with(&format!(
        "{sessions}\nExpected HID write attempts=85\nGlance HID write attempts=85\nExitCode=0"
    )));
    assert!(crate::pilot_trial::record::summary_text(&pilot, attempts - 1).ends_with("ExitCode=1"));
}

#[test]
fn stability_34fb7ab_matches_windows_summary_and_variable_frame_count() {
    // Keep the scripted lifecycles. Only the final aggregates are available
    // for the real workload, not the timing of individual gauge changes.
    let mut report = Desk::stability(&[]).stability_report();
    let state = &mut report.pilot.desk;
    state.samples = 261;
    state.valid = [261; 3];
    state.live = state.samples - state.sessions();
    state.frames = 63;
    state.suppressed = 347;
    report.measurements = crate::pilot_metrics::StabilitySummary::recorded_34fb7ab();
    assert_eq!(report.expected_attempts(), 11 * (70 + 12) + 63 + 30);
    let text = report.text(995);
    // Compare the console summary without per-session resources, individual
    // return samples or the extra expected-count line from the file report.
    let summary = text.lines().filter(|line| {
        !line.starts_with("Glance self |")
            && !line.starts_with("Sampled first/last/max |")
            && !line.starts_with("After return ")
            && !line.starts_with("Expected HID write attempts=")
    });
    let recorded = include_str!("../../tests/fixtures/stability-34fb7ab-summary.txt");
    assert_eq!(
        summary.collect::<Vec<_>>(),
        recorded.lines().collect::<Vec<_>>()
    );
    assert!(report.text(994).ends_with("ExitCode=1"));
}

#[test]
fn stability_complete_window_does_not_cover_skipped_startup_or_input_actions() {
    use crate::startup_check::{Error, Reason};

    let mut report = Desk::stability(&[]).stability_report();
    let attempts = report.expected_attempts();
    report.startup = Err(Error::Skipped(Reason::ExistingValue));
    let skipped = report.text(attempts);
    assert!(skipped.contains("Startup | Skipped(ExistingValue)"));
    assert!(skipped.contains("automaticEnd=true result=CHECK"));
    assert!(skipped.ends_with("ExitCode=3"));

    report.startup = Ok(());
    assert!(report.passed());
    report.pilot.actions.taskbar = 1;
    assert!(!report.passed());
    report.pilot.actions.taskbar = 0;
    for counts in [[1, 0], [0, 1]] {
        report.pilot.actions.volume = counts;
        assert!(!report.passed());
    }
}

#[test]
fn stability_ten_verified_returns_precede_one_unbroken_settled_measurement() {
    // Each reader sends one late notice while paused and one after the
    // successor's first frame. Neither may change the next active session.
    let stale: Vec<_> = (1..=10)
        .flat_map(|generation| {
            let resume = 5_000 * generation as u64;
            let event = Event::Power(generation, CHARGING);
            [(resume - 1_000, event), (resume + 1_000, event)]
        })
        .collect();
    let desk = Desk::stability(&stale);
    let mut report = desk.stability_report();
    let state = &report.pilot.desk;
    assert!(report.passed());
    assert_eq!(state.end, End::Exit);
    assert_eq!((state.pauses(), state.sessions()), (10, 11));
    assert_eq!(desk.finished.get(), 11);
    assert!(!desk.input.get());
    assert!(desk.events.borrow().is_empty());
    assert_eq!(state.notices, 0);
    assert_eq!(state.last, Some(BATTERY));
    assert_eq!((state.checks, state.frames), (30, 11));
    // Each 3.5 s hold gets two readings. The final 724 s hold gets
    // one initial reading and 241 subsequent three-second samples.
    assert_eq!(state.samples, 10 * 2 + 1 + 241);
    assert_eq!(state.valid, [262; 3]);
    assert_eq!(report.measurements.observed(), 600);
    assert_eq!(desk.clock.get(), 50_000 + 724_000);
    for (index, device) in desk.devices.borrow().iter().enumerate() {
        let start = index as u64 * 5_000;
        let hold = if index == 10 { 724_000 } else { 3_500 };
        assert_eq!(device.writes[0].0, start);
        assert_eq!(device.writes.last(), Some(&(start + hold, 2, 0)));
        assert_eq!(device.frames.len(), 1);
    }
    // One full MX lifecycle and K100 return per session, plus readbacks.
    assert_eq!(report.expected_attempts(), 11 * (70 + 12 + 1) + 30);
    let text = report.text(943);
    assert!(text.contains("Hardware returns verified=11 mode checks=30 | end=Exit result=MATCH"));
    assert!(text.contains("pausesVerified=10 resumes=10 MX returns verified=11"));
    assert!(text.ends_with("Glance HID write attempts=943\nExitCode=0"));
    assert!(report.text(942).ends_with("ExitCode=1"));
    report.releases.pop();
    assert!(!report.passed());
}

#[test]
fn stability_rejects_deadline_early_exit_and_interruption_without_reopening() {
    // A hard deadline just before the final measurement cannot be treated
    // as automatic completion even when the underlying pilot was healthy.
    let mut expired = Desk::stability(&[]);
    expired.limit = 50_000 + 719_999;
    let mut report = expired.stability_report();
    assert_eq!(report.pilot.desk.end, End::Complete);
    assert!(report.pilot.passed());
    assert_eq!(report.measurements.observed(), 599);
    assert!(!report.automatic_end);
    assert!(!report.passed());
    report.automatic_end = true;
    assert!(!report.passed());

    // Even a complete measurement alone cannot certify an early user exit.
    let early = Desk::stability(&[(50_000 + 722_000, Event::Exit)]);
    let report = early.stability_report();
    assert!(report.measurements.complete());
    assert!(report.pilot.passed());
    assert!(!report.automatic_end);
    assert!(
        report
            .text(report.expected_attempts())
            .ends_with("ExitCode=3")
    );

    for (at, sessions) in [(49_000, 10), (500_000, 11)] {
        let desk = Desk::stability(&[(at, Event::Interrupted)]);
        let report = desk.stability_report();
        assert_eq!(report.pilot.desk.end, End::Interrupted);
        assert!(!report.passed());
        assert!(!report.automatic_end);
        assert_eq!(desk.clock.get(), at);
        assert_eq!(desk.finished.get(), sessions);
        assert!(!desk.input.get());
    }
}

#[test]
fn pilot_second_minute_interrupt_releases_keyboard_before_mx() {
    let deadline = crate::pilot_trial::SECONDS * 1000;
    for interrupt in [100_000, deadline] {
        let mut desk = Desk::new(&[(interrupt, Event::Interrupted)]);
        desk.limit = deadline;
        let report = desk.finish();
        assert_eq!(report.checks, 4);
        assert_eq!(desk.finished.get(), 1);
        assert_eq!(report.end, End::Interrupted);
        assert!(!report.passed());
        assert!(!desk.input.get());
    }
}

#[test]
fn resident_idle_transition_wake_lock_and_language_share_one_lighting_frame() {
    let mut desk = Desk::new(&[(8_000, Event::Exit)]);
    desk.lights.idle_enabled = true;
    desk.lights.dim_after_seconds = 2;
    desk.lights.off_after_seconds = 4;
    desk.lights.dim_factor_pct = 25;
    desk.ambient = Some(|at| Desktop {
        idle_ms: if at < 6_000 { at } else { 0 },
        language: if at < 6_000 {
            Language::Korean
        } else {
            Language::English
        },
        locks: crate::lights::Locks {
            caps: Some(at >= 6_000),
            num: None,
            scroll: None,
        },
    });
    let summary = desk.finish();
    assert!(summary.passed());
    let sessions = desk.devices.borrow();
    let frames = &sessions[0].frames;
    assert_eq!(frames.len(), 4);
    assert_eq!(pixel(&frames[0], 4), [32, 80, 160]);
    assert_eq!(pixel(&frames[1], 4), [8, 20, 40]);
    assert!((0..193).all(|index| pixel(&frames[2], index) == [0; 3]));
    assert_eq!(pixel(&frames[3], 30), [0; 3]);
    assert_ne!(pixel(&frames[3], 4), [0; 3]);
    assert_eq!(pixel(&frames[3], 57), [160, 0, 20]);
    assert_eq!(pixel(&frames[3], 97), [32, 80, 160]);
    assert!(!desk.input.get());
}

#[test]
fn resident_eight_hours_of_virtual_time_do_not_resend_identical_frames() {
    const END: u64 = 8 * 3600 * 1000;
    let mut desk = Desk::new(&[(END, Event::Exit)]);
    desk.limit = END + 1_000;
    desk.lights.idle_enabled = false;
    desk.ambient = Some(|at| Desktop {
        idle_ms: at,
        language: Language::Unknown,
        locks: Default::default(),
    });
    let summary = desk.finish();
    assert!(summary.passed());
    assert_eq!(summary.end, End::Exit);
    assert_eq!(summary.checks, 1199);
    assert_eq!(summary.frames, 1);
    assert_eq!(desk.finished.get(), 1);
    assert!(!desk.input.get());
}

#[test]
fn resident_saved_lights_survive_a_verified_pause_and_fresh_activation() {
    let mut desk = Desk::new(&[
        (4_000, Event::Settings),
        (5_000, Event::Saved(lights(40))),
        (6_000, Event::Pause),
        (12_000, Event::Resume),
        (17_000, Event::Exit),
    ]);
    desk.ambient = Some(|_| Desktop {
        idle_ms: 0,
        language: Language::Korean,
        locks: Default::default(),
    });
    let summary = desk.finish();
    assert!(summary.passed());
    assert_eq!((summary.saves, summary.pauses, summary.sessions), (1, 1, 2));
    let devices = desk.devices.borrow();
    assert_eq!(devices[0].frames.last(), devices[1].frames.first());
    assert_eq!(pixel(&devices[1].frames[0], 4), [16, 40, 80]);
    assert!(
        desk.gating
            .borrow()
            .iter()
            .all(|&(at, armed)| !(6_000..12_000).contains(&at) || !armed)
    );
}

#[test]
fn resident_device_change_checks_original_handle_with_actions_suspended() {
    for fail in [true, false] {
        let mut desk = Desk::new(&[(8_000, Event::Exit)]);
        desk.ambient = Some(|at| Desktop {
            idle_ms: at,
            language: Language::Unknown,
            locks: Default::default(),
        });
        desk.device_change.set(Some(1_010));
        desk.fail_io = fail.then_some(7);
        let report = desk.simulate();
        desk.released();
        assert_eq!(desk.opened.get(), 1);
        assert!(!desk.input.get());
        let io = &desk.devices.borrow()[0];
        assert_eq!(io.writes[6], (1_250, 2, 0));
        assert_eq!(io.frames.len(), 1);
        if fail {
            assert!(report.is_none());
            assert_eq!(*desk.gating.borrow(), [(0, true), (1250, false)]);
        } else {
            assert!(report.unwrap().passed());
            assert_eq!(
                *desk.gating.borrow(),
                [(0, true), (1250, false), (1250, true), (8000, false)]
            );
        }
    }
}

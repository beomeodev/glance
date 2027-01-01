use super::*;
use crate::{
    bragi::REPORT_LEN, config::Config, light_trial::HoldGuide, mode::Transport,
    properties::Clearance, status_trial::mock::Device,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

fn lights(brightness_pct: u8) -> Lights {
    let mut lights = Config::default().lights;
    lights.brightness_pct = brightness_pct;
    lights.colors.blue = [40, 100, 200];
    lights.unassigned_white_pct = 20;
    lights
}

#[derive(Default)]
struct Fake {
    clock: Rc<Cell<u64>>,
    events: RefCell<VecDeque<(u64, Result<Event, u32>)>>,
    active: RefCell<Vec<(u64, bool)>>,
    editor: RefCell<Vec<(u64, bool)>>,
    opened: Cell<usize>,
    released: RefCell<Vec<Device>>,
    fail_io: Option<usize>,
    fail_open: Option<usize>,
    fail_editor: Option<bool>,
    reverted: bool,
}

impl Fake {
    fn new(events: &[(u64, Event)]) -> Self {
        Self {
            events: RefCell::new(events.iter().map(|&(at, e)| (at, Ok(e))).collect()),
            ..Self::default()
        }
    }

    fn trial(&self) -> Result<Summary, Error<u32, ()>> {
        run(self, lights(80), || {
            assert_eq!(self.released.borrow().len(), self.opened.get());
            self.opened.set(self.opened.get() + 1);
            if self.fail_open == Some(self.opened.get()) {
                return Err(32);
            }
            let mut io = Device {
                fail: self.fail_io,
                reverted: self.reverted,
                ..Device::default()
            };
            io.guide.clock = self.clock.clone();
            Ok(Handle { io, guide: self })
        })
    }

    fn finish(&self) -> Summary {
        let report = self.trial().unwrap();
        let released = self.released.borrow();
        assert_eq!(released.len(), self.opened.get());
        assert!(released.iter().all(|d| !d.software));
        // Each Windows acquisition also checks three properties.
        let attempts: usize = released.iter().map(|d| 3 + d.writes.len()).sum();
        assert_eq!(report.expected_attempts(), attempts);
        report
    }
}

// Publish a trace on drop so the tray can verify release ordering.
struct Handle<'a> {
    io: Device,
    guide: &'a Fake,
}

impl Drop for Handle<'_> {
    fn drop(&mut self) {
        self.guide
            .released
            .borrow_mut()
            .push(std::mem::take(&mut self.io));
    }
}

impl Transport for Handle<'_> {
    type Error = ();

    fn now_ms(&self) -> u64 {
        self.io.now_ms()
    }
    fn clearance(&self) -> Clearance {
        self.io.clearance()
    }
    fn exchange_until(
        &mut self,
        request: &[u8; REPORT_LEN],
        deadline: u64,
    ) -> Result<[u8; REPORT_LEN], ()> {
        self.io.exchange_until(request, deadline)
    }
}

impl HoldGuide for Fake {
    fn begin(&self) -> bool {
        !self.cancelled()
    }
    fn cancelled(&self) -> bool {
        self.remaining_ms() == 0
    }
}

impl Guide for Fake {
    fn remaining_ms(&self) -> u64 {
        LIMIT_MS.saturating_sub(self.clock.get())
    }
    fn wait(&self, ms: u64) -> Result<Event, u32> {
        assert!(ms > 0 && ms <= self.remaining_ms());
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
        if !active {
            let released = self.released.borrow();
            assert_eq!(released.len(), self.opened.get());
            assert!(!released.last().unwrap().software);
        }
        self.active.borrow_mut().push((self.clock.get(), active));
        Ok(())
    }
}

impl TuneGuide for Fake {
    fn editing(&self, open: bool) -> Result<(), u32> {
        if self.fail_editor == Some(open) {
            return Err(91);
        }
        self.editor.borrow_mut().push((self.clock.get(), open));
        Ok(())
    }
}

#[test]
fn changed_save_reads_mode_once_then_updates_only_preview_zones() {
    let g = Fake::new(&[(1000, Event::Saved(lights(40))), (2000, Event::Exit)]);
    let summary = g.finish();
    assert!(summary.passed());
    assert_eq!(summary.expected_attempts(), 15);
    assert_eq!(*g.editor.borrow(), [(0, true), (1000, false)]);
    let io = &g.released.borrow()[0];
    assert_eq!(&io.writes[6..8], &[(1000, 2, 0), (1000, 6, 2)]);
    assert_eq!(io.frames.len(), 2);
    for (frame, blue, white) in [
        (&io.frames[0], [32, 80, 160], [41; 3]),
        (&io.frames[1], [16, 40, 80], [20; 3]),
    ] {
        for i in 0..193 {
            let pixel = &frame[10 + 3 * i..13 + 3 * i];
            let expected = match i {
                4..=39 | 44..=49 | 51..=56 => blue,
                160..=189 => white,
                _ => [0; 3],
            };
            assert_eq!(pixel, expected, "zone {i}");
        }
    }
}

#[test]
fn discard_and_identical_packets_do_not_repaint_or_pass() {
    let mut same_packet = lights(80);
    same_packet.dim_factor_pct = 75;
    for event in [
        Event::Discarded,
        Event::Saved(lights(80)),
        Event::Saved(same_packet),
    ] {
        let g = Fake::new(&[(500, event), (1000, Event::Exit)]);
        let summary = g.finish();
        assert!(!summary.passed());
        assert_eq!(g.released.borrow()[0].frames.len(), 1);
        assert_eq!(*g.editor.borrow(), [(0, true), (500, false)]);
    }
}

#[test]
fn reopen_and_discard_preserve_the_saved_packet_on_resume() {
    let g = Fake::new(&[
        (500, Event::Saved(lights(40))),
        (1000, Event::Settings),
        (1500, Event::Discarded),
        (2000, Event::Pause),
        (52_000, Event::Resume),
        (53_000, Event::Exit),
    ]);
    let summary = g.finish();
    assert!(summary.passed());
    assert_eq!(summary.expected_attempts(), 28);
    assert_eq!(
        *g.editor.borrow(),
        [(0, true), (500, false), (1000, true), (1500, false)]
    );
    assert_eq!(*g.active.borrow(), [(2000, false), (52_000, true)]);
    let released = g.released.borrow();
    assert_eq!(released[0].frames.len(), 2);
    assert_eq!(released[1].frames, [released[0].frames[1]]);
    assert_eq!(released[0].writes.last().unwrap().0, 2000);
    assert_eq!(released[1].writes[0].0, 52_000);
}

#[test]
fn quiet_editor_checks_software_without_refreshing_lights() {
    let g = Fake::new(&[(49_000, Event::Saved(lights(40))), (50_000, Event::Exit)]);
    let summary = g.finish();
    assert!(summary.passed());
    assert_eq!(summary.expected_attempts(), 17);
    let io = &g.released.borrow()[0];
    assert_eq!(
        &io.writes[6..9],
        &[(24_000, 2, 0), (48_000, 2, 0), (49_000, 2, 0)]
    );
    assert_eq!(io.frames.len(), 2);
}

#[test]
fn a_changed_save_requires_explicit_exit_before_deadline() {
    for end in [(2000, Event::Interrupted), (LIMIT_MS, Event::Exit)] {
        let g = Fake::new(&[(1000, Event::Saved(lights(40))), end]);
        assert!(!g.finish().passed());
        assert_eq!(g.opened.get(), 1);
    }
    let g = Fake::default();
    assert!(!g.finish().passed());
    assert_eq!(g.clock.get(), 180_000);
    assert_eq!(g.released.borrow()[0].frames.len(), 1);
}

#[test]
fn early_hardware_before_changed_packet_skips_write_close_and_reentry() {
    let mut g = Fake::new(&[
        (20_000, Event::Saved(lights(40))),
        (21_000, Event::Pause),
        (22_000, Event::Resume),
    ]);
    g.reverted = true;
    assert!(!g.finish().passed());
    assert_eq!(g.opened.get(), 1);
    let io = &g.released.borrow()[0];
    assert_eq!(io.frames.len(), 1);
    assert_eq!(io.writes.last(), Some(&(20_000, 2, 0)));
    assert!(!io.writes.iter().any(|&(_, op, _)| op == 5));
}

#[test]
fn editor_and_wait_errors_release_the_keyboard() {
    for fail in [Some(true), Some(false), None] {
        let mut g = Fake::new(&[(500, Event::Saved(lights(40))), (1000, Event::Exit)]);
        g.fail_editor = fail;
        if fail.is_none() {
            g.events.borrow_mut().push_front((200, Err(91)));
        }
        assert!(matches!(
            g.trial(),
            Err(Error::Editor(settings_trial::Error::Windows(91)))
        ));
        assert_eq!(g.opened.get(), 1);
        assert!(!g.released.borrow()[0].software);
    }
}

#[test]
fn acquisition_failure_after_pause_does_not_retry_or_show_active() {
    let mut g = Fake::new(&[
        (500, Event::Saved(lights(40))),
        (1000, Event::Pause),
        (2000, Event::Resume),
        (2500, Event::Resume),
    ]);
    g.fail_open = Some(2);
    assert!(matches!(g.trial(), Err(Error::Acquire(32))));
    assert_eq!(g.opened.get(), 2);
    assert_eq!(*g.active.borrow(), [(1000, false)]);
}

#[test]
fn stale_save_after_editor_closed_cannot_repaint_or_reopen() {
    let g = Fake::new(&[
        (500, Event::Discarded),
        (1000, Event::Saved(lights(40))),
        (1500, Event::Pause),
        (2000, Event::Resume),
    ]);
    assert!(matches!(
        g.trial(),
        Err(Error::Editor(settings_trial::Error::State))
    ));
    assert_eq!(g.opened.get(), 1);
    let io = &g.released.borrow()[0];
    assert!(!io.software);
    assert_eq!(io.frames.len(), 1);
}

#[test]
fn each_failed_exchange_stops_and_restore_errors_are_not_hidden() {
    for n in 1..=12 {
        let mut g = Fake::new(&[(500, Event::Saved(lights(40))), (1000, Event::Exit)]);
        g.fail_io = Some(n);
        let result = g.trial();
        assert!(matches!(result, Err(Error::Device(_))), "exchange {n}");
        if n >= 11 {
            assert!(matches!(
                result,
                Err(Error::Device(status_trial::Error::Mode(
                    crate::mode::Error::Restore { .. }
                )))
            ));
        }
        assert_eq!(g.opened.get(), 1);
        let io = &g.released.borrow()[0];
        if n >= 3 {
            let last = &io.writes[io.writes.len() - 2..];
            assert_eq!((last[0].1, last[0].2, last[1].1), (1, 1, 2));
        }
        // Only failure of the Hardware SET itself can leave Software active.
        assert_eq!(io.software, n == 11);
        if n == 7 || n == 9 {
            assert!(!io.writes.iter().any(|&(_, op, _)| op == 5));
        }
    }
}

#[test]
fn repeated_edits_publish_only_changes_and_exit_while_paused_keeps_hardware() {
    let g = Fake::new(&[
        (100, Event::Saved(lights(30))),
        (200, Event::Settings),
        (300, Event::Saved(lights(30))),
        (400, Event::Settings),
        (500, Event::Saved(lights(80))),
        (600, Event::Pause),
        (700, Event::Exit),
    ]);
    let report = g.finish();
    assert!(report.passed());
    assert_eq!(report.expected_attempts(), 17);
    assert_eq!(
        report.to_string(),
        "Tune | saves=3 updates=2 cancelled=0 | frame ACKs=3 mode checks=2\nHardware returns verified=1 | end=Exit result=MATCH"
    );
    let device = &g.released.borrow()[0];
    assert_eq!(device.frames[0], device.frames[2]);
    assert_ne!(device.frames[0], device.frames[1]);
    assert_eq!(device.writes.last().unwrap().0, 600);
}

#[test]
fn editor_failure_reports_cause_after_release_without_sending_pending_edits() {
    let g = Fake::new(&[
        (100, Event::EditorFailed(settings_trial::Error::Changed)),
        (200, Event::Saved(lights(50))),
    ]);
    assert!(matches!(
        g.trial(),
        Err(Error::Editor(settings_trial::Error::Changed))
    ));
    let io = &g.released.borrow()[0];
    assert!(!io.software);
    assert_eq!(io.frames.len(), 1);
}

#[test]
fn tune_0917648_replays_live_brightness_save_and_exit() {
    // The Windows log contains counts only. Levels and timings are synthetic.
    let g = Fake::new(&[(6_000, Event::Saved(lights(32))), (9_000, Event::Exit)]);
    let report = g.finish();
    let observed = include_str!("../../tests/fixtures/tune-0917648.txt");
    let mut lines = observed.lines();
    assert_eq!(
        report.to_string(),
        lines.by_ref().take(2).collect::<Vec<_>>().join("\n")
    );
    assert_eq!(
        lines.next().unwrap(),
        format!("Glance HID write attempts={}", report.expected_attempts())
    );
    assert!(report.passed());
    assert_eq!(lines.next_back(), Some("ExitCode=0"));
    let devices = g.released.borrow();
    let frames = &devices[0].frames;
    assert_eq!(frames.len(), 2);
    assert_ne!(frames[0], frames[1]);
}

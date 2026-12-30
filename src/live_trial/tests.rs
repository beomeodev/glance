use super::*;
use crate::{bragi::REPORT_LEN, properties::Clearance};
use std::cell::{Cell, RefCell};

const LOCKS: Locks = Locks {
    caps: Some(false),
    num: Some(true),
    scroll: Some(false),
};
const GAUGES: Gauges = [Some(6.1), Some(38.), Some(14.3)];
const MX: Power = Power {
    percent: Some(95),
    status: 0,
    external: Some(0),
};

struct Guide {
    now: Cell<u64>,
    shown: RefCell<Vec<(u64, Stage)>>,
    inputs: Vec<u64>,
    queries: Cell<usize>,
    update: Cell<u64>,
    change_gauge: bool,
    flip: bool,
    cancel: Option<u64>,
    lost_input: bool,
    stalled: bool,
    fail_meter: bool,
}

impl Default for Guide {
    fn default() -> Self {
        Self {
            now: Cell::new(0),
            shown: RefCell::new(Vec::new()),
            inputs: vec![1000, 2000, 2100, 9500],
            queries: Cell::new(0),
            update: Cell::new(0),
            change_gauge: false,
            flip: true,
            cancel: None,
            lost_input: false,
            stalled: false,
            fail_meter: false,
        }
    }
}

impl HoldGuide for Guide {
    fn begin(&self) -> bool {
        true
    }
    fn cancelled(&self) -> bool {
        self.cancel.is_some_and(|at| self.now.get() >= at)
    }
}

impl Observer for Guide {
    fn locks(&self) -> Locks {
        Locks {
            caps: Some(self.flip && (1000..2000).contains(&self.now.get())),
            ..LOCKS
        }
    }
    fn last_input(&self) -> Option<Input> {
        self.queries.set(self.queries.get() + 1);
        if self.lost_input {
            return None;
        }
        let now = self.now.get();
        let last = self
            .inputs
            .iter()
            .copied()
            .rfind(|&time| time <= now)
            .unwrap_or(0);
        // The Windows clock wraps between Caps release and wake.
        let ticks = |t: u64| (u32::MAX - 6200).wrapping_add(t as u32);
        Some(Input {
            tick: ticks(last),
            now: ticks(now),
        })
    }
    fn metrics(&self) -> Option<Gauges> {
        let interval = self.now.get() / 3000;
        if interval == self.update.get() || self.fail_meter {
            return None;
        }
        self.update.set(interval);
        Some(if self.change_gauge && interval >= 4 {
            [Some(90.), Some(38.), Some(14.)]
        } else {
            GAUGES
        })
    }
    fn show(&self, stage: Stage) {
        self.shown.borrow_mut().push((self.now.get(), stage));
    }
    fn wait(&self, ms: u64) {
        assert!((1..=500).contains(&ms));
        let now = self.now.get();
        let until = [1000, 2000]
            .into_iter()
            .find(|&at| at > now)
            .unwrap_or(WINDOW_MS);
        self.now.set(if self.stalled {
            now + 2500
        } else {
            (now + ms).min(until)
        });
    }
}

struct Device<'a> {
    guide: &'a Guide,
    software: bool,
    writes: usize,
    frames: Vec<(u64, [u8; REPORT_LEN])>,
    fail_at: Option<usize>,
    reverted: bool,
}

impl<'a> Device<'a> {
    fn new(guide: &'a Guide) -> Self {
        Self {
            guide,
            software: false,
            writes: 0,
            frames: Vec::new(),
            fail_at: None,
            reverted: false,
        }
    }
    fn run(&mut self, power: Power) -> Result<Summary, Error<()>> {
        run(self, self.guide, power, GAUGES, LOCKS)
    }
}

impl Transport for Device<'_> {
    type Error = ();
    fn now_ms(&self) -> u64 {
        self.guide.now.get()
    }
    fn clearance(&self) -> Clearance {
        Clearance::Clear
    }
    fn exchange_until(&mut self, p: &[u8; REPORT_LEN], end: u64) -> Result<[u8; REPORT_LEN], ()> {
        assert!(self.now_ms() < end);
        self.writes += 1;
        if self.fail_at == Some(self.writes) {
            return Err(());
        }
        let value: u32 = match (p[2], p[3]) {
            (2, 0x12) => 0x1b7c,
            (2, 3) => {
                if self.reverted && self.now_ms() > 0 {
                    self.software = false;
                }
                1 + u32::from(self.software)
            }
            (1, 3) => {
                self.software = p[5] == 2;
                0
            }
            (13, 0) | (5, 1) if self.software => 0,
            (6, 0) if self.software => {
                self.frames.push((self.now_ms(), *p));
                0
            }
            _ => panic!("unexpected HID exchange"),
        };
        let mut reply = [0; REPORT_LEN];
        reply[2] = p[2];
        reply[4..8].copy_from_slice(&value.to_le_bytes());
        Ok(reply)
    }
}

#[test]
fn real_input_clock_drives_dim_dark_and_wake_without_duplicate_frames() {
    let guide = Guide::default();
    let mut io = Device::new(&guide);
    let report = io.run(MX).unwrap();
    assert!(report.passed(), "{report}");
    assert!(!io.software);
    assert_eq!(report.sent, 6);
    assert_eq!(report.expected_attempts(), io.writes + 13);
    assert_eq!(
        (report.samples, report.suppressed, report.gauge_changes),
        (4, 3, 0)
    );
    assert_eq!(
        *guide.shown.borrow(),
        [
            (0, Stage::Flip),
            (1000, Stage::Restore),
            (2000, Stage::Idle),
            (6100, Stage::Dim),
            (9100, Stage::Wake),
            (9500, Stage::Done)
        ]
    );
    assert_eq!(guide.now.get(), 11000);
    let frames = &io.frames;
    assert_eq!(frames[0].1, frames[2].1);
    assert_eq!(frames[0].1, frames[5].1);
    assert!(frames[4].1[10..].iter().all(|&v| v == 0));
    for i in 0..193 {
        let offset = 10 + 3 * i;
        assert_eq!(
            frames[0].1[offset..offset + 3] != frames[1].1[offset..offset + 3],
            i == 57
        );
    }
    assert!(!report.to_string().contains("9500"));
}

#[test]
fn seven_valid_samples_without_a_bucket_change_match_the_74a9cb5_report() {
    // The Windows report includes totals only. Input timings here are synthetic.
    let guide = Guide {
        inputs: vec![1000, 2000, 2100, 17000],
        ..Guide::default()
    };
    let mut io = Device::new(&guide);
    let report = io.run(MX).unwrap();
    assert!(report.passed() && !io.software);
    assert_eq!(report.expected_attempts(), 28);
    assert_eq!(io.writes + 13, report.expected_attempts());
    assert_eq!(io.frames.len(), 6);
    assert_eq!(
        report.to_string(),
        concat!(
            "Live | Caps changes=2 | locks restored=true | dim=true off=true wake=true\n",
            "Samples=7 valid CPU/RAM/GPU=7/7/7 | gauge changes=0 | frame ACKs=6 suppressed=6 ",
            "| stage=Done end=Complete result=MATCH"
        )
    );
}

#[test]
fn no_caps_or_no_wake_means_deadline_and_no_autoplay() {
    for flip in [false, true] {
        let guide = Guide {
            flip,
            inputs: vec![1000, 2000],
            ..Guide::default()
        };
        let mut io = Device::new(&guide);
        let report = io.run(MX).unwrap();
        assert_eq!(report.end, End::Deadline);
        assert_eq!(report.dark, flip);
        assert!(!report.passed() && !report.woke && !io.software);
        assert_eq!(report.sent, if flip { 5 } else { 1 });
        if !flip {
            assert_eq!(guide.queries.get(), 0);
        }
        assert_eq!(guide.now.get(), WINDOW_MS);
    }
}

#[test]
fn movement_during_dim_restarts_idle_and_late_gauge_change_is_visible_on_wake() {
    let guide = Guide {
        inputs: vec![2000, 6800, 14500],
        change_gauge: true,
        ..Guide::default()
    };
    let mut io = Device::new(&guide);
    let report = io.run(MX).unwrap();
    assert!(report.passed(), "{report}");
    assert_eq!(report.gauge_changes, 1);
    let stages = guide.shown.borrow();
    assert!(stages.contains(&(6800, Stage::Idle)));
    assert!(stages.contains(&(10800, Stage::Dim)));
    assert!(stages.contains(&(13800, Stage::Wake)));
    let last = &io.frames.last().unwrap().1;
    for i in 58..62 {
        let at = 10 + 3 * i;
        assert!(last[at] > last[at + 1]);
    }
}

#[test]
fn changed_metrics_while_dark_do_not_emit_dark_refreshes() {
    let guide = Guide {
        inputs: vec![2000, 13300],
        change_gauge: true,
        ..Guide::default()
    };
    let mut io = Device::new(&guide);
    let report = io.run(MX).unwrap();
    assert!(report.passed(), "{report}");
    assert_eq!(report.sent, 6);
    assert_eq!(report.gauge_changes, 1);
    assert_ne!(io.frames[0].1, io.frames[5].1);
    assert!(io.frames.iter().all(|(ms, _)| *ms <= 9000 || *ms >= 13300));
}

#[test]
fn stale_stamp_does_not_count_as_a_wake_and_extra_toggles_require_restore() {
    let mut session = Session::new(MX, GAUGES, LOCKS);
    let flip = Locks {
        caps: Some(true),
        ..LOCKS
    };
    session.update_locks(flip, 10).unwrap();
    session
        .update_locks(
            Locks {
                num: Some(false),
                ..LOCKS
            },
            20,
        )
        .unwrap();
    assert_eq!(session.summary.stage, Stage::Restore);
    assert!(!session.summary.returned);
    session.update_locks(LOCKS, 30).unwrap();
    session.update_input(Input { tick: 30, now: 30 }, 30);
    session.update_input(
        Input {
            tick: 30,
            now: 4030,
        },
        4030,
    );
    assert_eq!(session.summary.stage, Stage::Dim);
    session.summary.dim = true;
    session.update_input(
        Input {
            tick: 30,
            now: 7030,
        },
        7030,
    );
    session.dark_at = 7030;
    assert_eq!(session.summary.stage, Stage::Wake);
    session.update_input(
        Input {
            tick: 10,
            now: 7130,
        },
        7130,
    );
    assert_eq!(session.summary.stage, Stage::Idle);
    assert!(!session.summary.woke);
    assert_eq!(
        session.update_locks(Locks::default(), 7200),
        Err(End::UnknownLocks)
    );
}

#[test]
fn missing_signals_stalls_and_cancellation_restore_hardware_without_faking_a_pass() {
    for (guide, expected) in [
        (
            Guide {
                lost_input: true,
                ..Guide::default()
            },
            End::UnknownInput,
        ),
        (
            Guide {
                cancel: Some(1500),
                ..Guide::default()
            },
            End::Cancelled,
        ),
        (
            Guide {
                stalled: true,
                ..Guide::default()
            },
            End::Stalled,
        ),
        (
            Guide {
                fail_meter: true,
                ..Guide::default()
            },
            End::Complete,
        ),
    ] {
        let mut io = Device::new(&guide);
        let report = io.run(MX).unwrap();
        assert_eq!(report.end, expected);
        assert!(!report.passed() && !io.software);
        if expected == End::Cancelled {
            assert!(!report.returned);
        }
    }
}

#[test]
fn charging_cannot_wake_an_off_frame() {
    let guide = Guide {
        inputs: vec![2000, 12000],
        ..Guide::default()
    };
    let mut io = Device::new(&guide);
    let report = io
        .run(Power {
            status: 1,
            external: Some(1),
            ..MX
        })
        .unwrap();
    assert!(report.passed(), "{report}");
    assert!(io.frames.iter().all(|(ms, _)| *ms <= 9000 || *ms >= 12000));
    assert!(report.sent <= MAX_FRAMES);
    assert!(io.frames.windows(2).all(|pair| pair[0].1 != pair[1].1));
}

#[test]
fn missing_ack_and_premature_hardware_return_do_not_count_as_live_success() {
    for fail_at in 6..=11 {
        let guide = Guide::default();
        let mut io = Device::new(&guide);
        io.fail_at = Some(fail_at);
        assert!(matches!(
            io.run(MX),
            Err(Error::Display(Failure::Transport(())))
        ));
        assert!(!io.software);
    }
    let guide = Guide::default();
    let mut io = Device::new(&guide);
    io.reverted = true;
    let report = io.run(MX).unwrap();
    assert!(report.already_hardware && !report.passed());
    assert_eq!(io.writes + 13, report.expected_attempts());
}

#[test]
fn frame_budget_stops_before_the_next_transfer() {
    let guide = Guide::default();
    let mut io = Device::new(&guide);
    let mut session = Session::new(MX, GAUGES, LOCKS);
    session.summary.sent = MAX_FRAMES;
    assert_eq!(observe(&mut io, &guide, &mut session).unwrap(), End::Limit);
    assert!(io.frames.is_empty());
}

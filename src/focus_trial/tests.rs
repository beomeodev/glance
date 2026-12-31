use super::*;
use crate::status_trial::mock::Device;
use Language::{English, Korean, Unknown};
use std::{cell::Cell, rc::Rc};

#[test]
fn focus_markers_require_user_selection_and_are_isolated_from_scroll() {
    let nonce = "abcdef1234567890abcdef1234567890";
    for mode in ['H', 'E'] {
        for step in [0, 1, 6] {
            let title = format!("Glance-{nonce}-{mode}{step} ")
                .encode_utf16()
                .collect::<Vec<_>>();
            assert_eq!(marker(nonce, &title), Some((mode as u8, step)));
            assert_eq!(crate::mx_scroll::title(nonce, &title), None);
            assert!(marker("abcdef1234567890abcdef1234567891", &title).is_none());
        }
    }
    for invalid in [
        "H2", "E3", "H4", "E5", "H7", "E9", "W1", "A0", "X1", "h0", "H00", "H ",
    ] {
        let title = format!("Glance-{nonce}-{invalid} ")
            .encode_utf16()
            .collect::<Vec<_>>();
        assert_eq!(marker(nonce, &title), None);
    }
}

fn shape(id: u8) -> Glyph {
    let mut img = [30; 256];
    for i in 0..32 {
        img[(i * 4 + id as usize) % 256] = 230;
    }
    Glyph::from_luma(img).unwrap()
}

struct Page {
    clock: Rc<Cell<u64>>,
    first: Language,
    // Simulated glyph changes and hints have independent times.
    changes: &'static [(u64, u8)],
    hints: &'static [u64],
    subscribed: bool,
    silent_subscription: bool,
    finish: u64,
    lost: u64,
    stale_on_send: Option<u64>,
    stalled: bool,
    noisy: bool,
}
impl Page {
    fn new(device: &Device) -> Self {
        Self {
            clock: device.guide.clock.clone(),
            first: Korean,
            changes: &[(1000, 1), (3500, 0)],
            hints: &[1000, 3500],
            subscribed: true,
            silent_subscription: false,
            finish: 4500,
            lost: u64::MAX,
            stale_on_send: None,
            stalled: false,
            noisy: false,
        }
    }
}
impl HoldGuide for Page {
    fn begin(&self) -> bool {
        self.phase() == Some(1)
    }
    fn cancelled(&self) -> bool {
        !self.begin()
    }
}
impl Observer for Page {
    fn initial(&self) -> Language {
        self.first
    }
    fn elapsed_ms(&self) -> u64 {
        self.clock.get() + 3000
    }
    fn phase(&self) -> Option<u8> {
        let t = self.clock.get();
        (self.stale_on_send != Some(t) && t < self.lost).then_some(if t >= self.finish {
            6
        } else {
            1
        })
    }
    fn read(&self) -> Option<Observation> {
        let t = self.clock.get();
        let (since, id) = self
            .changes
            .iter()
            .copied()
            .rev()
            .find(|&(ms, _)| t >= ms)
            .unwrap_or((0, 0));
        let glyph = if self.noisy {
            let bg = if t % 40 == 0 { 15 } else { 60 };
            let mut img = [bg; 256];
            for i in 0..32 {
                img[i * 4] = 210;
            }
            if t % 40 == 0 {
                img[0] = bg;
            }
            Glyph::from_luma(img)
        } else {
            (id != 255).then(|| shape(id))
        };
        (t < self.lost).then_some(Observation {
            finish: t >= self.finish,
            glyph,
            label: Unknown,
            token: self.subscribed.then_some(498_363_123 + u64::from(id)),
            activity_age: Some(t - since),
        })
    }
    fn subscribed(&self) -> bool {
        self.subscribed
    }
    fn wait(&self, ms: u64) -> Wake {
        assert!((1..=IDLE_MS).contains(&ms));
        let now = self.clock.get();
        if self.stalled {
            self.clock.set(now + 1600);
        } else if let Some(&at) = self.hints.iter().find(|&&at| at > now && at <= now + ms) {
            self.clock.set(at.max(now + ms.min(16)));
            let notice = self.subscribed && !self.silent_subscription;
            return Wake {
                notice,
                activity: !notice,
            };
        } else {
            self.clock.set(now + ms);
        }
        Wake::default()
    }
}
fn exercise(configure: impl FnOnce(&mut Page)) -> Summary {
    let mut io = Device::default();
    let mut page = Page::new(&io);
    configure(&mut page);
    let report = run(&mut io, &page).unwrap();
    assert!(!io.software);
    assert_eq!(io.writes.len() + 3, report.expected_attempts());
    assert_eq!(io.frames.len(), report.sent);
    for (frame, lang) in io.frames.iter().zip(report.frames) {
        assert_eq!(frame, &rgb::language_frame(lang));
    }
    report
}

#[test]
fn both_starts_allow_one_round_trip_and_exclude_initial_frame_from_timing() {
    for (first, other) in [(Korean, English), (English, Korean)] {
        let s = exercise(|p| p.first = first);
        assert!(s.passed());
        assert_eq!(s.expected_attempts(), 15);
        assert_eq!(&s.frames[..s.sent], &[first, other, first]);
        assert_eq!(&s.detected_ms[..2], &[40, 20]);
        assert_eq!(s.notices, 2);
        let text = s.to_string();
        assert!(text.contains("icons=[First, Second, First]"));
        assert!(text.contains("accessibility=[First, Second, First]"));
        assert!(text.contains("first observation to ACK ms=[40, 20]"));
        assert!(!text.contains("49836312"));
    }
}
#[test]
fn delayed_activity_can_wake_before_or_after_icon_change_without_uia() {
    let s = exercise(|p| {
        p.subscribed = false;
        p.hints = &[940, 3535];
    });
    assert!(s.passed() && !s.subscribed);
    assert_eq!((s.notices, s.activity_wakes), (0, 2));
    assert!(s.to_string().contains("accessibility=[Missing]"));
    for delay in &s.activity_ms[..2] {
        assert!(delay.unwrap() < 100);
    }
}
#[test]
fn slow_fallback_without_any_hints_observes_a_late_pair_and_suppresses_idle_writes() {
    let s = exercise(|p| {
        p.subscribed = false;
        p.hints = &[];
        p.changes = &[(16000, 1), (39000, 0)];
        p.finish = 45500;
    });
    assert!(s.passed());
    assert_eq!(s.sent, 3);
    assert!(s.samples < 210);
    for delay in &s.activity_ms[..2] {
        assert!(delay.unwrap() <= IDLE_MS + 40);
    }
}
#[test]
fn f33c422_five_transitions_remain_visible_without_claiming_a_return() {
    // Only the order comes from the user. Times are synthetic.
    let fixture = include_str!("../../tests/fixtures/focus-f33c422.txt");
    let s = exercise(|p| {
        p.changes = &[(1000, 1), (3500, 0), (6000, 1), (9000, 0), (11300, 1)];
        p.finish = 12200;
    });
    let text = s.to_string();
    assert!(fixture.contains(text.lines().next().unwrap()));
    assert!(fixture.contains(&text.lines().last().unwrap().replace("Lights=", "lights=")));
    assert_eq!(s.expected_attempts(), 18);
    assert!(!s.passed());
}

#[test]
fn two_round_trips_match_127e743_with_a_silent_subscription() {
    // Replay the observed order and wake source. Times and hint counts
    // are synthetic because the hardware log contains only aggregates.
    let fixture = include_str!("../../tests/fixtures/focus-127e743.txt");
    let s = exercise(|p| {
        p.silent_subscription = true;
        p.hints = &[960, 3520, 5960, 9020];
        p.changes = &[(1000, 1), (3500, 0), (6000, 1), (9000, 0)];
        p.finish = 11000;
    });
    assert!(s.passed() && s.subscribed);
    assert_eq!((s.notices, s.activity_wakes), (0, 4));
    assert_eq!(s.sent, 5);
    let text = s.to_string();
    let mut lines = fixture.lines();
    assert_eq!(
        lines.next().unwrap(),
        format!("Glance HID write attempts={}", s.expected_attempts())
    );
    assert_eq!(lines.next(), text.lines().next());
    assert_eq!(
        lines.find(|line| line.starts_with("Lights=")),
        text.lines().last()
    );
}
#[test]
fn notices_activity_and_enter_cannot_turn_a_static_icon_into_a_pair() {
    for subscribed in [true, false] {
        let s = exercise(|p| {
            p.subscribed = subscribed;
            p.changes = &[];
        });
        assert_eq!(&s.frames[..s.sent], &[Korean]);
        assert_eq!(s.expected_attempts(), 13);
        assert!(!s.passed());
    }
    let missing = exercise(|p| p.changes = &[(0, 255)]);
    assert_eq!(&missing.frames[..missing.sent], &[Unknown]);
    assert!(!missing.passed());
}
#[test]
fn low_contrast_hover_or_third_template_never_fabricate_a_return() {
    for img in [
        [0; 256],
        [127; 256],
        [255; 256],
        std::array::from_fn(|i| if i % 4 == 0 { 64 } else { 42 }),
    ] {
        assert!(Glyph::from_luma(img).is_none());
    }
    let hover = exercise(|p| p.noisy = true);
    assert_eq!(hover.sent, 1);
    let third = exercise(|p| p.changes = &[(1000, 1), (2000, 2), (3500, 0)]);
    assert_eq!(
        &third.frames[..third.sent],
        &[Korean, English, Unknown, Korean]
    );
    assert!(!third.passed());
}
#[test]
fn wake_storms_cannot_skip_the_observation_span_or_advance_a_template() {
    let mut tracker = glyph::Tracker::default();
    for ms in 0..36 {
        assert!(tracker.update(ms, Some(shape(0)), None).is_none());
    }
    assert_eq!(
        tracker.update(36, Some(shape(0)), None).unwrap().mark,
        Match::First
    );
    assert!(tracker.update(37, Some(shape(1)), None).is_none());
    for ms in 38..54 {
        assert!(tracker.update(ms, Some(shape(0)), None).is_none());
    }
    assert_eq!(
        tracker.update(54, Some(shape(0)), None).unwrap().mark,
        Match::First
    );
}
#[test]
fn transient_glyph_is_filtered_and_early_enter_never_sends_a_new_frame() {
    let s = exercise(|p| p.changes = &[(1000, 1), (1020, 255), (1040, 1), (3500, 0)]);
    assert!(s.passed());
    let early = exercise(|p| p.finish = 3500);
    assert_eq!(early.end, End::Unsettled);
    assert_eq!(early.sent, 2);
    assert!(!early.passed());
}
#[test]
fn no_writes_after_focus_loss_even_between_read_and_send() {
    let interrupted = exercise(|p| p.lost = 2300);
    assert_eq!(interrupted.sent, 2);
    assert_eq!(interrupted.end, End::Interrupted);
    let stale = exercise(|p| p.stale_on_send = Some(1040));
    assert_eq!(stale.sent, 1);
    assert_eq!(stale.end, End::Interrupted);
}
#[test]
fn timeout_stall_and_unbounded_changes_cannot_pass() {
    let late = exercise(|p| p.finish = u64::MAX);
    assert_eq!(late.end, End::Deadline);
    assert!(!late.passed());
    let stall = exercise(|p| p.stalled = true);
    assert_eq!(stall.end, End::Timing);
    assert_eq!(stall.sent, 0);
    let noisy = exercise(|p| {
        p.changes = &[
            (1000, 1),
            (2000, 0),
            (3000, 1),
            (4000, 0),
            (5000, 1),
            (6000, 0),
            (7000, 1),
            (8000, 0),
        ];
        p.finish = 9000;
    });
    assert_eq!(noisy.end, End::FrameLimit);
    assert_eq!(noisy.sent, MAX_FRAMES);
}
#[test]
fn early_hardware_reversion_and_failed_frames_cannot_pass() {
    let mut io = Device {
        reverted: true,
        ..Default::default()
    };
    let mut page = Page::new(&io);
    page.finish = 19000;
    let report = run(&mut io, &page).unwrap();
    assert!(report.already_hardware && !report.passed());
    assert_eq!(io.writes.len() + 3, report.expected_attempts());
    assert_eq!(io.writes.last().unwrap().1, 2);
    for fail in 5..=12 {
        let mut io = Device {
            fail: Some(fail),
            ..Default::default()
        };
        let page = Page::new(&io);
        let result = run(&mut io, &page);
        assert!(result.is_err());
        if fail >= 11 {
            assert!(matches!(
                result,
                Err(status_trial::Error::Mode(
                    crate::mode::Error::Restore { .. }
                ))
            ));
        } else {
            assert!(!io.software);
        }
    }
}
#[test]
fn matching_tolerance_cannot_hide_a_classification_change() {
    let partial = |omit: usize| {
        let mut img = [30; 256];
        for i in omit..32 {
            img[i * 4] = 230;
        }
        Glyph::from_luma(img)
    };
    let mut t = glyph::Tracker::default();
    for ms in [0, 20, 40] {
        t.update(ms, partial(0), None);
    }
    for ms in [100, 120, 140] {
        t.update(ms, Some(shape(1)), None);
    }
    assert!(t.update(200, partial(2), None).is_none());
    assert_eq!(t.update(220, partial(2), None).unwrap().mark, Match::First);
    assert!(t.update(240, partial(4), None).is_none());
    assert!(t.update(260, partial(2), None).is_none());
    let stable = t.update(280, partial(2), None).unwrap();
    assert_eq!((stable.mark, stable.since), (Match::First, 260));
}

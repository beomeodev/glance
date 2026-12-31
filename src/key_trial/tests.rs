use super::*;
use crate::{mode, status_trial::mock::Device};
use std::cell::{Cell, RefCell};

struct Sink {
    apps: RefCell<Vec<NormalAction>>,
    shortcuts: RefCell<Vec<Shortcut>>,
    delivery: Cell<Outcome>,
    guide: Cell<u64>,
    wheel: RefCell<Vec<i32>>,
    result: Cell<AppResult>,
    allow: Cell<Result<bool, ()>>,
}
impl Default for Sink {
    fn default() -> Self {
        Self {
            apps: RefCell::default(),
            shortcuts: RefCell::default(),
            delivery: Cell::new(Outcome::Sent),
            guide: Cell::new(0),
            wheel: RefCell::default(),
            result: Cell::new(AppResult::Focused),
            allow: Cell::new(Ok(true)),
        }
    }
}
impl Target for Sink {
    fn guide_clicks(&self) -> u64 {
        self.guide.get()
    }
    fn shortcut(&self, action: Shortcut) -> Outcome {
        self.shortcuts.borrow_mut().push(action);
        self.delivery.get()
    }
    fn activate(&self, app: NormalAction) -> AppResult {
        self.apps.borrow_mut().push(app);
        self.result.get()
    }
    fn wheel(&self, delta: i32) -> Result<bool, ()> {
        if self.allow.get() == Ok(true) {
            self.wheel.borrow_mut().push(delta);
        }
        self.allow.get()
    }
}

type Packet = [u8; 65];
fn keys(mask: u8) -> Packet {
    let mut p = [0; 65];
    p[2] = 2;
    for i in 0..7 {
        if mask & (1 << i) != 0 {
            let bit = 131 + i;
            p[3 + bit / 8] |= 1 << (bit % 8);
        }
    }
    p
}
fn turn(delta: i16) -> Packet {
    let mut p = [0; 65];
    p[2] = 5;
    p[3] = 0x60;
    p[5..7].copy_from_slice(&delta.to_le_bytes());
    p
}
fn send(trial: &mut Trial, sink: &Sink, p: Packet) -> View {
    trial.sample(Some(&p), Some(1), [0; 2], sink).unwrap()
}
fn click(trial: &mut Trial, sink: &Sink, i: usize) {
    send(trial, sink, keys(1 << i));
    send(trial, sink, keys(1 << i));
    send(trial, sink, keys(0));
}
fn all(trial: &mut Trial, sink: &Sink) {
    assert!(send(trial, sink, keys(0)).ready);
    for i in [6, 5, 0, 4, 3, 2, 1] {
        click(trial, sink, i);
    }
    for d in [-2, -3, 1, 1] {
        send(trial, sink, turn(d));
    }
    assert!(!trial.report.view.done);
    let v = trial.sample(None, Some(1), [1, 1], sink).unwrap();
    assert!(v.done);
    trial.report.end = End::Complete;
}
#[test]
fn any_order_confirmed_release_existing_apps_only_and_tagged_guide_scroll() {
    let mut t = Trial::new(Kind::Keys);
    let s = Sink::default();
    assert_eq!(SECONDS, 55);
    assert_ne!(WHEEL_TAG, 0);
    all(&mut t, &s);
    assert_eq!(t.report.clicks, [1; 7]);
    assert_eq!(t.report.steps, [2, 5]);
    assert_eq!(s.wheel.take(), [120, -120]);
    assert_eq!(
        s.apps.take(),
        [NormalAction::Chatgpt, NormalAction::Terminal]
    );
    assert!(t.report.passed());
    let text = t.report.to_string();
    assert!(text.contains("G6 Crown preview=true"));
    assert!(text.contains("normal routes=MATCH"));
    assert!(text.contains("result=MATCH"));
    for end in [End::Enter, End::Deadline, End::Cancelled, End::Controller] {
        t.report.end = end;
        assert_eq!(t.report.passed(), end == End::Enter);
    }
}
#[test]
fn keys_2aa4e95_matches_all_routes_but_neither_app_switched() {
    // The Windows log records totals only. Packet order and grouping are synthetic.
    let fixture = include_str!("../../tests/fixtures/keys-2aa4e95.txt");
    let mut io = Device::default();
    let sink = Sink::default();
    let report = run(
        &mut io,
        || false,
        || {
            let mut trial = Trial::new(Kind::Keys);
            // This build predates the Crown assignment.
            trial.config.actions.normal[5] = NormalAction::None;
            send(&mut trial, &sink, keys(0));
            sink.result.set(AppResult::Missing);
            click(&mut trial, &sink, 0);
            sink.result.set(AppResult::Ambiguous);
            for i in 1..7 {
                click(&mut trial, &sink, i);
            }
            for delta in [1, -1, -1] {
                send(&mut trial, &sink, turn(delta));
            }
            assert!(!trial.report.view.done);
            assert!(trial.sample(None, Some(1), [1, 1], &sink).unwrap().done);
            trial.report.end = End::Complete;
            Ok::<_, ()>(trial.report)
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        sink.apps.take(),
        [NormalAction::Chatgpt, NormalAction::Terminal]
    );
    assert_eq!(sink.wheel.take(), [-120, 120]);
    assert!(report.routes() && !report.passed());
    assert!(!report.already_hardware && !io.software);
    assert_eq!(report.expected_attempts(), io.writes.len() + 3);
    let mut lines = fixture.lines();
    assert_eq!(
        lines.next().unwrap(),
        format!("Glance HID write attempts={}", report.expected_attempts())
    );
    assert_eq!(
        report.to_string(),
        lines.take(4).collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn focus_handoffs_cancel_all_held_keys_including_g6() {
    for i in 0..7 {
        for middle in [None, Some(2)] {
            let mut t = Trial::new(Kind::Keys);
            let s = Sink::default();
            send(&mut t, &s, keys(0));
            send(&mut t, &s, keys(1 << i));
            let v = t.sample(None, middle, [0; 2], &s).unwrap();
            assert_eq!(v.away, middle.is_none());
            send(&mut t, &s, keys(0));
            assert_eq!(t.report.clicks, [0; 7]);
            assert!(s.apps.take().is_empty());
            click(&mut t, &s, i);
            assert!(t.report.view.seen[i]);
        }
    }
}
#[test]
fn background_keys_are_never_replayed_returning_to_guide() {
    let mut t = Trial::new(Kind::Keys);
    let s = Sink::default();
    send(&mut t, &s, keys(0));
    for i in 0..7 {
        t.sample(Some(&keys(1 << i)), None, [0; 2], &s).unwrap();
        t.sample(Some(&keys(0)), None, [0; 2], &s).unwrap();
    }
    t.sample(Some(&turn(1)), None, [0; 2], &s).unwrap();
    t.sample(None, Some(8), [0; 2], &s).unwrap();
    assert!(s.apps.take().is_empty() && s.wheel.take().is_empty());
    assert_eq!(t.report.clicks, [0; 7]);
}
#[test]
fn held_at_start_overlaps_unrelated_notifications_and_roller_are_inert() {
    let mut t = Trial::new(Kind::Keys);
    let s = Sink::default();
    for p in [
        turn(3),
        keys(1),
        keys(1),
        turn(-1),
        keys(0),
        keys(1),
        keys(3),
        keys(2),
        keys(0),
    ] {
        send(&mut t, &s, p);
    }
    let mut roller = keys(0);
    roller[15] = 128;
    roller[16] = 1;
    let mut other = turn(5);
    other[3] = 0x61;
    for p in [roller, keys(0), other, [0; 65]] {
        send(&mut t, &s, p);
    }
    assert_eq!(t.report.clicks, [0; 7]);
    assert!(s.apps.take().is_empty() && s.wheel.take().is_empty());
    assert_eq!(
        t.sample(Some(&[0; 64]), Some(1), [0; 2], &s),
        Err(End::Malformed)
    );
}
#[test]
fn missing_denied_or_ambiguous_is_separate_from_routing_without_retry() {
    for result in [AppResult::Missing, AppResult::Ambiguous, AppResult::Denied] {
        let mut t = Trial::new(Kind::Keys);
        let s = Sink::default();
        s.result.set(result);
        send(&mut t, &s, keys(0));
        click(&mut t, &s, 0);
        all(&mut t, &s);
        assert_eq!(t.report.clicks[0], 2);
        assert_eq!(
            s.apps.take(),
            [NormalAction::Chatgpt, NormalAction::Terminal]
        );
        assert!(t.report.routes() && !t.report.passed());
        assert!(t.report.to_string().contains("result=CHECK"));
    }
}
#[test]
fn changed_focus_before_activation_requires_a_new_click() {
    let mut t = Trial::new(Kind::Keys);
    let s = Sink::default();
    s.result.set(AppResult::Cancelled);
    send(&mut t, &s, keys(0));
    click(&mut t, &s, 0);
    assert_eq!(t.report.view.apps, [None; 3]);
    s.result.set(AppResult::Focused);
    click(&mut t, &s, 0);
    assert_eq!(t.report.view.apps, [Some(AppResult::Focused), None, None]);
}
#[test]
fn only_allow_one_acknowledged_wheel_each_way() {
    let mut t = Trial::new(Kind::Keys);
    let s = Sink::default();
    send(&mut t, &s, keys(0));
    s.allow.set(Ok(false));
    send(&mut t, &s, turn(8));
    assert_eq!(t.report.wheel_sent, [false; 2]);
    s.allow.set(Ok(true));
    for d in [0, i16::MAX, 12, 2, i16::MIN, -1] {
        send(&mut t, &s, turn(d));
    }
    assert_eq!(s.wheel.take(), [-120, 120]);
    assert!(t.sample(None, Some(1), [1, 0], &s).is_ok());
    assert_eq!(t.sample(None, Some(1), [2, 1], &s), Err(End::ExtraWheel));
    let mut other = Trial::new(Kind::Keys);
    assert_eq!(
        other.sample(None, Some(1), [0, 1], &s),
        Err(End::ExtraWheel)
    );
    s.allow.set(Err(()));
    send(&mut other, &s, keys(0));
    assert_eq!(
        other.sample(Some(&turn(-1)), Some(1), [0; 2], &s),
        Err(End::Blocked)
    );
}
#[test]
fn real_mode_flow_always_checks_return_before_propagating_capture_failure() {
    for early in [true, false] {
        let mut io = Device {
            reverted: early,
            ..Default::default()
        };
        let clock = io.guide.clock.clone();
        let result = run(
            &mut io,
            || false,
            || {
                let mut t = Trial::new(Kind::Keys);
                all(&mut t, &Sink::default());
                clock.set(19000);
                Ok::<_, ()>(t.report)
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(result.passed(), !early);
        assert_eq!(result.already_hardware, early);
        assert_eq!(result.expected_attempts(), io.writes.len() + 3);
        assert!(!io.software && io.frames.is_empty());
    }
    let mut io = Device::default();
    let result = run(&mut io, || false, || Err("read error")).unwrap();
    assert!(matches!(result, Err("read error")));
    assert!(!io.software);
    for fail in 1..=7 {
        let mut io = Device {
            fail: Some(fail),
            ..Default::default()
        };
        let result = run(&mut io, || false, || Err(()));
        assert!(result.is_err());
        if fail >= 6 {
            assert!(matches!(result, Err(mode::Error::Restore { .. })));
        } else {
            assert!(!io.software);
        }
    }
}

#[test]
fn apps_verify_two_windows_and_separate_crown_dispatch_without_wheel() {
    let mut t = Trial::new(Kind::Apps);
    let sink = Sink::default();
    send(&mut t, &sink, keys(0));
    for i in [2, 3, 4, 6] {
        click(&mut t, &sink, i);
    }
    for delta in [1, -1] {
        send(&mut t, &sink, turn(delta));
    }
    assert_eq!(t.report.clicks, [0; 7]);
    assert!(sink.wheel.take().is_empty());
    sink.result.set(AppResult::Opening);
    click(&mut t, &sink, 0);
    click(&mut t, &sink, 1);
    assert_eq!(t.report.clicks, [1, 0, 0, 0, 0, 0, 0]);
    assert!(!t.report.view.seen[0]);
    t.settle(1, AppResult::Opened);
    assert!(!t.report.view.seen[1]);
    t.settle(0, AppResult::Opened);
    click(&mut t, &sink, 0);
    click(&mut t, &sink, 1);
    assert!(!t.report.view.done);
    assert_eq!(
        sink.apps.take(),
        [NormalAction::Chatgpt, NormalAction::Terminal]
    );
    t.settle(1, AppResult::Opened);
    t.settle(1, AppResult::Denied);
    click(&mut t, &sink, 5);
    t.settle(2, AppResult::Opened);
    assert!(!t.report.view.seen[5]);
    t.settle(2, AppResult::Dispatched);
    assert_eq!(sink.apps.take(), [NormalAction::Crown]);
    assert!(!t.sample(None, None, [0; 2], &sink).unwrap().done);
    assert!(t.sample(None, Some(2), [0; 2], &sink).unwrap().done);
    t.report.end = End::Complete;
    t.report.scans[0].package = Package::Classic;
    t.report.scans[1].package = Package::Terminal;
    t.report.scans[1].requested = true;
    assert!(t.report.passed());
    let text = t.report.to_string();
    assert!(text.contains("Window switches=2/2 | result=MATCH"));
    assert!(!text.contains("Preview only") && !text.contains("dial"));
}

#[test]
fn a_missing_registration_or_timed_out_launch_never_counts_as_a_new_window() {
    for (package, outcome) in [
        (Package::Unified, AppResult::Unverified),
        (Package::Ambiguous, AppResult::Unavailable),
        (Package::Unavailable, AppResult::Unavailable),
        (Package::Missing, AppResult::Unavailable),
    ] {
        let mut t = Trial::new(Kind::Apps);
        let sink = Sink::default();
        send(&mut t, &sink, keys(0));
        sink.result.set(AppResult::Opening);
        click(&mut t, &sink, 1);
        t.report.scans[1].requested = true;
        t.settle(1, AppResult::Opened);
        sink.result.set(if outcome == AppResult::Unverified {
            AppResult::Opening
        } else {
            outcome
        });
        click(&mut t, &sink, 0);
        t.settle(0, outcome);
        t.settle(0, AppResult::Opened);
        sink.result.set(AppResult::Unavailable);
        click(&mut t, &sink, 5);
        t.report.scans[0].package = package;
        assert!(t.sample(None, Some(2), [0; 2], &sink).unwrap().done);
        t.report.end = End::Complete;
        assert!(!t.report.passed());
        assert!(
            t.report
                .to_string()
                .contains("Window switches=1/2 | result=CHECK")
        );
    }
}

#[test]
fn g6_requires_an_uninterrupted_click_and_reports_dispatch_only_once() {
    let mut t = Trial::new(Kind::Apps);
    let s = Sink::default();
    s.result.set(AppResult::Opening);
    send(&mut t, &s, keys(0));
    send(&mut t, &s, keys(32));
    t.sample(None, None, [0; 2], &s).unwrap();
    send(&mut t, &s, keys(0));
    assert!(s.apps.take().is_empty());
    click(&mut t, &s, 5);
    click(&mut t, &s, 5);
    t.settle(2, AppResult::Dispatched);
    click(&mut t, &s, 5);
    assert_eq!(s.apps.take(), [NormalAction::Crown]);
    assert_eq!(t.report.confirmed(), 0);
    let text = t.report.to_string();
    assert!(text.contains("Crown=Some(Dispatched) | visual check required"));
    assert!(!t.report.passed());
}

#[test]
fn missing_crown_link_cannot_pass_even_when_both_windows_switched() {
    let mut t = Trial::new(Kind::Apps);
    let s = Sink::default();
    send(&mut t, &s, keys(0));
    click(&mut t, &s, 0);
    s.result.set(AppResult::Opening);
    click(&mut t, &s, 1);
    t.report.scans[1].requested = true;
    t.settle(1, AppResult::Opened);
    s.result.set(AppResult::Unavailable);
    click(&mut t, &s, 5);
    t.report.end = End::Complete;
    t.report.crown_link = Some(crate::crown_link::Problem::Missing);
    assert!(t.report.routes());
    assert!(!t.report.passed());
    assert!(
        t.report
            .to_string()
            .contains("PWA link=Missing | Crown=Some(Unavailable)")
    );
}

#[test]
fn terminal_needs_a_new_window_and_never_retries_on_a_delayed_or_denied_launch() {
    for result in [
        AppResult::Focused,
        AppResult::Unverified,
        AppResult::Denied,
        AppResult::Opened,
    ] {
        let mut t = Trial::new(Kind::Apps);
        let s = Sink::default();
        send(&mut t, &s, keys(0));
        click(&mut t, &s, 0);
        s.result.set(if result == AppResult::Focused {
            result
        } else {
            AppResult::Opening
        });
        click(&mut t, &s, 1);
        click(&mut t, &s, 1);
        t.settle(1, result);
        t.settle(1, AppResult::Opened);
        click(&mut t, &s, 1);
        s.result.set(AppResult::Dispatched);
        click(&mut t, &s, 5);
        t.report.end = End::Complete;
        assert_eq!(
            s.apps.take(),
            [
                NormalAction::Chatgpt,
                NormalAction::Terminal,
                NormalAction::Crown
            ]
        );
        assert!(!t.report.passed());
        t.report.scans[1].requested = true;
        assert_eq!(t.report.passed(), result == AppResult::Opened);
    }
}

#[test]
fn apps_825c3fb_matches_two_new_windows_and_separate_crown_dispatch() {
    // The fixture records counts, not timing, input order or screen contents.
    let fixture = include_str!("../../tests/fixtures/apps-825c3fb.txt");
    let mut io = Device::default();
    let sink = Sink::default();
    sink.result.set(AppResult::Opening);
    let report = run(
        &mut io,
        || false,
        || {
            let mut t = Trial::new(Kind::Apps);
            send(&mut t, &sink, keys(0));
            for (slot, key) in [0, 1, 5].into_iter().enumerate() {
                click(&mut t, &sink, key);
                t.sample(None, None, [0; 2], &sink).unwrap();
                t.settle(
                    slot,
                    if key == 5 {
                        AppResult::Dispatched
                    } else {
                        AppResult::Opened
                    },
                );
                t.sample(None, Some(1), [0; 2], &sink).unwrap();
            }
            t.report.scans = [
                Scan {
                    package: Package::Unified,
                    requested: true,
                    ..Default::default()
                },
                Scan {
                    terminal: 4,
                    images: 4,
                    eligible: 4,
                    package: Package::Terminal,
                    requested: true,
                    ..Default::default()
                },
            ];
            t.report.end = End::Complete;
            Ok::<_, ()>(t.report)
        },
    )
    .unwrap()
    .unwrap();
    assert!(!io.software && io.frames.is_empty());
    assert_eq!(report.expected_attempts(), io.writes.len() + 3);
    assert_eq!(report.confirmed(), 2);
    assert!(report.passed());
    let mut lines = fixture.lines();
    assert_eq!(
        lines.next().unwrap(),
        format!("Glance HID write attempts={}", report.expected_attempts())
    );
    assert_eq!(
        lines.by_ref().take(5).collect::<Vec<_>>().join("\n"),
        report.to_string()
    );
    assert_eq!(
        lines.next(),
        Some("Mode before cleanup: Software | Hardware return verified")
    );
    assert_eq!(lines.next_back(), Some("ExitCode=0"));
}

#[test]
fn shortcut_batches_are_isolated_one_shot_and_require_four_return_clicks() {
    let mut io = Device::default();
    let s = Sink::default();
    let result = run(
        &mut io,
        || false,
        || {
            let mut t = Trial::new(Kind::Shortcuts);
            s.guide.set(8); // earlier guide clicks never acknowledge a new panel
            send(&mut t, &s, keys(0));
            for i in [0, 1, 5] {
                click(&mut t, &s, i);
            }
            for delta in [1, -1] {
                send(&mut t, &s, turn(delta));
            }
            assert!(s.apps.take().is_empty() && s.wheel.take().is_empty());
            assert_eq!(t.report.clicks, [0; 7]);
            for (slot, key) in [4, 6, 2, 3].into_iter().enumerate() {
                click(&mut t, &s, key);
                assert!(t.report.view.rearm && !t.report.view.done);
                for blocked in [2, 3, 4, 6] {
                    click(&mut t, &s, blocked);
                }
                assert_eq!(s.shortcuts.borrow().len(), slot + 1);
                t.sample(None, None, [0; 2], &s).unwrap();
                assert!(t.sample(None, Some(1), [0; 2], &s).unwrap().rearm);
                s.guide.set(s.guide.get() + 1);
                let v = t.sample(None, Some(1), [0; 2], &s).unwrap();
                assert!(!v.rearm);
                assert_eq!(v.done, slot == 3);
                click(&mut t, &s, key); // a previously sent key stays inactive
                assert!(!t.report.view.rearm);
            }
            assert_eq!(t.report.clicks, [0, 0, 1, 1, 1, 0, 1]);
            t.report.end = End::Complete;
            Ok::<_, ()>(t.report)
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        s.shortcuts.take(),
        [
            Shortcut::Dictation,
            Shortcut::PlayPause,
            Shortcut::Snip,
            Shortcut::ClipboardHistory
        ]
    );
    assert!(result.passed());
    assert!(!io.software && io.frames.is_empty());
    assert_eq!(result.expected_attempts(), io.writes.len() + 3);
    let text = result.to_string();
    assert!(text.contains("sent=4/4") && text.contains("delivery=MATCH | visual check required"));
    assert!(!text.contains("window") && !text.contains("Crown"));
}

#[test]
fn shortcut_overlaps_stale_focus_and_held_keys_do_not_leak() {
    let mut t = Trial::new(Kind::Shortcuts);
    let s = Sink::default();
    for mask in [4, 0, 8, 12, 4, 0, 64] {
        send(&mut t, &s, keys(mask));
    }
    t.sample(None, Some(2), [0; 2], &s).unwrap();
    send(&mut t, &s, keys(0));
    for mask in [4, 0] {
        t.sample(Some(&keys(mask)), None, [0; 2], &s).unwrap();
    }
    assert!(s.shortcuts.borrow().is_empty());
    click(&mut t, &s, 2);
    send(&mut t, &s, keys(8));
    s.guide.set(1);
    t.sample(None, Some(1), [0; 2], &s).unwrap();
    assert!(send(&mut t, &s, keys(0)).rearm);
    s.guide.set(2);
    t.sample(None, None, [0; 2], &s).unwrap();
    assert!(t.sample(None, Some(1), [0; 2], &s).unwrap().rearm);
    s.guide.set(3);
    assert!(!t.sample(None, Some(1), [0; 2], &s).unwrap().rearm);
    assert_eq!(s.shortcuts.take(), [Shortcut::Snip]);
}

#[test]
fn a_refused_shortcut_can_only_be_issued_from_a_fresh_press() {
    let mut t = Trial::new(Kind::Shortcuts);
    let s = Sink::default();
    send(&mut t, &s, keys(0));
    s.delivery.set(Outcome::Cancelled);
    click(&mut t, &s, 3);
    s.delivery.set(Outcome::Sent);
    for _ in 0..2 {
        send(&mut t, &s, keys(0));
    }
    assert_eq!(s.shortcuts.take(), [Shortcut::ClipboardHistory]);
    assert_eq!(t.report.clicks, [0; 7]);
    click(&mut t, &s, 3);
    assert!(t.report.view.rearm);
    t.report.end = End::Enter;
    assert!(!t.report.passed());
}

#[test]
fn partial_shortcuts_end_capture_without_retry_and_restore_keyboard() {
    for (failure, end) in [
        (Outcome::Failed, End::Blocked),
        (Outcome::ReleaseFailed, End::ReleaseFailed),
    ] {
        let mut io = Device::default();
        let s = Sink::default();
        let report = run(
            &mut io,
            || false,
            || {
                let mut t = Trial::new(Kind::Shortcuts);
                s.delivery.set(failure);
                send(&mut t, &s, keys(0));
                send(&mut t, &s, keys(4));
                t.report.end = t.sample(Some(&keys(0)), Some(1), [0; 2], &s).unwrap_err();
                assert_eq!(t.report.end, end);
                click(&mut t, &s, 2);
                click(&mut t, &s, 4);
                Ok::<_, ()>(t.report)
            },
        )
        .unwrap()
        .unwrap();
        assert!(!report.passed() && !io.software);
        assert_eq!(s.shortcuts.take(), [Shortcut::Snip]);
        assert!(report.to_string().contains("Input failure=Snip"));
        assert_eq!(
            report.to_string().contains("WARNING"),
            failure == Outcome::ReleaseFailed
        );
    }
}

#[test]
fn existing_diagnostics_never_send_shortcuts_and_remaps_are_not_guessed() {
    for kind in [Kind::Keys, Kind::Apps, Kind::Shortcuts] {
        let mut t = Trial::new(kind);
        let s = Sink::default();
        if kind == Kind::Shortcuts {
            t.config.actions.normal.swap(2, 4);
        }
        send(&mut t, &s, keys(0));
        for key in [2, 4] {
            click(&mut t, &s, key);
        }
        if kind != Kind::Shortcuts {
            for key in [3, 6] {
                click(&mut t, &s, key);
            }
        }
        assert!(s.shortcuts.take().is_empty());
    }
}

#[test]
fn shortcuts_d6b176e_delivered_all_four_and_restored_the_device() {
    // The fixture has totals only. Order and HID reports here are synthetic.
    let fixture = include_str!("../../tests/fixtures/shortcuts-d6b176e.txt");
    let mut device = Device::default();
    let s = Sink::default();
    let summary = run(
        &mut device,
        || false,
        || {
            let mut t = Trial::new(Kind::Shortcuts);
            send(&mut t, &s, keys(0));
            for i in [2, 3, 4, 6] {
                click(&mut t, &s, i);
                s.guide.set(s.guide.get() + 1);
                t.sample(None, Some(1), [0; 2], &s).unwrap();
            }
            t.report.end = End::Complete;
            Ok::<_, ()>(t.report)
        },
    )
    .unwrap()
    .unwrap();
    assert!(summary.passed() && !device.software);
    assert_eq!(summary.expected_attempts(), device.writes.len() + 3);
    assert_eq!(
        s.shortcuts.take(),
        [
            Shortcut::Snip,
            Shortcut::ClipboardHistory,
            Shortcut::Dictation,
            Shortcut::PlayPause
        ]
    );
    let mut lines = fixture.lines();
    assert_eq!(
        lines.next().unwrap(),
        format!("Glance HID write attempts={}", summary.expected_attempts())
    );
    assert_eq!(
        lines.by_ref().take(2).collect::<Vec<_>>().join("\n"),
        summary.to_string()
    );
    assert_eq!(
        lines.next(),
        Some("Mode before cleanup: Software | Hardware return verified")
    );
    assert_eq!(lines.next_back(), Some("ExitCode=0"));
}

mod terminal {
    use super::*;
    use crate::session::{Route, Shell, ShellState};
    const GUIDE: Foreground = Foreground::Normal(1);
    const TERM: Foreground = Foreground::Terminal(2, None);
    const RETURN: Foreground = Foreground::Normal(3);

    fn bitmap(t: &mut Trial, focus: Foreground, mask: u8) -> View {
        t.terminal_sample(Some(&keys(mask)), focus, 1).unwrap()
    }

    fn press(t: &mut Trial, focus: Foreground, key: usize) -> View {
        bitmap(t, focus, 1 << key);
        bitmap(t, focus, 1 << key); // repeated held state
        bitmap(t, focus, 0)
    }

    #[test]
    fn guide_to_unlinked_terminal_and_back_uses_real_policy_without_an_effect_target() {
        let mut device = Device::default();
        let summary = run(
            &mut device,
            || false,
            || {
                let mut t = Trial::new(Kind::Terminal);
                // Even an enabled config cannot authorize an unlinked foreground.
                t.config.ssh.host = "mock.invalid".into();
                t.config.ssh.allow_co = true;
                assert!(bitmap(&mut t, GUIDE, 0).ready);
                assert!(!press(&mut t, GUIDE, 0).seen[6]);
                for key in [5, 0, 3, 4, 1, 2] {
                    let v = press(&mut t, TERM, key);
                    assert!(v.seen[key] && v.terminal && v.away && !v.done);
                }
                let v = t.terminal_sample(None, RETURN, 2).unwrap();
                assert!(!v.done && !v.away && !v.terminal);
                assert!(!press(&mut t, RETURN, 5).done);
                assert!(press(&mut t, RETURN, 0).done);
                t.report.end = End::Complete;
                Ok::<_, ()>(t.report)
            },
        )
        .unwrap()
        .unwrap();
        assert!(summary.passed() && !device.software && device.frames.is_empty());
        assert_eq!(summary.expected_attempts(), device.writes.len() + 3);
        let text = summary.to_string();
        assert!(text.contains("Terminal detected=true"));
        assert!(text.contains("suppressed=[1, 1, 1, 1, 1, 1] | guide G1 preview=true"));
        assert!(text.contains("Policy=MATCH | dry run only"));
        assert!(!text.contains("mock.invalid"));
    }

    #[test]
    fn a_guide_baseline_is_required_even_if_the_terminal_reported_neutral_first() {
        let mut t = Trial::new(Kind::Terminal);
        assert!(!bitmap(&mut t, TERM, 0).ready);
        assert!(!press(&mut t, TERM, 1).ready);
        assert_eq!(t.report.view.seen, [false; 7]);
        // A second neutral mask in a different foreground is still useful.
        assert!(bitmap(&mut t, GUIDE, 0).ready);
        assert!(press(&mut t, TERM, 1).seen[1]);
    }

    #[test]
    fn terminal_hold_is_cancelled_across_focus_changes_and_other_apps_are_unknown() {
        let mut t = Trial::new(Kind::Terminal);
        bitmap(&mut t, GUIDE, 0);
        for gap in [Foreground::Unknown, Foreground::Terminal(9, None), RETURN] {
            bitmap(&mut t, TERM, 1);
            t.terminal_sample(None, gap, 2).unwrap();
            bitmap(&mut t, TERM, 0);
        }
        for unknown in [
            Foreground::Unknown,
            Foreground::Terminal(0, None),
            Foreground::Normal(0),
        ] {
            let view = press(&mut t, unknown, 5);
            assert!(view.away && !view.terminal);
        }
        for mask in [4, 6, 2, 0, 64, 0] {
            bitmap(&mut t, TERM, mask);
        }
        for delta in [-1, 1] {
            t.terminal_sample(Some(&turn(delta)), TERM, 3).unwrap();
        }
        assert_eq!(t.report.view.seen, [false; 7]);
        assert!(t.report.to_string().contains("cancelled holds=3"));
        assert!(press(&mut t, TERM, 5).seen[5]);
    }

    #[test]
    fn terminal_cannot_issue_effects_enroll_a_shell_or_accept_a_wrong_profile() {
        let route = Route {
            terminal_pane: 1,
            ssh_connection: 2,
            tty: 3,
            tmux_pane: 4,
        };
        let shell = Shell {
            enrolled: route,
            active: route,
            single_pane: true,
            prompt: 5,
            state: ShellState::EmptyPrompt,
        };
        let mut t = Trial::new(Kind::Terminal);
        let sink = Sink::default();
        assert_eq!(
            t.sample(Some(&keys(0)), Some(1), [0; 2], &sink),
            Err(End::Blocked)
        );
        assert_eq!(
            t.terminal_sample(None, Foreground::Terminal(2, Some(shell)), 0),
            Err(End::Blocked)
        );
        assert_eq!(
            t.terminal_sample(Some(&[0; 64]), TERM, 0),
            Err(End::Malformed)
        );
        for kind in [Kind::Apps, Kind::Keys, Kind::Shortcuts] {
            assert_eq!(
                Trial::new(kind).terminal_sample(None, TERM, 0),
                Err(End::Blocked)
            );
        }
        bitmap(&mut t, GUIDE, 0);
        for key in 0..6 {
            press(&mut t, TERM, key);
        }
        t.config.actions.normal[0] = NormalAction::Crown;
        bitmap(&mut t, RETURN, 1);
        assert_eq!(
            t.terminal_sample(Some(&keys(0)), RETURN, 2),
            Err(End::Blocked)
        );
        assert!(
            sink.apps.take().is_empty()
                && sink.shortcuts.take().is_empty()
                && sink.wheel.take().is_empty()
        );
        assert!(!t.report.passed());
    }

    #[test]
    fn repeats_early_return_and_dial_never_replace_a_missing_terminal_key() {
        let mut t = Trial::new(Kind::Terminal);
        bitmap(&mut t, GUIDE, 0);
        for key in [0, 1, 2, 3, 4, 0, 6] {
            press(&mut t, TERM, key);
        }
        assert!(!press(&mut t, RETURN, 0).done);
        assert!(
            t.report
                .to_string()
                .contains("suppressed=[2, 1, 1, 1, 1, 0]")
        );
        press(&mut t, TERM, 5);
        bitmap(&mut t, TERM, 1);
        assert!(!bitmap(&mut t, RETURN, 0).done);
        t.report.end = End::Enter;
        assert!(!t.report.passed());
        assert!(press(&mut t, RETURN, 0).done);
        for end in [End::Deadline, End::Cancelled, End::Malformed, End::Blocked] {
            t.report.end = end;
            assert!(!t.report.passed());
        }
        t.report.end = End::Complete;
        t.report.already_hardware = true;
        assert!(!t.report.passed());
    }

    #[test]
    fn terminal_a994109_suppressed_six_keys_and_restored_guide_policy() {
        // The log records totals. Packet order and the placement of the
        // unclassified visit are synthetic.
        let fixture = include_str!("../../tests/fixtures/terminal-a994109.txt");
        let mut device = Device::default();
        let summary = run(
            &mut device,
            || false,
            || {
                let mut t = Trial::new(Kind::Terminal);
                bitmap(&mut t, GUIDE, 0);
                t.terminal_sample(None, Foreground::Unknown, 1).unwrap();
                for key in 0..6 {
                    press(&mut t, TERM, key);
                }
                press(&mut t, RETURN, 0);
                assert!(t.terminal_sample(None, RETURN, 2).unwrap().done);
                t.report.end = End::Complete;
                Ok::<_, ()>(t.report)
            },
        )
        .unwrap()
        .unwrap();
        assert!(summary.passed() && !device.software && device.frames.is_empty());
        assert_eq!(summary.expected_attempts(), device.writes.len() + 3);
        let mut lines = fixture.lines();
        assert_eq!(
            lines.next().unwrap(),
            format!("Glance HID write attempts={}", summary.expected_attempts())
        );
        assert_eq!(
            lines.by_ref().take(3).collect::<Vec<_>>().join("\n"),
            summary.to_string()
        );
        assert_eq!(
            lines.next(),
            Some("Mode before cleanup: Software | Hardware return verified")
        );
        assert_eq!(lines.next_back(), Some("ExitCode=0"));
    }
}

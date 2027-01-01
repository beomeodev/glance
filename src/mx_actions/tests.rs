use super::*;
use std::cell::RefCell;

const CLICKS: [u8; 4] = [0x53, 0x56, 0xc3, 0xc3];

fn packet(cid: u8) -> [u8; 20] {
    let mut p = [0; 20];
    p[..6].copy_from_slice(&[0x11, 2, 9, 0, 0, cid]);
    p[12..].copy_from_slice(b"private!");
    p
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Lower(u8),
    Restore,
    Toggle(Focus),
}

#[derive(Default)]
struct Mock {
    calls: RefCell<Vec<Call>>,
    initial: u8,
    fail: Option<Call>,
    mismatch: Option<Call>,
}

impl Mock {
    fn record(&self, call: Call, value: u8) -> Result<u8, ()> {
        self.calls.borrow_mut().push(call);
        if self.fail == Some(call) {
            return Err(());
        }
        Ok(value + u8::from(self.mismatch == Some(call)))
    }
}

impl Output for Mock {
    type Error = ();

    fn lower(&self, target: u8) -> Result<u8, ()> {
        self.record(Call::Lower(target), target)
    }

    fn restore(&self) -> Result<u8, ()> {
        self.record(Call::Restore, self.initial)
    }

    fn toggle(&self, from: Focus) -> Result<(), ()> {
        self.record(Call::Toggle(from), 0).map(drop)
    }
}

// Each click releases at (index + 1) seconds. A fourth click requires
// observing the desktop first.
fn click(t: &mut Trial, out: &Mock, index: usize) -> Result<bool, ()> {
    let now = (index as u64 + 1) * 1000;
    let focus = if index == 3 {
        Focus::Desktop
    } else {
        Focus::Guide
    };
    assert!(t.poll(now - 100, focus, GuideState::Open));
    assert!(t.feed(&packet(CLICKS[index]), now - 100, out)?);
    assert_eq!(out.calls.borrow().len(), index);
    assert!(t.poll(now, focus, GuideState::Open));
    t.feed(&packet(0), now, out)
}

fn after(n: usize) -> (Trial, Mock) {
    let mut t = Trial::new(2, 9, 11);
    let out = Mock {
        initial: 11,
        ..Default::default()
    };
    for i in 0..n {
        assert_eq!(click(&mut t, &out, i), Ok(true));
    }
    (t, out)
}

fn assert_stopped(t: &mut Trial, out: &Mock, attempts: usize) {
    for cid in [0, 0x53, 0, 0x56, 0, 0xc3, 0] {
        assert_eq!(t.feed(&packet(cid), SECONDS * 1000 - 1, out), Ok(false));
    }
    assert!(!t.poll(SECONDS * 1000 - 1, Focus::Guide, GuideState::Open));
    assert!(!t.passed());
    assert_eq!(out.calls.borrow().len(), attempts);
}

#[test]
fn four_clicks_confirm_foreground_return_and_exactly_one_effect_per_release() {
    let (mut t, out) = after(0);
    for (i, button) in CLICKS.into_iter().enumerate() {
        if i == 3 {
            assert!(t.poll(3200, Focus::Transient, GuideState::Open));
            assert!(t.poll(3500, Focus::Desktop, GuideState::Open));
        }
        let now = (i as u64 + 1) * 1000;
        for cid in [button, button, 0, 0] {
            assert_eq!(t.feed(&packet(cid), now, &out), Ok(true));
        }
        assert_eq!(t.completed(), i + 1);
        assert_eq!(t.level(), if i == 0 { 10 } else { 11 });
        assert!(!t.passed());
    }
    assert!(t.poll(4100, Focus::Desktop, GuideState::Open));
    assert!(t.poll(4300, Focus::Transient, GuideState::Open));
    assert!(!t.poll(4500, Focus::Guide, GuideState::Open));
    assert!(t.passed());
    assert_eq!(t.feed(&packet(0xc3), 5000, &out), Ok(false));
    assert_eq!(
        *out.calls.borrow(),
        [
            Call::Lower(10),
            Call::Restore,
            Call::Toggle(Focus::Guide),
            Call::Toggle(Focus::Desktop)
        ]
    );
    let text = t.to_string();
    assert!(text.contains("Thumb(00C3)=2/2 | sequence=MATCH"));
    assert!(text.contains("Volume readback: 11 -> 10 -> 11"));
    assert!(text.contains("Shell.ToggleDesktop=2 | desktop seen=true | guide restored=true"));
    assert!(!text.contains("private"));
}

#[test]
fn lower_and_restore_every_valid_start_and_reject_zero_or_invalid_levels() {
    for initial in 0..=u8::MAX {
        let out = Mock {
            initial,
            ..Default::default()
        };
        let mut t = Trial::new(2, 9, initial);
        if !(1..=100).contains(&initial) {
            assert_stopped(&mut t, &out, 0);
            continue;
        }
        let target = initial - if initial <= 11 { 1 } else { 2 };
        assert_eq!(click(&mut t, &out, 0), Ok(true));
        assert_eq!(t.level(), target);
        assert_eq!(click(&mut t, &out, 1), Ok(true));
        assert_eq!(t.level(), initial);
        assert_eq!(*out.calls.borrow(), [Call::Lower(target), Call::Restore]);
    }
}

#[test]
fn held_repeats_and_release_at_deadline_never_dispatch() {
    let (mut t, out) = after(0);
    assert!(t.feed(&packet(0x53), 0, &out).unwrap());
    assert!(t.feed(&packet(0x53), HOLD_MS - 1, &out).unwrap());
    assert!(!t.feed(&packet(0), HOLD_MS, &out).unwrap());
    assert_stopped(&mut t, &out, 0);
    let (mut t, out) = after(1);
    let deadline = SECONDS * 1000;
    assert!(t.feed(&packet(0x56), deadline - 1, &out).unwrap());
    assert!(!t.feed(&packet(0), deadline, &out).unwrap());
    assert_eq!(t.level(), 10);
    assert_eq!(out.calls.borrow().len(), 1);
    let (mut t, out) = after(3);
    assert!(t.poll(3500, Focus::Desktop, GuideState::Open));
    assert!(!t.poll(deadline, Focus::Desktop, GuideState::Open));
    assert_eq!(out.calls.borrow().len(), 3);
}

#[test]
fn unexpected_focus_or_late_transitions_fail_closed() {
    for n in 0..=3 {
        let (mut t, out) = after(n);
        assert!(!t.poll(n as u64 * 1000 + 1, Focus::Other, GuideState::Open));
        assert_stopped(&mut t, &out, n);
    }
    for (n, focus) in [(3, Focus::Desktop), (4, Focus::Guide)] {
        let (mut t, out) = after(n);
        let limit = n as u64 * 1000 + TRANSITION_MS;
        assert!(t.poll(limit - 1, Focus::Transient, GuideState::Open));
        assert!(!t.poll(limit, focus, GuideState::Open));
        assert_stopped(&mut t, &out, n);
    }
    for focus in [Focus::Desktop, Focus::Transient] {
        let (mut t, out) = after(1);
        assert!(!t.poll(1500, focus, GuideState::Open));
        assert_stopped(&mut t, &out, 1);
    }
    for focus in [Focus::Guide, Focus::Transient] {
        let (mut t, out) = after(3);
        assert!(t.poll(3200, Focus::Desktop, GuideState::Open));
        assert!(!t.poll(3400, focus, GuideState::Open));
        assert_stopped(&mut t, &out, 3);
    }
}

#[test]
fn second_thumb_press_before_desktop_is_never_queued() {
    let (mut t, out) = after(3);
    assert!(t.poll(3100, Focus::Guide, GuideState::Open));
    assert!(!t.feed(&packet(0xc3), 3200, &out).unwrap());
    assert!(!t.poll(3500, Focus::Desktop, GuideState::Open));
    assert_stopped(&mut t, &out, 3);
}

#[test]
fn output_failure_or_wrong_readback_never_retries_or_advances() {
    for (i, call) in [
        Call::Lower(10),
        Call::Restore,
        Call::Toggle(Focus::Guide),
        Call::Toggle(Focus::Desktop),
    ]
    .into_iter()
    .enumerate()
    {
        let (mut t, mut out) = after(i);
        out.fail = Some(call);
        assert_eq!(click(&mut t, &out, i), Err(()));
        assert_stopped(&mut t, &out, i + 1);
        if i < 2 {
            let (mut t, mut out) = after(i);
            out.mismatch = Some(call);
            assert_eq!(click(&mut t, &out, i), Ok(false));
            assert_stopped(&mut t, &out, i + 1);
        }
    }
}

#[test]
fn bad_packets_or_wrong_order_never_resume() {
    let mut wrong_slot = packet(0);
    wrong_slot[1] = 1;
    for invalid in [
        &packet(0x53)[..],
        &packet(0xc3),
        &wrong_slot,
        &packet(0)[..7],
    ] {
        let (mut t, out) = after(1);
        assert!(!t.feed(invalid, 1100, &out).unwrap());
        assert_stopped(&mut t, &out, 1);
    }
}

#[test]
fn another_window_may_be_activated_first_during_the_final_return_only() {
    let (mut t, out) = after(4);
    assert!(t.poll(4010, Focus::Other, GuideState::Open));
    assert!(t.poll(4120, Focus::Transient, GuideState::Open));
    assert!(!t.poll(4200, Focus::Guide, GuideState::Open));
    assert!(t.passed());
    assert!(t.to_string().contains("guide foreground=true"));
    assert_eq!(out.calls.borrow().len(), 4);
}

fn returning_after_minimize() -> (Trial, Mock) {
    let (mut t, out) = after(3);
    for (time, cid) in [(3800, 0xc3), (4000, 0)] {
        assert!(t.poll(time, Focus::Desktop, GuideState::Minimized));
        assert!(t.feed(&packet(cid), time, &out).unwrap());
    }
    assert_eq!(out.calls.borrow().len(), 4);
    (t, out)
}

#[test]
fn restored_behind_another_app_requires_an_observed_minimize_and_stable_return() {
    let (mut t, out) = returning_after_minimize();
    assert!(t.poll(4050, Focus::Other, GuideState::Minimized));
    assert!(t.poll(4100, Focus::Other, GuideState::Open));
    assert!(t.poll(4250, Focus::Other, GuideState::Open));
    assert!(t.poll(4300, Focus::Desktop, GuideState::Open));
    assert!(t.poll(4350, Focus::Other, GuideState::Open));
    assert!(t.poll(4350 + RESTORED_MS - 1, Focus::Other, GuideState::Open));
    assert!(!t.passed());
    assert!(!t.poll(4350 + RESTORED_MS, Focus::Other, GuideState::Open));
    assert!(t.passed());
    assert!(
        t.to_string().contains(
            "guide restored=true | minimized before return=true | guide foreground=false"
        )
    );
    assert!(!t.feed(&packet(0xc3), 5000, &out).unwrap());
    assert_eq!(out.calls.borrow().len(), 4);
}

#[test]
fn another_window_alone_never_proves_restoration_or_extends_the_deadline() {
    for (minimized, focus, guide) in [
        (false, Focus::Other, GuideState::Open),
        (true, Focus::Other, GuideState::Hidden),
        (true, Focus::Other, GuideState::Minimized),
        (true, Focus::Transient, GuideState::Open),
        (true, Focus::Desktop, GuideState::Open),
    ] {
        let (mut t, out) = if minimized {
            returning_after_minimize()
        } else {
            after(4)
        };
        assert!(t.poll(4100, focus, guide));
        assert!(t.poll(4000 + TRANSITION_MS - 1, focus, guide));
        assert!(!t.poll(4000 + TRANSITION_MS, focus, guide));
        assert!(t.to_string().contains("stopped=TransitionTimeout"));
        assert_stopped(&mut t, &out, 4);
    }
}

#[test]
fn extra_click_during_final_observation_cannot_send_another_chord() {
    let (mut t, out) = returning_after_minimize();
    assert!(t.poll(4100, Focus::Other, GuideState::Open));
    assert!(!t.feed(&packet(0xc3), 4101, &out).unwrap());
    assert_stopped(&mut t, &out, 4);
}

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
    assert!(t.poll(now - 100, focus));
    assert!(t.feed(&packet(CLICKS[index]), now - 100, out)?);
    assert_eq!(out.calls.borrow().len(), index);
    assert!(t.poll(now, focus));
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
    assert!(!t.poll(SECONDS * 1000 - 1, Focus::Guide));
    assert!(!t.passed());
    assert_eq!(out.calls.borrow().len(), attempts);
}

#[test]
fn four_clicks_require_both_foreground_changes_and_exactly_one_effect_per_release() {
    let (mut t, out) = after(0);
    for (i, button) in CLICKS.into_iter().enumerate() {
        if i == 3 {
            assert!(t.poll(3200, Focus::Transient));
            assert!(t.poll(3500, Focus::Desktop));
        }
        let now = (i as u64 + 1) * 1000;
        for cid in [button, button, 0, 0] {
            assert_eq!(t.feed(&packet(cid), now, &out), Ok(true));
        }
        assert_eq!(t.completed(), i + 1);
        assert_eq!(t.level(), if i == 0 { 10 } else { 11 });
        assert!(!t.passed());
    }
    assert!(t.poll(4100, Focus::Desktop));
    assert!(t.poll(4300, Focus::Transient));
    assert!(!t.poll(4500, Focus::Guide));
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
    assert!(text.contains("Win+D sent=2 | desktop seen=true | guide restored=true"));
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
    assert!(t.poll(3500, Focus::Desktop));
    assert!(!t.poll(deadline, Focus::Desktop));
    assert_eq!(out.calls.borrow().len(), 3);
}

#[test]
fn unexpected_focus_or_late_transitions_fail_closed() {
    for n in 0..=4 {
        let (mut t, out) = after(n);
        assert!(!t.poll(n as u64 * 1000 + 1, Focus::Other));
        assert_stopped(&mut t, &out, n);
    }
    for (n, focus) in [(3, Focus::Desktop), (4, Focus::Guide)] {
        let (mut t, out) = after(n);
        let limit = n as u64 * 1000 + TRANSITION_MS;
        assert!(t.poll(limit - 1, Focus::Transient));
        assert!(!t.poll(limit, focus));
        assert_stopped(&mut t, &out, n);
    }
    for focus in [Focus::Desktop, Focus::Transient] {
        let (mut t, out) = after(1);
        assert!(!t.poll(1500, focus));
        assert_stopped(&mut t, &out, 1);
    }
    for focus in [Focus::Guide, Focus::Transient] {
        let (mut t, out) = after(3);
        assert!(t.poll(3200, Focus::Desktop));
        assert!(!t.poll(3400, focus));
        assert_stopped(&mut t, &out, 3);
    }
}

#[test]
fn second_thumb_press_before_desktop_is_never_queued() {
    let (mut t, out) = after(3);
    assert!(t.poll(3100, Focus::Guide));
    assert!(!t.feed(&packet(0xc3), 3200, &out).unwrap());
    assert!(!t.poll(3500, Focus::Desktop));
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

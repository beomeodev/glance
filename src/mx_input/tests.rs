use super::*;

fn trial() -> Trial {
    Trial::new(Reports::new(2, 9, Some(8), Some(16)))
}

fn side(cid: u8) -> [u8; 20] {
    let mut p = [0; 20];
    p[..6].copy_from_slice(&[0x11, 2, 9, 0, 0, cid]);
    p[12..].copy_from_slice(b"private!");
    p
}

fn native() -> Native {
    let mut n = Native::default();
    for horizontal in [true, false] {
        for delta in [1, -1] {
            n.wheel(horizontal, delta);
        }
    }
    for button in 0..3 {
        n.button(button, true);
        n.button(button, false);
    }
    n
}

fn pair(t: &mut Trial, n: Native) {
    for (ms, cid) in [(100, 0x53), (200, 0), (300, 0x56), (400, 0)] {
        assert!(t.advance(ms, Some(&side(cid)), n, true, true));
    }
    assert_eq!(t.completed(), 2);
}

#[test]
fn requires_real_windows_directions_and_complete_clicks_not_receiver_counts() {
    for i in 0..7 {
        let mut n = native();
        match i {
            0..=1 => n.horizontal[i] = 0,
            2..=3 => n.vertical[i - 2] = 0,
            _ => n.clicks[i - 4] = 0,
        }
        assert!(!n.ready());
        let mut t = trial();
        pair(&mut t, n);
        let mut wheel = side(0);
        wheel[2] = 16;
        wheel[8] = 2;
        for ms in [500, 600, 700] {
            assert!(t.advance(ms, Some(&wheel), n, true, true));
        }
        assert!(t.advance(29_999, None, n, true, true));
        t.timeout();
        assert!(!t.passed());
        assert!(t.to_string().contains("thumbWheel=3"));
        assert!(t.to_string().contains("stopped=Deadline"));
    }
}

#[test]
fn accepts_complete_input_only_after_settling_and_handles_reader_deadline() {
    let mut t = trial();
    let n = native();
    assert!(n.ready());
    pair(&mut t, n);
    assert!(!t.passed());
    assert!(t.advance(1149, None, n, true, true));
    assert!(!t.advance(1150, None, n, true, true));
    t.timeout();
    assert!(t.passed());
    let log = t.to_string();
    assert!(log.contains("Guide wheels: left=1 right=1 up=1 down=1"));
    assert!(log.contains("middle=1 | navigation messages=0"));
    assert!(log.contains("Guide input=MATCH"));
    assert!(!log.contains("private"));
    let mut t = trial();
    pair(&mut t, n);
    assert!(!t.advance(30_000, None, n, true, true));
    assert!(!t.passed());
}

#[test]
fn pending_input_or_delayed_navigation_prevents_early_success() {
    let mut t = trial();
    let mut n = native();
    pair(&mut t, n);
    assert!(t.advance(1150, None, n, true, false));
    assert!(t.advance(1200, None, n, true, true));
    n.navigation();
    assert!(t.advance(1949, None, n, true, true));
    assert!(t.advance(1950, None, n, true, true));
    assert!(!t.advance(2699, None, n, true, true));
    assert!(!t.passed());
    assert!(t.to_string().contains("stopped=Navigation"));
}

#[test]
fn requires_pointer_in_guide_on_each_side_edge_and_stops_on_focus_loss() {
    for outside in 0..4 {
        let mut t = trial();
        for (i, cid) in [0x53, 0, 0x56, 0].into_iter().enumerate() {
            let ok = t.advance(100, Some(&side(cid)), native(), i != outside, true);
            assert_eq!(ok, i < outside);
        }
        assert!(!t.passed());
        assert!(t.to_string().contains("stopped=PointerOutside"));
    }
    let mut t = trial();
    let mut n = native();
    pair(&mut t, n);
    n.stopped = true;
    assert!(!t.advance(1150, None, n, true, true));
    assert!(!t.passed());
    assert!(t.to_string().contains("stopped=Interrupted"));
}

#[test]
fn stale_foreign_unclassified_or_unexpected_input_cannot_pass() {
    for (byte, value) in [(1, 3), (2, 15), (3, 0x08), (5, 0x56), (5, 0xc3)] {
        let mut t = trial();
        let mut p = side(0x53);
        p[byte] = value;
        assert!(!t.advance(100, Some(&p), native(), true, true));
        assert!(!t.advance(1150, None, native(), true, true));
        assert!(!t.passed());
        assert!(!format!("{t:?}").contains("private"));
    }
    let mut t = trial();
    pair(&mut t, native());
    assert!(!t.advance(1150, Some(&side(0x53)), native(), true, true));
    assert!(!t.passed());
}

#[test]
fn zero_wheel_or_orphan_release_does_not_count_and_held_click_delays_completion() {
    let mut n = Native::default();
    n.wheel(true, 0);
    n.button(2, false);
    assert_eq!(n, Native::default());
    n.wheel(false, i16::MIN);
    n.wheel(true, i16::MAX);
    assert_eq!(n.horizontal, [0, 1]);
    assert_eq!(n.vertical, [1, 0]);
    let mut n = native();
    n.button(0, true);
    assert!(!n.ready());
    let mut t = trial();
    pair(&mut t, n);
    assert!(t.advance(1150, None, n, true, true));
    n.button(0, false);
    assert!(t.advance(1200, None, n, true, true));
    assert!(!t.advance(1950, None, n, true, true));
    assert!(t.passed());
}

#[test]
fn native_messages_alone_do_not_prove_bolt_button_delivery() {
    let mut t = trial();
    let n = native();
    assert!(t.advance(100, None, n, true, true));
    assert!(t.advance(1200, Some(&side(0x53)), n, true, true));
    assert!(t.advance(2200, None, n, true, true));
    t.timeout();
    assert!(!t.passed());
    assert_eq!(t.completed(), 0);
}

#[test]
fn wheel_notifications_cannot_fill_in_for_missing_windows_scroll_in_9ea909f() {
    // Reproduce the counts with synthetic rotations. The original trial
    // did not capture rotation signs, phases, or individual times.
    let mut t = trial();
    let mut n = native();
    n.horizontal = [0, 0];
    n.vertical = [4, 3];
    let mut event = side(0);
    event[2] = 16;
    event[8] = 2;
    for i in 0..388 {
        let delta: i16 = if i < 194 { 12 } else { -12 };
        event[4..6].copy_from_slice(&delta.to_be_bytes());
        assert!(t.advance(i / 5, Some(&event), n, true, true));
    }
    event[2] = 9;
    event[3] = 0x20;
    for i in 0..10 {
        assert!(t.advance(80 + i, Some(&event), n, true, true));
    }
    pair(&mut t, n);
    t.timeout();
    assert!(!t.passed());
    let log = t.to_string();
    assert!(log.contains("sequence=MATCH"));
    assert!(log.contains("thumbWheel=388 buttonAux=10"));
    assert!(log.contains("left=0 right=0 up=3 down=4"));
    assert!(log.contains("stopped=Deadline"));
}

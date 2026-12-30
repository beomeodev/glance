use super::*;

fn report(cid: u16) -> [u8; 20] {
    let mut r = [0; 20];
    r[..4].copy_from_slice(&[0x11, 2, 9, 0]);
    r[4..6].copy_from_slice(&cid.to_be_bytes());
    r[12..].copy_from_slice(b"private!");
    r
}

#[test]
fn ordered_presses_and_releases_use_the_fresh_slot_and_feature() {
    for (slot, index) in [(2, 9), (6, 0x13)] {
        let mut c = Capture::new(slot, index);
        for (step, cid) in [0x53, 0, 0x56, 0, 0xc3, 0].into_iter().enumerate() {
            assert!(!c.passed());
            assert_eq!(c.completed(), step / 2);
            let mut r = report(cid);
            r[1..3].copy_from_slice(&[slot, index]);
            assert!(c.feed(&r));
        }
        assert!(c.passed());
        assert_eq!(c.completed(), 3);
        assert_eq!(
            c.to_string(),
            "Down/up: Back(0053)=1/1 Forward(0056)=1/1 Thumb(00C3)=1/1 | sequence=MATCH"
        );
    }
}

#[test]
fn no_notifications_neutral_or_held_are_not_success() {
    let mut c = Capture::new(2, 9);
    assert!(!c.passed());
    assert!(c.feed(&report(0)));
    assert!(!c.passed());
    for cid in [0x53, 0, 0x56, 0, 0xc3] {
        assert!(c.feed(&report(cid)));
    }
    assert!(!c.passed());
    assert!(c.to_string().contains("Thumb(00C3)=1/0"));
}

#[test]
fn repeats_and_other_notifications_do_not_add_edges_or_release_a_button() {
    let mut c = Capture::new(2, 9);
    for cid in [0, 0x53, 0, 0x56, 0, 0xc3, 0] {
        assert!(c.feed(&report(cid)));
        for code in [0x10, 0x20] {
            let mut r = report(0x1234);
            r[3] = code;
            r[4..12].copy_from_slice(b"private!");
            assert!(c.feed(&r));
        }
        let mut other = report(0x53);
        other[2] = 8;
        assert!(c.feed(&other));
        assert!(c.feed(&[0x10, 2, 8, 0, 1, 2, 3]));
        assert!(c.feed(&report(cid)));
    }
    assert!(c.passed());
    assert_eq!(c.edges, [[1, 1]; 3]);
    assert!(!c.to_string().contains("private"));
    assert!(!c.feed(&report(0x53))); // late extra press
    assert!(!c.passed());
}

#[test]
fn invalid_target_stale_replies_and_wrong_slots_are_terminal() {
    for (slot, index) in [(0, 9), (7, 9), (2, 0), (2, 0x80), (2, 0xff)] {
        let mut c = Capture::new(slot, index);
        assert!(!c.feed(&report(0x53)));
    }
    for (position, value) in [(0, 0x10), (0, 0), (1, 1), (1, 0xff), (3, 8), (3, 0x2e)] {
        let mut c = Capture::new(2, 9);
        let mut r = report(0x53);
        r[position] = value;
        assert!(!c.feed(&r));
        assert!(!c.feed(&report(0x53)));
        assert_eq!(c.edges, [[0; 2]; 3]);
        assert!(!c.passed());
    }
}

#[test]
fn reject_short_truncated_oversized_and_invalid_lists() {
    for size in (0..=21).filter(|n| *n != 20) {
        let mut r = report(0x53).to_vec();
        r.resize(size, 0);
        assert!(!Capture::new(2, 9).feed(&r));
    }
    assert!(!Capture::new(2, 9).feed(&[0x10, 2, 9, 0, 0, 0x53, 0]));
    for offset in [6, 8, 10] {
        for first in [0, 0x53, 0x56] {
            let mut r = report(first);
            r[offset + 1] = 0x53;
            assert!(!Capture::new(2, 9).feed(&r));
        }
    }
}

#[test]
fn no_inferred_release_for_replacement_or_unexpected_buttons() {
    for unexpected in [0x56, 0x50, 0x5300, 0xdead, 0xffff] {
        let mut c = Capture::new(2, 9);
        assert!(c.feed(&report(0x53)));
        assert!(!c.feed(&report(unexpected)));
        assert!(!c.feed(&report(0)));
        assert_eq!(c.edges[0], [1, 0]);
        assert!(!c.to_string().contains(&format!("{unexpected:04X}=")));
    }
}

#[test]
fn wrong_order_stops_even_with_later_correct_input() {
    let mut c = Capture::new(2, 9);
    assert!(!c.feed(&report(0x56)));
    assert!(c.to_string().contains("Forward(0056)=1/0"));
    for cid in [0, 0x53, 0, 0x56, 0, 0xc3, 0] {
        assert!(!c.feed(&report(cid)));
    }
    assert!(!c.passed());
    assert_eq!(c.edges, [[0, 0], [1, 0], [0, 0]]);
}

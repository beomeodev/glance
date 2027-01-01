use super::*;
use crate::mx_probe::WheelMode;

fn info() -> WheelInfo {
    WheelInfo {
        native: 18,
        diverted: 120,
        positive_right: false,
        inverted: false,
        mode: WheelMode::Diverted,
    }
}

fn trial() -> Trial {
    Trial::new(Reports::new(2, 9, Some(8), Some(16)), info()).unwrap()
}

fn wheel(delta: i16) -> [u8; 20] {
    let mut p = [0; 20];
    p[..4].copy_from_slice(&[0x11, 2, 16, 0]);
    p[4..6].copy_from_slice(&delta.to_be_bytes());
    p[8] = 2;
    p[9] = 0x06;
    p[10..].copy_from_slice(b"not-logged");
    p
}

fn tick(t: &mut Trial, ms: u64, delta: Option<i16>, mask: Option<u8>, sent: &mut Vec<i32>) -> bool {
    t.advance(ms, delta.map(wheel).as_ref(), mask, true, |d| {
        sent.push(d);
        Ok::<_, ()>(())
    })
    .unwrap()
}

#[test]
fn title_accepts_only_the_active_run_and_the_defined_states() {
    let nonce = "a1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4";
    let parse = |s: &str| title(nonce, &s.encode_utf16().collect::<Vec<_>>());
    for tag in ["W0", "A0", "A1", "A2", "A3", "A7", "X7"] {
        let s = format!("Glance-{nonce}-{tag} 가로 휠 - Browser");
        let expected = Some((tag.as_bytes()[0], tag.as_bytes()[1] - b'0'));
        assert_eq!(parse(&s), expected);
        assert_eq!(parse(&s[..43]), expected);
        for stop in 0..43 {
            assert_eq!(parse(&s[..stop]), None);
        }
    }
    for tag in ["X9", "W1", "A5", "a0", "A:", "Q1", "A70", "A７"] {
        assert_eq!(parse(&format!("Glance-{nonce}-{tag} test")), None);
    }
    assert_eq!(parse(&format!("Other Glance-{nonce}-A0 test")), None);
    assert_eq!(
        parse("Glance-00000000000000000000000000000000-A0 test"),
        None
    );
    assert_eq!(title("", &[]), None);
}

#[test]
fn native_or_unverified_device_settings_do_not_arm() {
    for i in [
        WheelInfo {
            native: 0,
            ..info()
        },
        WheelInfo {
            diverted: 121,
            ..info()
        },
        WheelInfo {
            positive_right: true,
            ..info()
        },
        WheelInfo {
            inverted: true,
            ..info()
        },
        WheelInfo {
            mode: WheelMode::Native,
            ..info()
        },
    ] {
        assert!(Trial::new(Reports::new(2, 9, Some(8), Some(16)), i).is_none());
    }
}

#[test]
fn both_orders_are_capped_and_require_browser_and_hid_quiet() {
    for d in [-1i16, 1] {
        let mut t = trial();
        let mut sent = vec![];
        let first = if d > 0 { 1 } else { 2 };
        assert!(tick(&mut t, 0, None, Some(0), &mut sent));
        for i in 1..=6 {
            assert!(tick(&mut t, i * 10, Some(d), Some(0), &mut sent));
            assert!(sent.is_empty());
        }
        assert!(tick(&mut t, 70, Some(d), Some(0), &mut sent));
        // A reversal before the first browser acknowledgement cannot enqueue a step.
        assert!(tick(&mut t, 80, Some(-d * 80), Some(0), &mut sent));
        assert!(tick(&mut t, 90, None, Some(first), &mut sent));
        for ms in 100..300 {
            assert!(tick(&mut t, ms, Some(d * 10), Some(first), &mut sent));
        }
        assert_eq!(sent, [-120 * i32::from(d)]);
        assert!(tick(&mut t, 300, Some(-d * 10), Some(first), &mut sent));
        assert!(tick(&mut t, 310, None, Some(3), &mut sent));
        assert!(tick(&mut t, 1099, None, Some(3), &mut sent));
        assert!(tick(&mut t, 1100, Some(1), Some(7), &mut sent));
        assert!(tick(&mut t, 1849, None, Some(7), &mut sent));
        assert!(!t.passed());
        assert!(t.advance(1850, None, Some(7), false, |_| Err(())).unwrap());
        assert!(!tick(&mut t, 1851, None, Some(7), &mut sent));
        assert!(!tick(&mut t, 1860, Some(-12), Some(7), &mut sent));
        assert!(t.passed());
        assert_eq!(sent, [-120 * i32::from(d), 120 * i32::from(d)]);
        assert!(
            t.to_string()
                .contains("pageQuiet750ms=true wheelQuiet750ms=true | scroll=MATCH")
        );
        assert!(!format!("{t:?}").contains("not-logged"));
    }
}

#[test]
fn no_delayed_step_from_a_pause_reversal_inactive_or_pending_report() {
    let mut t = trial();
    let mut sent = vec![];
    assert!(tick(&mut t, 0, Some(30), None, &mut sent));
    assert!(tick(&mut t, 1, Some(30), Some(0), &mut sent));
    for (ms, d) in [(2, 6), (3, -6), (4, 6), (310, 1)] {
        assert!(tick(&mut t, ms, Some(d), Some(0), &mut sent));
    }
    let mut p = wheel(100);
    p[8] = 0;
    assert!(
        t.advance(320, Some(&p), Some(0), true, |_| Err(()))
            .unwrap()
    );
    assert!(
        t.advance(330, Some(&wheel(50)), Some(0), false, |_| Err(()))
            .unwrap()
    );
    assert!(tick(&mut t, 340, Some(0), Some(0), &mut sent));
    assert!(tick(&mut t, 900, None, Some(0), &mut sent));
    assert!(sent.is_empty());
}

#[test]
fn unsolicited_navigation_wrong_direction_and_loss_of_focus_stop_the_trial() {
    for mask in [None, Some(2), Some(3), Some(7), Some(4)] {
        let mut t = trial();
        let mut sent = vec![];
        assert!(tick(&mut t, 0, None, Some(0), &mut sent));
        assert!(tick(&mut t, 100, Some(10), Some(0), &mut sent));
        assert!(!tick(&mut t, 200, Some(-10), mask, &mut sent));
        assert!(!tick(&mut t, 300, Some(-10), Some(1), &mut sent));
        assert_eq!(sent, [-120]);
        assert!(!t.passed());
    }
}

#[test]
fn no_matching_page_no_transmission_and_no_retry_after_failure() {
    let mut t = trial();
    let mut sent = vec![];
    assert!(tick(&mut t, 0, Some(10), None, &mut sent));
    assert!(!tick(&mut t, 30_000, Some(10), None, &mut sent));
    assert!(t.to_string().contains("stopped=NoTarget"));
    let mut t = trial();
    assert!(tick(&mut t, 1, None, Some(0), &mut sent));
    assert_eq!(
        t.advance(100, Some(&wheel(i16::MIN)), Some(0), true, |d| {
            assert_eq!(d, 120);
            Err("blocked")
        }),
        Err("blocked")
    );
    assert!(!tick(&mut t, 101, Some(-20), Some(0), &mut sent));
    assert!(sent.is_empty());
    assert!(!t.passed());
    assert!(t.to_string().contains("stopped=SendFailed"));
}

#[test]
fn controller_errors_foreign_slots_and_button_activity_never_emit_wheel_input() {
    for (byte, bad) in [
        (0, 0x10),
        (1, 3),
        (2, 17),
        (2, 9),
        (3, 0x01),
        (8, 4),
        (9, 0x80),
    ] {
        let mut t = trial();
        let mut p = wheel(20);
        p[byte] = bad;
        assert!(t.advance(0, None, Some(0), true, |_| Err(())).unwrap());
        assert!(!t.advance(1, Some(&p), Some(0), true, |_| Err(())).unwrap());
        assert!(!t.passed());
    }
}

#[test]
fn browser_trial_with_observed_report_count_sends_only_one_tick_each_way() {
    // 161a654 reported the aggregate count only. These intervals, order,
    // rotation amounts and browser acknowledgement times are synthetic.
    let mut t = trial();
    let mut sent = vec![];
    assert!(tick(&mut t, 0, None, Some(0), &mut sent));
    for i in 1..=68 {
        let delta = if i <= 34 { 1 } else { -1 };
        let mask = match i {
            1..=8 => 0,
            9..=42 => 1,
            _ => 3,
        };
        assert!(tick(&mut t, 10 * i, Some(delta), Some(mask), &mut sent));
    }
    assert!(tick(&mut t, 1429, None, Some(7), &mut sent));
    assert!(!tick(&mut t, 1430, None, Some(7), &mut sent));
    assert!(t.passed());
    assert_eq!(sent, [-120, 120]);
    let result = t.to_string();
    assert!(result.contains("battery=0 thumbWheel=68 buttonAux=0"));
    assert!(result.contains("left=1 right=1 | armed=true"));
    assert!(result.contains(
        "left=true right=true | pageQuiet750ms=true wheelQuiet750ms=true | scroll=MATCH"
    ));
}

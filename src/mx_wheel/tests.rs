use super::*;

fn info(mode: WheelMode) -> WheelInfo {
    WheelInfo {
        native: 20,
        diverted: 2000,
        positive_right: true,
        inverted: false,
        mode,
    }
}

fn trial(mode: WheelMode) -> Trial {
    Trial::new(Reports::new(2, 9, Some(8), Some(16)), info(mode))
}

fn wheel(rotation: i16) -> [u8; 20] {
    let mut p = [0; 20];
    p[..4].copy_from_slice(&[0x11, 2, 16, 0]);
    p[4..6].copy_from_slice(&rotation.to_be_bytes());
    p[8] = 2;
    p[9] = 6;
    p[12..].copy_from_slice(b"private!");
    p
}

fn advance(t: &mut Trial, ms: u64, p: Option<&[u8; 20]>, n: Native) -> bool {
    t.displayed(t.view());
    t.advance(ms, p, n, true, true)
}

#[test]
fn notification_volume_alone_cannot_pass_or_create_motion() {
    // 9ea909f reported 388 wheel notifications but did not log any signs.
    // Model the extreme case where none represented a usable rotation.
    let mut t = trial(WheelMode::Diverted);
    let n = Native::default();
    for i in 0..388 {
        let mut p = wheel(if i % 2 == 0 { 0 } else { 10 });
        p[8] = 0;
        assert!(advance(&mut t, 20 * i, Some(&p), n));
    }
    assert!(advance(&mut t, 14_999, None, n));
    assert!(!advance(&mut t, 15_000, None, n));
    assert_eq!(t.view().offset, 0);
    assert!(!t.passed());
    let log = t.to_string();
    assert!(log.contains("thumbWheel=388"));
    assert!(log.contains("zero=194 inactiveNonzero=194"));
    assert!(log.contains("stopped=Deadline"));
}

#[test]
fn diverted_wheel_moves_only_preview_and_requires_visible_bidirectional_travel() {
    let mut t = trial(WheelMode::Diverted);
    let n = Native::default();
    for (i, phase, rotation) in [(0, 1, 100), (1, 2, 100), (2, 3, -100)] {
        let mut p = wheel(rotation);
        p[8] = phase;
        assert!(advance(&mut t, i * 100, Some(&p), n));
    }
    assert_eq!(t.view().offset, 48);
    assert!(!t.view().left && t.view().right);
    assert!(advance(&mut t, 250, None, n));
    assert!(t.view().left && t.view().right);
    assert!(advance(&mut t, 999, None, n));
    assert!(!advance(&mut t, 1000, None, n));
    t.timeout();
    assert!(t.passed());
    let log = format!("{t:?}");
    assert!(log.contains("source=HID++"));
    assert!(log.contains("negative=1 positive=2"));
    assert!(log.contains("Windows horizontal: left=0 right=0"));
    assert!(!log.contains("private"));
}

#[test]
fn native_messages_move_preview_without_any_diverted_data() {
    let mut t = trial(WheelMode::Native);
    let mut n = Native::default();
    n.wheel(false, 120);
    assert!(advance(&mut t, 50, None, n));
    assert_eq!(t.view().offset, 0);
    n.wheel(true, -120);
    assert!(advance(&mut t, 100, Some(&wheel(0)), n));
    assert_eq!(t.view().offset, -48);
    n.wheel(true, 60);
    assert!(advance(&mut t, 200, None, n));
    assert_eq!(t.view().offset, -24);
    assert!(advance(&mut t, 300, None, n));
    assert!(!advance(&mut t, 1050, None, n));
    assert!(t.passed());
    let log = t.to_string();
    assert!(log.contains("Windows horizontal: left=1 right=1"));
    assert!(log.contains("source=Windows"));
}

#[test]
fn simultaneous_sources_never_generate_double_scroll() {
    let mut n = Native::default();
    n.wheel(true, 120);
    for mode in [WheelMode::Diverted, WheelMode::Native] {
        let mut t = trial(mode);
        assert!(!advance(&mut t, 100, Some(&wheel(100)), n));
        assert!(!t.passed());
        assert!(t.to_string().contains("MixedSources"));
        let offset = t.view().offset;
        assert!(matches!(offset, 0 | 48));
        assert!(!advance(&mut t, 150, Some(&wheel(-100)), n));
        assert_eq!(t.view().offset, offset);
    }
}

#[test]
fn residuals_sign_and_limits_are_safe_for_small_and_extreme_inputs() {
    for right in [true, false] {
        for inverted in [true, false] {
            let mut i = info(WheelMode::Diverted);
            i.positive_right = right;
            i.inverted = inverted;
            i.native = 1;
            let mut r = Rotation::default();
            let total: i64 = (0..2000).map(|_| r.units(i, 1)).sum();
            assert_eq!(total, if right { 120 } else { -120 });
            assert_eq!(r.remainder, 0);
            assert_eq!(r.units(i, -2000), -total);
        }
    }
    let mut t = trial(WheelMode::Diverted);
    t.info.native = u16::MAX;
    t.info.diverted = 1;
    t.info.positive_right = false;
    let n = Native::default();
    assert!(advance(&mut t, 100, Some(&wheel(i16::MIN)), n));
    assert_eq!(t.view().offset, 4096);
    assert!(advance(&mut t, 200, Some(&wheel(i16::MAX)), n));
    assert_eq!(t.view().offset, -4096);
    let mut i = t.info;
    i.diverted = 0;
    let mut t = Trial::new(Reports::new(2, 9, None, Some(16)), i);
    assert!(!advance(&mut t, 100, Some(&wheel(1)), n));
    assert_eq!(t.view().offset, 0);
}

#[test]
fn tiny_jitter_and_unpainted_reversals_do_not_pass() {
    let mut t = trial(WheelMode::Diverted);
    let n = Native::default();
    for (i, delta) in [1, -1, 2, -2].into_iter().enumerate() {
        assert!(advance(&mut t, i as u64, Some(&wheel(delta)), n));
    }
    for delta in [100, -100] {
        assert!(t.advance(50, Some(&wheel(delta)), n, true, true));
    }
    assert!(advance(&mut t, 1000, None, n));
    assert!(!t.view().left && !t.view().right);
    t.timeout();
    assert!(!t.passed());
}

#[test]
fn rejected_input_outside_pointer_and_focus_loss_are_sticky() {
    let n = Native::default();
    for (byte, value) in [
        (0, 0x10),
        (1, 1),
        (2, 17),
        (3, 1),
        (8, 4),
        (9, 0x80),
        (2, 9),
    ] {
        let mut t = trial(WheelMode::Diverted);
        let mut p = wheel(100);
        p[byte] = value;
        assert!(!advance(&mut t, 100, Some(&p), n));
        assert!(!advance(&mut t, 200, Some(&wheel(10)), n));
        assert_eq!(t.view().offset, 0);
        assert!(!t.passed());
    }
    let mut t = trial(WheelMode::Diverted);
    assert!(!t.advance(50, Some(&wheel(100)), n, false, true));
    assert!(t.to_string().contains("PointerOutside"));
    let mut t = trial(WheelMode::Diverted);
    let mut stopped = n;
    stopped.stopped = true;
    assert!(!advance(&mut t, 100, Some(&wheel(100)), stopped));
    assert_eq!(t.view().offset, 0);
}

#[test]
fn a_pending_report_delays_completion_until_the_stream_is_quiet() {
    let mut t = trial(WheelMode::Diverted);
    let n = Native::default();
    assert!(advance(&mut t, 10, Some(&wheel(-50)), n));
    assert!(advance(&mut t, 30, Some(&wheel(50)), n));
    assert!(advance(&mut t, 50, None, n));
    assert!(t.advance(800, None, n, true, false));
    assert!(advance(&mut t, 850, None, n));
    assert!(advance(&mut t, 1599, None, n));
    assert!(!advance(&mut t, 1600, None, n));
    assert!(t.passed());
}

#[test]
fn observed_diverted_counts_show_both_directions_without_proving_settle() {
    // a053e41 logged counts, not packet order, magnitudes or times. Use two
    // synthetic schedules with the same totals and different final quiet time.
    for (start, expected_pass) in [(1000, true), (10700, false)] {
        let info = WheelInfo {
            native: 18,
            diverted: 120,
            positive_right: false,
            inverted: false,
            mode: WheelMode::Diverted,
        };
        let mut t = Trial::new(Reports::new(2, 9, Some(8), Some(16)), info);
        let n = Native::default();
        for i in 0..426 {
            let delta = match i {
                0..=40 => 0,
                41..=278 => -1,
                _ => 1,
            };
            assert!(advance(&mut t, start + i * 10, Some(&wheel(delta)), n));
        }
        let last = start + 4250;
        assert!(advance(&mut t, last + 20, None, n));
        assert!(t.view().left && t.view().right);
        assert_eq!(t.view().offset, 655);
        assert!(!advance(&mut t, (last + 750).min(15_000), None, n));
        assert_eq!(t.passed(), expected_pass);
        let report = t.to_string();
        assert!(report.contains("negative=238 positive=147 zero=41"));
        assert!(report.contains("Windows horizontal: left=0 right=0"));
        assert_eq!(report.contains("stopped=Deadline"), !expected_pass);
    }
}

use super::*;
use crate::{
    bragi::REPORT_LEN,
    config::Config,
    light_trial::Failure,
    mode::{self, Transport},
    settings_trial::Draft,
    status_trial::{
        Error,
        mock::{Device, Window},
    },
};

fn prepare(lights: Lights) -> Option<Preview> {
    Preview::prepare(
        lights,
        [Some(11.), Some(49.), Some(72.)],
        Locks {
            caps: Some(false),
            num: Some(true),
            scroll: Some(false),
        },
    )
}

fn pixel(report: &[u8; REPORT_LEN], index: usize) -> &[u8] {
    &report[10 + index * 3..13 + index * 3]
}

#[test]
fn apply_c360108_replays_the_windows_ack_and_return_summary() {
    // The report contains no saved percentages, metrics or observed colors.
    // Replay the five phases with synthetic settings and device responses.
    let mut lights = Config::default().lights;
    lights.brightness_pct = 71;
    lights.dim_factor_pct = 34;
    lights.idle_enabled = true;
    let plan = prepare(lights).unwrap();
    let mut io = Device::default();
    let result = run(&mut io, &Window::default(), &plan).unwrap();
    let mut lines = include_str!("../../tests/fixtures/apply-c360108.txt").lines();
    // Windows also queries three properties before entering this transport.
    let attempts = io.writes.len() + 3;
    assert_eq!(result.expected_attempts(), attempts);
    assert_eq!(
        lines.next().unwrap(),
        format!("Glance HID write attempts={attempts}")
    );
    assert_eq!(lines.next().unwrap(), result.to_string());
    assert!(!result.already_hardware && !io.software);
    assert_eq!(
        lines.next(),
        Some("Mode before cleanup: Software | Hardware return verified")
    );
    assert!(result.passed());
    assert_eq!(lines.next_back(), Some("ExitCode=0"));
}

#[test]
fn editor_swatches_match_composite_packets_without_rescaling() {
    let mut cfg = Config::default();
    cfg.lights.brightness_pct = 67;
    cfg.lights.unassigned_white_pct = 21;
    cfg.lights.colors.blue = [90, 128, 217];
    cfg.lights.colors.orange = [231, 91, 9];
    cfg.lights.dim_after_seconds = 86_399;
    cfg.lights.off_after_seconds = 86_400;
    cfg.lights.dim_factor_pct = 33;
    let [kr, en, white] = Draft::from_config(&cfg).preview(&cfg).unwrap();
    let plan = prepare(cfg.lights).unwrap();
    let mut io = Device::default();
    let result = run(&mut io, &Window::default(), &plan).unwrap();
    assert!(result.passed());
    assert_eq!(result.expected_attempts(), 17);
    assert_eq!(io.writes.len() + 3, result.expected_attempts());
    assert_eq!(io.now_ms(), WINDOW_MS);
    assert!(!io.software);
    assert_eq!(
        io.writes
            .iter()
            .filter_map(|&(at, op, _)| (op == 6).then_some(at))
            .collect::<Vec<_>>(),
        [0, 4000, 7000, 9000, 12000]
    );
    let [korean, dim, dark, wake, english] = io.frames.as_slice() else {
        panic!("expected five frames")
    };
    assert_eq!(korean, wake);
    assert_eq!(pixel(korean, 4), [60, 86, 145]);
    assert_eq!(pixel(dim, 4), [20, 28, 48]);
    assert_eq!(pixel(korean, 57), pixel(korean, 71));
    assert_ne!(pixel(korean, 57), pixel(korean, 83));
    for i in 0..193 {
        assert_eq!(pixel(dark, i), OFF);
        let pair = [pixel(korean, i), pixel(english, i)];
        match i {
            4..=29 | 44 => assert_eq!(pair, [kr, en]),
            30..=39 | 45..=49 | 51..=56 => assert_eq!(pair, [kr, OFF]),
            160..=189 => assert_eq!(pair, [white, white]),
            57..=69 | 71 | 73 | 83 => assert_eq!(pair[0], pair[1]),
            _ => assert_eq!(pair, [OFF, OFF]),
        }
    }
    for i in [58, 62, 66, 73] {
        assert_ne!(pixel(korean, i), OFF);
    }
}

#[test]
fn skip_identical_frames_for_disabled_idle_and_extreme_dim_factors() {
    for (idle, factor, expected) in [
        (false, 25, vec![0, ENGLISH]),
        (true, 0, vec![0, DIM, WAKE, ENGLISH]),
        (true, 100, vec![0, DARK, WAKE, ENGLISH]),
    ] {
        let mut lights = Config::default().lights;
        lights.idle_enabled = idle;
        lights.dim_factor_pct = factor;
        let plan = prepare(lights).unwrap();
        let mut io = Device::default();
        let result = run(&mut io, &Window::default(), &plan).unwrap();
        assert!(result.passed());
        assert_eq!(result.idle, idle);
        assert_eq!(result.expected_attempts(), 12 + expected.len());
        assert_eq!(io.writes.len() + 3, result.expected_attempts());
        assert_eq!(plan.steps.iter().map(|s| s.0).collect::<Vec<_>>(), expected);
        assert!(io.frames.windows(2).all(|f| f[0] != f[1]));
    }
}

#[test]
fn refuse_blank_or_indistinguishable_swatches_including_after_rounding() {
    let mut lights = Config::default().lights;
    lights.brightness_pct = 0;
    assert!(prepare(lights).is_none());
    lights.brightness_pct = 1;
    lights.colors.orange = [1; 3];
    assert!(prepare(lights).is_none());
    lights.colors.orange = [255; 3];
    lights.colors.blue = [254; 3];
    assert!(prepare(lights).is_none());
}

#[test]
fn cancellation_never_sends_the_next_scheduled_frame() {
    let plan = prepare(Config::default().lights).unwrap();
    for when in [0, DIM, DARK, WAKE, ENGLISH, WINDOW_MS - 250] {
        let mut io = Device::default();
        let guide = Window {
            clock: io.guide.clock.clone(),
            cancel: Some(when),
        };
        let result = run(&mut io, &guide, &plan);
        if when == 0 {
            assert!(matches!(
                result,
                Err(Error::Mode(mode::Error::BeforeChange(_)))
            ));
        } else {
            let summary = result.unwrap();
            assert!(summary.stopped && !summary.passed());
            assert_eq!(summary.expected_attempts(), io.writes.len() + 3);
        }
        assert!(!io.software);
        assert!(!io.writes.iter().any(|&(at, op, _)| at >= when && op == 6));
    }
}

#[test]
fn stalled_or_failed_preview_stops_and_exposes_restore_failures() {
    let plan = prepare(Config::default().lights).unwrap();
    let mut stalled = Device {
        stalled: true,
        ..Device::default()
    };
    assert!(matches!(
        run(&mut stalled, &Window::default(), &plan),
        Err(Error::Display(Failure::Timeout))
    ));
    assert_eq!(stalled.frames.len(), 1);
    assert!(!stalled.software);
    for n in 5..=14 {
        let mut io = Device {
            fail: Some(n),
            ..Device::default()
        };
        let result = run(&mut io, &Window::default(), &plan);
        assert!(result.is_err());
        if n >= 13 {
            assert!(matches!(
                result,
                Err(Error::Mode(mode::Error::Restore { .. }))
            ));
        } else {
            assert!(!io.software);
        }
    }
    let mut io = Device {
        reverted: true,
        ..Device::default()
    };
    let early = run(&mut io, &Window::default(), &plan).unwrap();
    assert!(!early.passed() && early.already_hardware);
    assert_eq!(early.expected_attempts(), 14);
    assert_eq!(io.writes.len() + 3, early.expected_attempts());
    assert_eq!(io.writes.last().unwrap().1, 2);
}

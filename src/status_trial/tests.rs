use super::mock::{Device, Window};
use super::*;
use crate::mode::Transport;

const MX: Power = Power {
    percent: Some(95),
    status: 0,
    external: Some(0),
};
const METRICS: [Option<f64>; 3] = [Some(12.0), Some(57.0), Some(25.0)];
const LOCKS: Locks = Locks {
    caps: Some(false),
    num: Some(true),
    scroll: Some(false),
};

fn rgb_at(report: &[u8; REPORT_LEN], index: usize) -> &[u8] {
    &report[10 + 3 * index..13 + 3 * index]
}

#[test]
fn only_the_two_observed_power_pairs_are_known() {
    for status in 0..=255 {
        for external in [None, Some(0), Some(1), Some(2)] {
            let expected = match (status, external) {
                (0, Some(0)) => Charge::Discharging,
                (1, Some(1)) => Charge::Charging,
                _ => Charge::Unknown,
            };
            assert_eq!(
                Power {
                    status,
                    external,
                    ..MX
                }
                .charge(),
                expected
            );
        }
    }
}

#[test]
fn live_snapshot_three_preview_blinks_dim_off_and_wake_are_separate() {
    let (summary, steps) = schedule(MX, METRICS, LOCKS);
    assert!(!summary.passed());
    assert!(summary.to_string().contains("MX=95% Discharging | pad=9 | CPU=12.0%(1/4) | RAM=57.0%(3/4) | GPU=25.0%(2/4) | Caps/Num/Scroll=off/on/off"));
    assert_eq!(
        steps.iter().map(|s| s.0).collect::<Vec<_>>(),
        [0, 5000, 5500, 6000, 6500, 7000, 7500, 8000, 10000, 11000]
    );
    let first = &steps[0].1;
    for index in 89..=98 {
        assert_eq!(rgb_at(first, index) != OFF, index == 97);
    }
    for (at, frame) in &steps[1..7] {
        for index in 0..193 {
            if (89..=98).contains(&index) {
                let color = if at % 1000 == 0 {
                    rgb_at(first, 57)
                } else {
                    &OFF
                };
                assert_eq!(rgb_at(frame, index), color);
            } else {
                assert_eq!(rgb_at(frame, index), rgb_at(first, index));
            }
        }
    }
    let dimmed = &steps[7].1;
    for (&bright, &low) in first[10..].iter().zip(&dimmed[10..]) {
        assert!((i16::from(bright) - 4 * i16::from(low)).abs() <= 2);
    }
    assert!(steps[8].1[10..].iter().all(|&v| v == 0));
    assert_eq!(steps[9].1, *first);
    assert_eq!(Config::default().lights.dim_after_seconds, 300);
}

#[test]
fn active_charge_is_not_restarted_and_unknowns_are_explicit() {
    let charging = Power {
        status: 1,
        external: Some(1),
        ..MX
    };
    let (summary, steps) = schedule(charging, METRICS, LOCKS);
    assert_eq!(steps.len(), 29);
    assert!(steps.windows(2).all(|pair| pair[0].1 != pair[1].1));
    assert!(!steps.iter().any(|step| step.0 == 10500));
    assert!(summary.to_string().contains("Charging | pad=blink"));
    let (summary, steps) = schedule(
        Power {
            percent: None,
            status: 3,
            ..MX
        },
        [None; 3],
        Locks::default(),
    );
    assert!(summary.to_string().contains("MX=Unknown Unknown | pad=off"));
    assert!(summary.to_string().contains("GPU=Unknown"));
    for index in 89..=98 {
        assert_eq!(rgb_at(&steps[0].1, index), OFF);
    }
    let (_, zero) = schedule(
        Power {
            percent: Some(0),
            ..MX
        },
        METRICS,
        LOCKS,
    );
    assert_ne!(rgb_at(&zero[0].1, 98), OFF);
}

#[test]
fn observed_status_snapshot_matches_the_windows_summary() {
    // 1cd92c3 logged the rounded metrics and totals. Transport replies are synthetic.
    let mut io = Device::default();
    let summary = run(
        &mut io,
        &Window::default(),
        MX,
        [Some(6.1), Some(38.0), Some(14.3)],
        LOCKS,
    )
    .unwrap();
    assert_eq!(summary.expected_attempts(), 32);
    assert_eq!((summary.sent, summary.planned), (10, 10));
    assert!(summary.passed());
    assert!(!summary.already_hardware && !io.software);
    assert_eq!(
        summary.to_string(),
        "Status | MX=95% Discharging | pad=9 | CPU=6.1%(1/4) | RAM=38.0%(2/4) | GPU=14.3%(1/4) | Caps/Num/Scroll=off/on/off\n\
         Preview charge/dim/off/wake | frame ACKs=10/10 stopped=false | result=MATCH"
    );
}

#[test]
fn mock_device_sends_only_deadline_frames_and_verifies_return() {
    let mut io = Device::default();
    let summary = run(&mut io, &Window::default(), MX, METRICS, LOCKS).unwrap();
    assert!(summary.passed());
    assert_eq!(summary.expected_attempts(), 32);
    assert_eq!(io.writes.len() + 13, 32);
    assert_eq!(
        io.writes
            .iter()
            .filter_map(|&(ms, op, _)| (op == 6).then_some(ms))
            .collect::<Vec<_>>(),
        [0, 5000, 5500, 6000, 6500, 7000, 7500, 8000, 10000, 11000]
    );
    assert!(!io.software);
    assert_eq!(io.now_ms(), WINDOW_MS);
    let mut io = Device {
        reverted: true,
        ..Default::default()
    };
    let returned = run(&mut io, &Window::default(), MX, METRICS, LOCKS).unwrap();
    assert!(returned.already_hardware);
    assert!(!returned.passed());
    assert_eq!(returned.expected_attempts(), 29);
    assert_eq!(io.writes.last().unwrap().1, 2);
    assert_eq!(io.writes.len() + 13, 29);
}

#[test]
fn a_stall_or_bad_frame_stops_the_sequence_and_cleanup_has_priority() {
    for fail in 5..=19 {
        let mut io = Device {
            fail: Some(fail),
            ..Default::default()
        };
        let result = run(&mut io, &Window::default(), MX, METRICS, LOCKS);
        assert!(result.is_err());
        if fail >= 18 {
            assert!(matches!(
                result,
                Err(Error::Mode(mode::Error::Restore { .. }))
            ));
        } else {
            assert!(!io.software);
        }
    }
    let mut io = Device {
        stalled: true,
        ..Default::default()
    };
    assert!(matches!(
        run(&mut io, &Window::default(), MX, METRICS, LOCKS),
        Err(Error::Display(Failure::Timeout))
    ));
    assert_eq!(io.writes.iter().filter(|w| w.1 == 6).count(), 1);
    assert!(!io.software);
}

#[test]
fn cancel_before_or_during_preview_never_leaves_the_keyboard_in_software() {
    for when in [0, 5500, 10000, 14750] {
        let mut io = Device::default();
        let guide = Window {
            clock: io.guide.clock.clone(),
            cancel: Some(when),
        };
        let result = run(&mut io, &guide, MX, METRICS, LOCKS);
        if when == 0 {
            assert!(matches!(
                result,
                Err(Error::Mode(mode::Error::BeforeChange(_)))
            ));
        } else {
            let summary = result.unwrap();
            assert!(summary.stopped && !summary.passed());
        }
        assert!(!io.software);
        assert!(!io.writes.iter().any(|&(ms, op, _)| ms >= when && op == 6));
    }
}

#[test]
fn missing_counters_or_unrecognized_power_are_reported_without_losing_recovery() {
    let power = Power {
        status: 3,
        external: None,
        ..MX
    };
    for (source, gpu) in [(power, Some(0.)), (MX, None)] {
        let mut io = Device::default();
        let summary = run(
            &mut io,
            &Window::default(),
            source,
            [Some(22.), Some(75.), gpu],
            LOCKS,
        )
        .unwrap();
        assert!(!io.software);
        assert_eq!(summary.sent, 10);
        assert!(!summary.passed());
        let text = summary.to_string();
        if gpu.is_some() {
            assert!(text.contains("pad=9 | code=3 external=?"));
        } else {
            assert!(text.contains("GPU=Unknown"));
        }
        assert!(text.ends_with("result=CHECK"));
    }
}

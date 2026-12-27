use glance::{
    config::{Config, Lights},
    lights::{
        Charge::*,
        Dashboard, Focus, Frame,
        Key::*,
        Language::{English, Korean},
        Locks, OFF, Reading, Source,
    },
    mocks::{Clock, Recorder},
    output::Output,
    reachability::Status,
};

fn lights() -> Lights {
    Lights {
        brightness_pct: 100,
        ..Config::default().lights
    }
}

fn report(percent: Option<u8>, charge: glance::lights::Charge) -> Reading {
    Reading::Report {
        source: Source::Unified,
        percent,
        charge,
    }
}

#[test]
fn ownership_focus_and_locks() {
    let l = lights();
    let c = l.colors;
    let mut d = Dashboard::default();
    let mouse = d.mouse_changed();
    d.battery(mouse, 0, report(Some(84), Unknown));
    let id = d.focus_changed();
    for (at, language, letters, symbols) in [
        (0, Korean, c.blue, c.blue),
        (1, English, c.orange, OFF),
        (2, glance::lights::Language::Unknown, c.unknown, c.unknown),
    ] {
        d.ime(
            id,
            at,
            Focus {
                language,
                overwrite: None,
            },
        );
        for num in [true, false] {
            d.locks = Locks {
                caps: Some(!num),
                num: Some(num),
                scroll: Some(num),
            };
            let f = d.frame(&l, at);
            for ch in ('A'..='Z').chain([' ']) {
                assert_eq!(f.color(Character(ch)), letters);
            }
            for ch in "0123456789`-=[]\\;',./".chars() {
                assert_eq!(f.color(Character(ch)), symbols);
            }
            assert_eq!(f.color(Num), if num { c.red } else { c.green });
            assert_eq!(f.color(Caps), if num { c.green } else { c.red });
            assert_eq!(f.color(Scroll), f.color(Num));
            assert_eq!(f.color(Insert), c.unknown);
            assert_eq!(f.color(Numpad(8)), c.blue);
            assert_eq!(f.color(Numpad(0)), OFF);
            assert_eq!(f.color(Other), [38; 3]);
        }
    }
    for overwrite in [true, false] {
        d.ime(
            id,
            3,
            Focus {
                language: English,
                overwrite: Some(overwrite),
            },
        );
        assert_eq!(
            d.frame(&l, 3).color(Insert),
            if overwrite { c.red } else { c.green }
        );
    }
    let next = d.focus_changed();
    d.ime(
        id,
        5,
        Focus {
            language: Korean,
            overwrite: Some(true),
        },
    );
    assert_eq!(d.frame(&l, 5).color(Insert), c.unknown);
    d.ime(
        next,
        6,
        Focus {
            language: English,
            overwrite: None,
        },
    );
    d.ime(next, 5, Focus::default());
    assert_eq!(d.frame(&l, 6).color(Character('A')), c.orange);
}

#[test]
fn gauges_before_rounding_and_ssh_only_on_g_keys() {
    let l = lights();
    let c = l.colors;
    let mut d = Dashboard::default();
    for group in 0..3 {
        for (v, n, color) in [
            (0., 1, c.green),
            (24.99, 1, c.green),
            (25., 2, c.green),
            (49.99, 2, c.green),
            (50., 3, c.yellow),
            (74.99, 3, c.yellow),
            (75., 4, c.red),
            (100., 4, c.red),
            (-1., 4, c.unknown),
            (100.01, 4, c.unknown),
            (f64::NAN, 4, c.unknown),
            (f64::INFINITY, 4, c.unknown),
        ] {
            let mut samples = [Some(0.); 3];
            samples[group] = Some(v);
            d.metrics(samples);
            let f = d.frame(&l, 0);
            for i in 0..12 {
                let expected = if i / 4 == group {
                    if i % 4 < n { color } else { OFF }
                } else if i % 4 == 0 {
                    c.green
                } else {
                    OFF
                };
                assert_eq!(f.color(F(i as u8 + 1)), expected);
            }
        }
    }
    assert!(d.metrics([Some(1.), None, Some(75.)]));
    assert!(!d.metrics([Some(24.99), None, Some(100.)]));
    for (ssh, color) in [
        (Status::Unknown, c.unknown),
        (Status::Down, c.red),
        (Status::Up, c.green),
    ] {
        d.ssh = ssh;
        let f = d.frame(&l, 0);
        for i in 1..=6 {
            assert_eq!(f.color(G(i)), color);
        }
        assert_eq!(f.color(F(5)), c.unknown);
        assert_eq!(f.color(F(9)), c.red);
    }
}

#[test]
fn battery_every_percent_and_cache_lifetime() {
    let l = lights();
    let c = l.colors;
    let mut d = Dashboard::default();
    let id = d.mouse_changed();
    let dark = d.frame(&l, 0);
    for i in 0..10 {
        assert_eq!(dark.color(Numpad(i)), OFF);
    }
    d.battery(id, 0, report(None, Unknown));
    assert_eq!(d.frame(&l, 0), dark);
    for p in 0..=100 {
        d.battery(id, p.into(), report(Some(p), Discharging));
        let f = d.frame(&l, p.into());
        let color = match p {
            0..=9 => c.red,
            10..=39 => c.orange,
            40..=69 => c.yellow,
            _ => c.blue,
        };
        for i in 0..10 {
            assert_eq!(
                f.color(Numpad(i)),
                if i == p.min(99) / 10 { color } else { OFF }
            );
        }
    }
    for reading in [
        Reading::Sleeping,
        Reading::Failed,
        report(None, Unknown),
        report(Some(101), Unknown),
    ] {
        d.battery(id, 101, reading);
        assert_eq!(d.last_percent(), Some((100, Source::Unified, 100)));
        assert_eq!(d.frame(&l, 101).color(Numpad(9)), c.blue);
    }
    d.battery(id, 99, report(Some(0), Charging));
    assert_eq!(d.frame(&l, 101).color(Numpad(0)), OFF);
    let next = d.mouse_changed();
    d.battery(id, 102, report(Some(55), Charging));
    assert_eq!(d.frame(&l, 102), dark);
    d.battery(next, 103, report(Some(0), Discharging));
    assert_eq!(d.frame(&l, 103).color(Numpad(0)), c.red);
}

#[test]
fn blink_phase_survives_updates_and_stops_on_uncertainty() {
    let l = lights();
    let c = l.colors;
    let mut clock = Clock::default();
    let mut d = Dashboard::default();
    d.locks.num = Some(true);
    let id = d.mouse_changed();
    for (delta, color, wake) in [
        (0, c.green, 500),
        (499, c.green, 500),
        (1, OFF, 1000),
        (500, c.green, 1500),
    ] {
        clock.advance(delta);
        d.battery(id, clock.now(), report(Some(63), Charging));
        assert_eq!(d.wake_ms(&l, clock.now()), Some(wake));
        let f = d.frame(&l, clock.now());
        for i in 0..10 {
            assert_eq!(f.color(Numpad(i)), color);
        }
        assert_eq!(f.color(Num), c.red);
        assert_eq!(f.color(Other), [38; 3]);
    }
    for status in [Full, Discharging, Unknown] {
        d.battery(id, 1000, report(None, Charging));
        d.battery(id, 1000, report(None, status));
        assert_eq!(d.wake_ms(&l, 1000), Some(300000));
        assert_eq!(d.frame(&l, 1000).color(Numpad(6)), c.yellow);
        assert_eq!(d.frame(&l, 1000).color(Numpad(5)), OFF);
    }
}

#[test]
fn idle_overrides_blink_and_wakes_with_latest_state() {
    let mut l = Config::default().lights;
    let mut d = Dashboard::default();
    let id = d.mouse_changed();
    assert_eq!(d.wake_ms(&l, 0), Some(300000));
    assert_eq!(d.frame(&l, 299999).color(Other), [31; 3]);
    assert_eq!(d.frame(&l, 300000).color(Other), [8; 3]);
    assert_eq!(d.wake_ms(&l, 300000), Some(900000));
    d.battery(id, 899999, report(Some(10), Charging));
    assert_eq!(d.wake_ms(&l, 899999), Some(900000));
    assert_eq!(d.frame(&l, 900000), Frame::default());
    assert_eq!(d.wake_ms(&l, 900000), None);
    d.battery(id, 900100, report(Some(0), Discharging));
    assert_eq!(d.frame(&l, 900100), Frame::default());
    d.activity(900101);
    assert_eq!(d.frame(&l, 900101).color(Numpad(0)), [204, 78, 89]);
    l.idle_enabled = false;
    assert_eq!(d.wake_ms(&l, 2000000), None);
    assert_ne!(d.frame(&l, 2000000), Frame::default());
    l.brightness_pct = 0;
    assert_eq!(d.frame(&l, 2000000), Frame::default());
}

#[test]
fn only_successful_frames_cached_and_old_acks_ignored() {
    let l = lights();
    let mut d = Dashboard::default();
    let mut output = Output::default();
    let mut recorder = Recorder::default();
    let a = d.frame(&l, 0);
    d.ssh = Status::Up;
    let b = d.frame(&l, 0);
    recorder.submit(&mut output, a);
    output.reset(true);
    recorder.submit(&mut output, a);
    recorder.submit(&mut output, a);
    recorder.fail_next = true;
    recorder.submit(&mut output, b);
    recorder.submit(&mut output, b);
    recorder.submit(&mut output, b);
    assert_eq!(recorder.attempts, [(a, true), (b, false), (b, true)]);
    let old = output.begin(a).unwrap();
    assert!(output.begin(b).is_none());
    output.reset(false);
    assert!(output.begin(b).is_none());
    output.reset(true);
    let fresh = output.begin(b).unwrap();
    output.finish(old, true);
    assert!(output.begin(a).is_none());
    output.finish(fresh, true);
    assert!(output.begin(b).is_none());
    assert!(output.begin(a).is_some());
}

#[test]
fn observations_before_enrollment_and_uncertain_charging() {
    let l = lights();
    let mut d = Dashboard::default();
    let initial = d.frame(&l, 0);
    d.ime(
        0,
        1,
        Focus {
            language: Korean,
            overwrite: Some(true),
        },
    );
    d.battery(0, 1, report(Some(59), Charging));
    assert_eq!(d.frame(&l, 1), initial);
    let id = d.mouse_changed();
    for lost in [Reading::Failed, Reading::Sleeping] {
        d.battery(id, 2, report(Some(59), Charging));
        d.battery(id, 3, lost);
        assert_eq!(d.frame(&l, 3).color(Numpad(5)), l.colors.yellow);
        assert_eq!(d.wake_ms(&l, 3), Some(300000));
    }
}

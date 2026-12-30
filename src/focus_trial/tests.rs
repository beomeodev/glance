use super::*;
use crate::status_trial::mock::Device;
use Reading::{Failed, Inconsistent, Mode, NoIme};
use Sample::{ClosedAlpha, OpenNative};
use std::{cell::Cell, rc::Rc};

#[test]
fn only_coherent_complete_gets_are_classified() {
    use Query::{Conversion, Open};
    for (replies, expected) in [
        (vec![Some(0), Some(0), Some(0)], Mode(Sample::ClosedAlpha)),
        (vec![Some(1), Some(9), Some(1)], Mode(Sample::OpenNative)),
        (vec![Some(1), Some(0), Some(1)], Mode(Sample::OpenAlpha)),
        (vec![Some(0), Some(1), Some(0)], Mode(Sample::ClosedNative)),
        (vec![Some(1), Some(1), Some(0)], Inconsistent),
        (vec![Some(0), Some(1), None], Failed(Open)),
        (vec![Some(0), None], Failed(Conversion)),
        (vec![None], Failed(Open)),
        (vec![Some(2)], Inconsistent),
        (vec![Some(1), Some(u32::MAX)], Inconsistent),
    ] {
        let mut steps = [Open, Conversion, Open].into_iter().zip(replies);
        let sample = korean(|query| {
            let (expected, reply) = steps.next().unwrap();
            assert_eq!(query, expected);
            reply
        });
        assert_eq!(steps.next(), None);
        assert_eq!(sample, expected);
    }
}

use Language::{English, Korean, Unknown};

#[test]
fn focus_markers_require_user_selection_and_are_isolated_from_scroll() {
    let nonce = "abcdef1234567890abcdef1234567890";
    for mode in ['H', 'E'] {
        for step in 0..=6 {
            let title = format!("Glance-{nonce}-{mode}{step} ")
                .encode_utf16()
                .collect::<Vec<_>>();
            assert_eq!(marker(nonce, &title), Some((mode as u8, step)));
            assert_eq!(crate::mx_scroll::title(nonce, &title), None);
            assert!(marker("abcdef1234567890abcdef1234567891", &title).is_none());
        }
    }
    for invalid in ["H7", "E9", "W1", "A0", "X1", "h0", "H00", "H "] {
        let title = format!("Glance-{nonce}-{invalid} ")
            .encode_utf16()
            .collect::<Vec<_>>();
        assert_eq!(marker(nonce, &title), None);
    }
}

fn shape(id: u8) -> Glyph {
    let mut img = [30; 256];
    for i in 0..32 {
        img[(i * 4 + id as usize) % 256] = 230;
    }
    Glyph::from_luma(img).unwrap()
}

fn reading(ms: u64) -> Observation {
    let step = if ms < 4000 {
        1
    } else {
        2 + ((ms - 4000) / 5000) as u8
    };
    let other = (5000..10_000).contains(&ms) || (15_000..20_000).contains(&ms);
    Observation {
        step,
        // Just like ab8162d, the old IME API never leaves OpenNative.
        reading: Mode(OpenNative),
        conversion: Some(1),
        glyph: Some(shape(u8::from(other))),
        label: Unknown,
        token: Some(498_363_123),
    }
}
struct Page {
    clock: Rc<Cell<u64>>,
    first: Language,
    observe: fn(u64) -> Option<Observation>,
    stale_on_send: Option<u64>,
}
impl Page {
    fn new(device: &Device) -> Self {
        Self {
            clock: device.guide.clock.clone(),
            first: Korean,
            observe: |ms| Some(reading(ms)),
            stale_on_send: None,
        }
    }
}
impl HoldGuide for Page {
    fn begin(&self) -> bool {
        self.phase() == Some(1)
    }
    fn cancelled(&self) -> bool {
        !self.begin()
    }
}
impl Observer for Page {
    fn initial(&self) -> Language {
        self.first
    }
    fn elapsed_ms(&self) -> u64 {
        self.clock.get() + 4000
    }
    fn phase(&self) -> Option<u8> {
        if self.stale_on_send == Some(self.clock.get()) {
            return None;
        }
        self.read().map(|s| s.step)
    }
    fn read(&self) -> Option<Observation> {
        (self.observe)(self.clock.get())
    }
}
fn exercise(observe: fn(u64) -> Option<Observation>) -> Summary {
    let mut io = Device::default();
    let page = Page {
        observe,
        ..Page::new(&io)
    };
    let report = run(&mut io, &page).unwrap();
    assert!(!io.software);
    assert_eq!(io.writes.len() + 3, report.expected_attempts());
    assert_eq!(io.frames.len(), report.sent);
    report
}

#[test]
fn both_declared_starts_require_two_real_round_trips_and_return() {
    for (first, second) in [(Korean, English), (English, Korean)] {
        let mut io = Device::default();
        let page = Page {
            first,
            ..Page::new(&io)
        };
        let summary = run(&mut io, &page).unwrap();
        assert!(summary.passed());
        assert_eq!(summary.samples, [16, 20, 20, 20, 20]);
        assert_eq!(summary.expected_attempts(), 17);
        assert_eq!(
            io.frames,
            [first, second, first, second, first].map(rgb::language_frame)
        );
        assert_eq!(
            io.writes
                .iter()
                .filter(|w| w.1 == 6)
                .map(|w| w.0)
                .collect::<Vec<_>>(),
            [500, 5500, 10500, 15500, 20500]
        );
        assert!(!io.software);
        let text = summary.to_string();
        assert!(text.contains("icons=[First, Second, First, Second, First]"));
        assert!(text.contains("observations=[Mode(OpenNative)]"));
        assert!(text.contains("accessibility=[First]"));
        assert!(!text.contains("498363123"));
    }
}

#[test]
fn ab8162d_stuck_native_or_zero_never_advances_the_lights_on_a_timer() {
    for first in [OpenNative, ClosedAlpha] {
        let mut history = History::default();
        for _ in 0..72 {
            history.push(Mode(first));
        }
        assert_eq!(history.to_string(), format!("[Mode({first:?})]"));
    }
    let stuck = exercise(|ms| {
        Some(Observation {
            glyph: Some(shape(0)),
            ..reading(ms)
        })
    });
    assert!(!stuck.passed());
    assert_eq!(stuck.expected_attempts(), 13);
    assert_eq!(stuck.frames[..stuck.sent], [Korean]);
    let zero = exercise(|ms| {
        Some(Observation {
            glyph: None,
            reading: Mode(ClosedAlpha),
            conversion: Some(0),
            ..reading(ms)
        })
    });
    assert_eq!(zero.frames[..zero.sent], [Unknown]);
    assert!(!zero.passed());
}

#[test]
fn contrast_hover_and_shape_ambiguity_do_not_invent_a_mode() {
    for img in [
        [0; 256],
        [127; 256],
        [255; 256],
        std::array::from_fn(|i| if i % 4 == 0 { 64 } else { 42 }),
    ] {
        assert!(Glyph::from_luma(img).is_none());
    }
    let unchanged = exercise(|ms| {
        let bg = if ms % 500 == 0 { 15 } else { 60 };
        let mut img = [bg; 256];
        for i in 0..32 {
            img[i * 4] = 210;
        }
        if ms % 500 == 0 {
            img[0] = bg;
        }
        Some(Observation {
            glyph: Glyph::from_luma(img),
            ..reading(ms)
        })
    });
    assert_eq!(unchanged.sent, 1);
    assert!(!unchanged.passed());
    let third = exercise(|ms| {
        let mut obs = reading(ms);
        if (15_000..20_000).contains(&ms) {
            obs.glyph = Some(shape(2));
        }
        Some(obs)
    });
    assert_eq!(third.settled, [Korean, English, Korean, Unknown, Korean]);
    assert!(!third.passed());
}

#[test]
fn a_changed_first_lap_is_insufficient_and_no_new_template_can_be_learned_late() {
    let no_second = exercise(|ms| {
        Some(Observation {
            glyph: Some(if ms >= 14_000 {
                shape(0)
            } else {
                reading(ms).glyph.unwrap()
            }),
            ..reading(ms)
        })
    });
    assert_eq!(no_second.sent, 3);
    assert!(!no_second.passed());
    let late = exercise(|ms| {
        Some(Observation {
            glyph: Some(if ms < 14_000 { shape(0) } else { shape(1) }),
            ..reading(ms)
        })
    });
    assert_eq!(late.settled[3], Unknown);
    assert!(!late.passed());
}

#[test]
fn missing_or_failed_queries_keep_separate_diagnostics() {
    let report = exercise(|ms| {
        Some(Observation {
            reading: if ms < 4000 {
                NoIme
            } else {
                Failed(Query::Conversion)
            },
            conversion: None,
            token: if ms < 4000 { None } else { Some(9099) },
            ..reading(ms)
        })
    });
    assert!(report.passed());
    let msg = report.to_string();
    assert!(msg.contains("[NoIme, Failed(Conversion)]"));
    assert!(msg.contains("accessibility=[Missing, First]"));
    assert!(!msg.contains("9099"));
}

#[test]
fn isolated_noisy_read_does_not_flicker_but_an_unsettled_end_cannot_pass() {
    let transient = exercise(|ms| {
        Some(if ms == 7750 {
            Observation {
                glyph: None,
                ..reading(ms)
            }
        } else {
            reading(ms)
        })
    });
    assert!(transient.passed());
    let bad = exercise(|ms| {
        Some(if ms == 23750 {
            Observation {
                glyph: None,
                ..reading(ms)
            }
        } else {
            reading(ms)
        })
    });
    assert_eq!(bad.sent, 5);
    assert!(!bad.passed());
    assert_eq!(bad.settled[4], Unknown);
}

#[test]
fn no_writes_after_focus_loss_even_between_read_and_send() {
    let interrupted = exercise(|ms| (ms < 8700).then(|| reading(ms)));
    assert_eq!(interrupted.sent, 2);
    assert_eq!(interrupted.end, End::Interrupted);
    let mut io = Device::default();
    let page = Page {
        stale_on_send: Some(5500),
        ..Page::new(&io)
    };
    let summary = run(&mut io, &page).unwrap();
    assert_eq!(summary.sent, 1);
    assert!(!summary.passed() && !io.software);
}

#[test]
fn missing_stale_or_skipped_prompts_and_noisy_signals_are_bounded() {
    let late = exercise(|_| Some(reading(0)));
    assert_eq!(late.end, End::Deadline);
    assert_eq!(late.sent, 1);
    let skip = exercise(|ms| {
        Some(if ms >= 6000 {
            Observation {
                step: 4,
                ..reading(ms)
            }
        } else {
            reading(ms)
        })
    });
    assert_eq!(skip.end, End::Timing);
    let noisy = exercise(|ms| {
        Some(if ms >= 5000 {
            Observation {
                step: 2,
                glyph: Some(shape(u8::from(ms % 2000 >= 1000))),
                ..reading(ms)
            }
        } else {
            reading(ms)
        })
    });
    assert_eq!(noisy.end, End::FrameLimit);
    assert_eq!(noisy.sent, MAX_FRAMES);
    let mut io = Device {
        stalled: true,
        ..Default::default()
    };
    let page = Page::new(&io);
    let report = run(&mut io, &page).unwrap();
    assert_eq!(report.end, End::Timing);
    assert!(io.frames.is_empty() && !io.software);
}

#[test]
fn early_hardware_reversion_and_failed_frames_cannot_pass() {
    let mut io = Device {
        reverted: true,
        ..Default::default()
    };
    let page = Page::new(&io);
    let report = run(&mut io, &page).unwrap();
    assert!(report.already_hardware && !report.passed());
    assert_eq!(io.writes.len() + 3, report.expected_attempts());
    assert_eq!(io.writes.last().unwrap().1, 2);
    for fail in 5..=14 {
        let mut io = Device {
            fail: Some(fail),
            ..Default::default()
        };
        let page = Page::new(&io);
        let result = run(&mut io, &page);
        assert!(result.is_err());
        if fail >= 13 {
            assert!(matches!(
                result,
                Err(status_trial::Error::Mode(
                    crate::mode::Error::Restore { .. }
                ))
            ));
        } else {
            assert!(!io.software);
        }
    }
}

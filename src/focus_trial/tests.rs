use super::*;
use crate::status_trial::mock::Device;
use Reading::{Failed, Inconsistent, Mode, NoIme, Transition};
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

struct Page {
    now: Rc<Cell<u64>>,
    observe: fn(u64) -> Option<(u8, Reading)>,
    stale_on_send: Option<u64>,
}

fn regular(ms: u64) -> Option<(u8, Reading)> {
    let step = (ms / 6000) as u8;
    // The real user needs time to react. A phase boundary itself does not
    // change the reading. Phase 3 is the terminal marker without an IME GET.
    let mode = if (7_000..13_000).contains(&ms) {
        OpenNative
    } else {
        ClosedAlpha
    };
    Some((step, if step == 3 { Transition } else { Mode(mode) }))
}

impl Page {
    fn new(device: &Device) -> Self {
        Self {
            now: device.guide.clock.clone(),
            observe: regular,
            stale_on_send: None,
        }
    }
}

impl HoldGuide for Page {
    fn begin(&self) -> bool {
        self.phase() == Some(0)
    }
    fn cancelled(&self) -> bool {
        !self.begin()
    }
}

impl Observer for Page {
    fn elapsed_ms(&self) -> u64 {
        self.now.get()
    }
    fn phase(&self) -> Option<u8> {
        if self.stale_on_send == Some(self.now.get()) {
            return None;
        }
        self.read().map(|p| p.0)
    }
    fn read(&self) -> Option<(u8, Reading)> {
        (self.observe)(self.now.get())
    }
}

fn exercise(observe: fn(u64) -> Option<(u8, Reading)>) -> Summary {
    let mut io = Device::default();
    let guide = Page {
        observe,
        ..Page::new(&io)
    };
    let report = run(&mut io, &guide).unwrap();
    assert!(!io.software);
    assert_eq!(io.writes.len() + 3, report.expected_attempts());
    assert_eq!(io.frames.len(), report.sent);
    report
}

#[test]
fn only_stable_changes_write_and_terminal_read_verifies_return() {
    let mut io = Device::default();
    let page = Page::new(&io);
    let summary = run(&mut io, &page).unwrap();
    assert!(summary.passed());
    assert_eq!(summary.samples, [24; 3]);
    assert_eq!(summary.expected_attempts(), 15);
    assert_eq!(io.frames, EXPECTED.map(rgb::language_frame));
    assert_eq!(
        io.writes
            .iter()
            .filter(|w| w.1 == 6)
            .map(|w| w.0)
            .collect::<Vec<_>>(),
        [250, 7250, 13250]
    );
    assert!(!io.software);
    assert!(
        summary
            .to_string()
            .contains("Settled=[ClosedAlpha, OpenNative, ClosedAlpha]")
    );
}

#[test]
fn stuck_native_or_zero_replies_never_assume_return() {
    let summary =
        exercise(|ms| regular(ms).map(|(p, r)| (p, if ms >= 7000 { Mode(OpenNative) } else { r })));
    assert!(!summary.passed());
    assert_eq!(summary.settled[2], OpenNative);
    assert_eq!(summary.sent, 2);
    let summary = exercise(|ms| Some(((ms / 6000) as u8, Mode(ClosedAlpha))));
    assert!(!summary.passed());
    assert_eq!(summary.sent, 1);
}

#[test]
fn missing_or_failed_queries_show_unknown_once_and_preserve_diagnosis() {
    let summary = exercise(|ms| {
        Some((
            (ms / 6000) as u8,
            if ms < 6000 {
                NoIme
            } else {
                Failed(Query::Conversion)
            },
        ))
    });
    assert_eq!(&summary.frames[..summary.sent], [Language::Unknown]);
    assert!(!summary.passed());
    assert!(summary.to_string().contains("[NoIme, Failed(Conversion)]"));
}

#[test]
fn isolated_bad_read_does_not_flicker_but_a_final_unsettled_read_cannot_pass() {
    let transient = exercise(|ms| {
        if ms == 7750 {
            Some((1, Inconsistent))
        } else {
            regular(ms)
        }
    });
    assert!(transient.passed());
    let final_bad = exercise(|ms| {
        if ms == 17750 {
            Some((2, Inconsistent))
        } else {
            regular(ms)
        }
    });
    assert_eq!(final_bad.sent, 3);
    assert!(!final_bad.passed());
    assert_eq!(final_bad.settled[2], Sample::Unavailable);
}

#[test]
fn no_writes_after_focus_loss_even_between_read_and_send() {
    let interrupted = exercise(|ms| regular(ms).filter(|_| ms < 8700));
    assert_eq!(interrupted.sent, 2);
    assert_eq!(interrupted.end, End::Interrupted);
    let mut io = Device::default();
    let page = Page {
        stale_on_send: Some(7250),
        ..Page::new(&io)
    };
    let summary = run(&mut io, &page).unwrap();
    assert_eq!(summary.sent, 1);
    assert!(!summary.passed() && !io.software);
}

#[test]
fn missing_stale_or_skipped_prompts_and_noisy_signals_are_bounded() {
    let late = exercise(|_| Some((0, Mode(ClosedAlpha))));
    assert_eq!(late.end, End::Deadline);
    assert_eq!(late.sent, 1);
    let skipped = exercise(|ms| {
        if ms >= 6000 {
            Some((2, Transition))
        } else {
            regular(ms)
        }
    });
    assert_eq!(skipped.end, End::Timing);
    let noisy = exercise(|ms| {
        Some((
            0,
            Mode(if ms % 1000 < 500 {
                OpenNative
            } else {
                ClosedAlpha
            }),
        ))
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
    for fail in 5..=12 {
        let mut io = Device {
            fail: Some(fail),
            ..Default::default()
        };
        let page = Page::new(&io);
        let result = run(&mut io, &page);
        assert!(result.is_err());
        if fail >= 11 {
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

#[test]
fn ab8162d_native_for_all_72_observations_does_not_pass() {
    let stuck = exercise(|ms| Some(((ms / 6000) as u8, Mode(OpenNative))));
    assert!(!stuck.passed());
    assert_eq!(stuck.expected_attempts(), 13);
    assert_eq!(stuck.samples, [24; 3]);
    assert_eq!(stuck.settled, [OpenNative; 3]);
    assert_eq!(stuck.frames[..stuck.sent], [Language::Korean]);
}

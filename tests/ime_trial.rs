use std::cell::Cell;

use glance::{
    bragi::REPORT_LEN,
    ime_trial::{
        Comparison, Error, Guide, Indicator, Refresh, Sample, Summary, Trace, WINDOW_MS, run,
    },
    lights::Language::{self, English, Korean, Unknown},
    mode::{self, Transport},
    properties::Clearance,
    rgb,
};

type Packet = [u8; REPORT_LEN];
type Exchange = (Packet, u32);
const TIMEOUT: u32 = u32::MAX;
const BEGIN: u64 = 5; // PID, mode, SET, mode, OPEN at 1 ms each.

fn command(op: u8, property: u8, data: u8) -> Packet {
    let mut packet = [0; REPORT_LEN];
    packet[..6].copy_from_slice(&[0, 8, op, property, 0, data]);
    packet
}

fn script(frames: &[Language]) -> Vec<Exchange> {
    let mode = command(2, 3, 0);
    let mut expected = vec![
        (command(2, 0x12, 0), 0x1b7c),
        (mode, 1),
        (command(1, 3, 2), 0),
        (mode, 2),
        (rgb::open(), 0),
    ];
    expected.extend(frames.iter().map(|&state| (rgb::language_frame(state), 0)));
    expected.extend([
        (mode, 2),
        (rgb::close(), 0),
        (command(1, 3, 1), 0),
        (mode, 1),
    ]);
    expected
}

#[derive(Default)]
struct Window<'a> {
    now: Cell<u64>,
    // One snapshot every two seconds. The last stays in effect.
    states: &'a [Language],
    cancel_at: Option<u64>,
    conflict_at: Option<u64>,
}

impl Guide for Window<'_> {
    fn begin(&self) -> bool {
        assert_eq!(self.now.get(), BEGIN);
        true
    }

    fn cancelled(&self) -> bool {
        self.cancel_at.is_some_and(|at| self.now.get() >= at)
    }

    fn language(&self) -> Language {
        let index = ((self.now.get() - BEGIN) / 2_000) as usize;
        self.states[index.min(self.states.len() - 1)]
    }

    fn wait_ms(&self, ms: u64) {
        let elapsed = self.now.get() - BEGIN;
        assert!((1..=500).contains(&ms));
        assert!(elapsed + ms <= WINDOW_MS, "observation deadline drifted");
        let until_change = 2_000 - elapsed % 2_000;
        self.now.set(self.now.get() + ms.min(until_change));
    }
}

struct Device<'a> {
    window: &'a Window<'a>,
    expected: std::vec::IntoIter<Exchange>,
}

impl Transport for Device<'_> {
    type Error = ();

    fn now_ms(&self) -> u64 {
        self.window.now.get()
    }

    fn clearance(&self) -> Clearance {
        if self
            .window
            .conflict_at
            .is_some_and(|at| self.now_ms() >= at)
        {
            Clearance::Conflict
        } else {
            Clearance::Clear
        }
    }

    fn exchange_until(&mut self, packet: &Packet, deadline: u64) -> Result<Packet, ()> {
        let (request, reply) = self.expected.next().expect("unexpected exchange");
        assert_eq!(packet, &request);
        assert!(deadline > self.now_ms());
        if reply == TIMEOUT {
            self.window.now.set(deadline);
            return Err(());
        }
        self.window.now.set(self.now_ms() + 1);
        let mut response = [0; REPORT_LEN];
        response[2] = packet[2];
        response[4..8].copy_from_slice(&reply.to_le_bytes());
        Ok(response)
    }
}

impl<'a> Window<'a> {
    fn new(states: &'a [Language]) -> Self {
        Self {
            states,
            ..Self::default()
        }
    }

    fn check(&self, expected: Vec<Exchange>) -> Result<Summary, Error<()>> {
        let attempts = expected.len() + 3; // Property queries before run().
        let mut io = Device {
            window: self,
            expected: expected.into_iter(),
        };
        let result = run(&mut io, self);
        assert_eq!(io.expected.len(), 0, "missing exchanges");
        if let Ok(summary) = &result {
            assert_eq!(summary.expected_attempts(), attempts);
        }
        result
    }
}

#[test]
fn both_directions_deduplicate_and_observe_the_entire_window() {
    for [a, b] in [[English, Korean], [Korean, English]] {
        let states = [a, a, b, b, a];
        let window = Window::new(&states);
        let result = window.check(script(&[a, b, a])).unwrap();
        assert_eq!(result.states(), &[a, b, a]);
        assert!(result.passed());
        assert_eq!(result.returned_to_english(), a == English);
        assert_eq!(window.now.get(), BEGIN + 18_000 + 4); // Four cleanup requests.
    }
}

#[test]
fn only_a_confirmed_marker_return_recovers_the_stuck_native_trial() {
    let mut trace = Trace::default();
    let mut probe = Comparison::default();
    let mut states = Vec::new();
    // As on the device, both API paths report native on the return.
    // The input indicator is simulated independently of notifications.
    for (ms, imm, tsf, id) in [
        (0, Sample::ClosedAlpha, Sample::Unavailable, 123456),
        (2000, Sample::OpenNative, Sample::OpenNative, 654321),
        (7000, Sample::OpenNative, Sample::OpenNative, 123456),
    ] {
        for at in [ms, ms + 250] {
            let indicator = Indicator::button(&[], Some(id));
            states.push(trace.observe(&mut probe, imm, tsf, Refresh::Timer, Some(indicator), at));
        }
    }
    let frames = [English, Korean, English];
    let result = Window::new(&states).check(script(&frames)).unwrap();
    assert_eq!(result.states(), frames);
    assert_eq!(result.expected_attempts(), 15);
    assert!(result.passed());
    let output = trace.to_string();
    assert!(output.contains("Indicator samples=[First, Second, First]"));
    assert!(output.contains("paired=true"));
    assert!(!output.contains("123456") && !output.contains("654321"));
}

// Replay both source histories from bc5aeaa using artificial icons and
// times. The old "Other" category did not prove third-icon stability.
fn replay_native_pair(trace: &mut Trace, probe: &mut Comparison) -> Vec<Language> {
    use Sample::{ClosedAlpha, OpenNative, Unavailable};
    let mut states = Vec::new();
    for (ms, imm, tsf, id) in [
        (0, ClosedAlpha, Unavailable, 1),
        (250, ClosedAlpha, Unavailable, 1),
        (2000, OpenNative, OpenNative, 2),
        (2250, OpenNative, OpenNative, 2),
    ] {
        let icon = Indicator::button(&[], Some(id));
        states.push(trace.observe(probe, imm, tsf, Refresh::Timer, Some(icon), ms));
    }
    assert_eq!(states, [English, English, Korean, Korean]);
    states
}

#[test]
fn only_the_nalgaeset_trial_can_assume_a_stable_third_icon_is_english() {
    use Sample::OpenNative;
    for (mut probe, pending, last, marker, status) in [
        (Comparison::default(), Unknown, Unknown, "Other", "Off"),
        (
            Comparison::nalgaeset_trial(),
            Korean,
            English,
            "Third",
            "Assumed",
        ),
    ] {
        let mut trace = Trace::default();
        let mut states = replay_native_pair(&mut trace, &mut probe);
        let icon = Indicator::button(&[], Some(987654));
        for (ms, expected) in [(7000, pending), (7250, pending), (7500, last)] {
            let state = trace.observe(
                &mut probe,
                OpenNative,
                OpenNative,
                Refresh::Timer,
                Some(icon),
                ms,
            );
            assert_eq!(state, expected, "observation at {ms} ms");
            states.push(state);
        }
        let frames = [English, Korean, last];
        let result = Window::new(&states).check(script(&frames)).unwrap();
        assert_eq!(result.states(), frames);
        assert_eq!(result.expected_attempts(), 15);
        assert_eq!(result.passed(), last == English);
        assert_eq!(result.returned_to_english(), last == English);
        let output = trace.to_string();
        assert!(output.contains("IMM samples=[ClosedAlpha, OpenNative]"));
        assert!(output.contains("TSF samples=[Unavailable, OpenNative]"));
        assert!(output.contains(&format!("Indicator samples=[First, Second, {marker}]")));
        assert!(output.contains(&format!("labels=[Unknown] | paired=true | return={status}")));
        assert!(!output.contains("987654"));
    }
}

#[test]
fn conversion_notices_between_icon_reads_cannot_confirm_a_return() {
    use Sample::OpenNative;
    let mut trace = Trace::default();
    let mut probe = Comparison::nalgaeset_trial();
    let mut states = replay_native_pair(&mut trace, &mut probe);
    let icon = Indicator::button(&[], Some(3));
    for (ms, reading) in [
        (7000, Some(icon)),
        (7100, None),
        (7200, None),
        (7250, Some(icon)),
        (7350, None),
        (7400, None),
    ] {
        let state = trace.observe(
            &mut probe,
            OpenNative,
            OpenNative,
            Refresh::Conversion,
            reading,
            ms,
        );
        assert_eq!(state, Korean);
        states.push(state);
    }
    assert!(trace.to_string().contains("return=Checking"));
    let result = Window::new(&states)
        .check(script(&[English, Korean]))
        .unwrap();
    assert!(!result.passed());
    assert_eq!(result.expected_attempts(), 14);
}

#[test]
fn stale_imm_only_returns_to_english_if_the_new_source_observes_it() {
    // The last trial saw only ClosedAlpha -> OpenNative in IMM. Compare
    // three possible TSF observations without inferring toggles from notices.
    for (last, expected) in [
        (Sample::tsf(Some(false), Some(1)), Some(English)),
        (Sample::tsf(Some(true), Some(0)), Some(English)),
        (Sample::tsf(Some(true), Some(1)), None),
        (Sample::tsf(None, Some(0)), Some(Unknown)),
    ] {
        let mut trace = Trace::default();
        let states = [
            trace.record(
                Sample::ClosedAlpha,
                Sample::ClosedAlpha,
                Refresh::InitialOrLayout,
            ),
            trace.record(Sample::OpenNative, Sample::OpenNative, Refresh::Open),
            trace.record(Sample::OpenNative, Sample::OpenNative, Refresh::Conversion),
            trace.record(Sample::OpenNative, last, Refresh::Timer),
            trace.record(Sample::OpenNative, last, Refresh::Conversion),
        ];
        let mut frames = vec![English, Korean];
        frames.extend(expected);
        let result = Window::new(&states).check(script(&frames)).unwrap();
        assert_eq!(result.passed(), expected == Some(English));
        assert_eq!(result.states(), frames);
        assert!(
            trace
                .to_string()
                .contains("IMM samples=[ClosedAlpha, OpenNative]")
        );
        assert!(trace.to_string().contains("engaged=true"));
    }
}

#[test]
fn absent_tsf_uses_imm_without_faking_the_missing_english_frame() {
    let mut trace = Trace::default();
    let states = [Sample::ClosedAlpha, Sample::OpenNative, Sample::OpenNative]
        .map(|imm| trace.record(imm, Sample::Unavailable, Refresh::Timer));
    let result = Window::new(&states)
        .check(script(&[English, Korean]))
        .unwrap();
    assert!(!result.passed());
    assert_eq!(result.expected_attempts(), 14);
    assert!(
        trace
            .to_string()
            .contains("TSF samples=[Unavailable] | engaged=false")
    );
}

#[test]
fn closing_with_a_retained_native_bit_restores_english_once() {
    let closed = |mode| Sample::read(0x0412, Some(false), Some(mode)).language();
    let open = |mode| Sample::read(0x0412, Some(true), Some(mode)).language();
    for states in [
        [closed(0), open(1), closed(1), closed(0), closed(1)],
        [closed(0), open(0), open(1), open(0), closed(0)],
    ] {
        let frames = [English, Korean, English];
        let result = Window::new(&states).check(script(&frames)).unwrap();
        assert!(result.passed());
        assert_eq!(result.states(), &frames);
        assert_eq!(result.expected_attempts(), 15);
    }
}

#[test]
fn missing_conversion_on_close_cannot_complete_the_round_trip() {
    let unreadable = Sample::read(0x0412, Some(false), None);
    let states = [English, Korean, unreadable.language()];
    let result = Window::new(&states)
        .check(script(&[English, Korean, Unknown]))
        .unwrap();
    assert!(!result.passed());
}

#[test]
fn a_change_at_expiry_cannot_pass_or_trigger_a_late_frame() {
    let mut states = [English; 10];
    states[1] = Korean;
    states[9] = Korean; // Exactly 18 seconds.
    let result = Window::new(&states).check(script(&states[..3])).unwrap();
    assert!(result.stopped && !result.passed());
}

#[test]
fn missing_extra_and_unknown_transitions_are_inconclusive() {
    for states in [
        &[English][..],
        &[Korean, English],
        &[Korean, Unknown, Korean],
        &[Unknown, English, Korean, English],
        &[English, Korean, English, Korean],
    ] {
        let result = Window::new(states).check(script(states)).unwrap();
        assert_eq!(result.states(), states);
        assert!(!result.passed());
    }
}

#[test]
fn a_seventh_frame_stops_the_trial_without_writing_it() {
    let states = [Korean, English, Korean, English, Korean, English, Korean];
    let window = Window::new(&states);
    let result = window.check(script(&states[..6])).unwrap();
    assert_eq!(result.states(), &states[..6]);
    assert!(result.stopped && !result.passed());
    assert!(window.now.get() < BEGIN + WINDOW_MS);
}

#[test]
fn cancellation_takes_priority_over_a_pending_frame_and_a_complete_sequence() {
    let states = [English, Korean, English, Korean];
    let mut window = Window::new(&states);
    window.cancel_at = Some(BEGIN + 6_000);
    let result = window.check(script(&states[..3])).unwrap();
    assert!(result.stopped && !result.passed());
    assert_eq!(window.now.get(), BEGIN + 6_000 + 4);
}

#[test]
fn controller_conflict_stops_static_or_changing_output_and_restores() {
    for states in [&[English][..], &[English, Korean]] {
        let mut window = Window::new(states);
        window.conflict_at = Some(BEGIN + 2_000);
        assert!(matches!(
            window.check(script(&[English])),
            Err(Error::Display(glance::light_trial::Failure::Controller(
                Clearance::Conflict
            )))
        ));
        assert!(window.now.get() < BEGIN + WINDOW_MS);
    }
}

#[test]
fn wrong_product_or_early_cancel_never_changes_mode() {
    let mut expected = script(&[]);
    expected[0].1 = 0x1bc5;
    assert!(Window::default().check(expected[..1].to_vec()).is_err());
    let window = Window {
        cancel_at: Some(2),
        ..Window::default()
    };
    assert!(window.check(script(&[])[..2].to_vec()).is_err());
}

#[test]
fn hardware_reply_skips_stale_close_and_mode_writes() {
    let states = [Korean, English, Korean];
    let mut expected = script(&states);
    expected.truncate(expected.len() - 3);
    expected.last_mut().unwrap().1 = 1;
    let result = Window::new(&states).check(expected).unwrap();
    assert!(result.already_hardware && !result.passed());
}

#[test]
fn timeouts_never_retry_or_skip_restoration() {
    // OPEN failure skips readback and CLOSE. Failed readback skips only CLOSE.
    for (at, omit) in [(4, 5..8), (5, 0..0), (6, 7..8), (7, 0..0)] {
        let mut expected = script(&[English]);
        expected[at].1 = TIMEOUT;
        expected.drain(omit);
        assert!(Window::new(&[English]).check(expected).is_err());
    }
}

#[test]
fn failed_hardware_verification_overrides_frame_failure() {
    let mut expected = script(&[Korean]);
    expected[5].1 = TIMEOUT;
    expected.last_mut().unwrap().1 = 2;
    assert!(matches!(
        Window::new(&[Korean]).check(expected),
        Err(Error::Mode(mode::Error::Restore {
            verify: Some(_),
            ..
        }))
    ));
}

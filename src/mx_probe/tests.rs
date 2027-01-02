use super::*;
use crate::mx_batch::{Batch, Kind};
use std::collections::VecDeque;

const NONCE: u8 = 0x71;
const EMPTY: bolt::Reply = bolt::Reply::Error(8);

struct Receiver {
    slot: u8,
    other: bolt::Reply,
    calls: u8,
}

impl bolt::Transport for Receiver {
    type Error = ();

    fn exchange(&mut self, request: &[u8; 7]) -> Result<bolt::Reply, ()> {
        self.calls += 1;
        let sub = 0x50 + self.calls;
        assert_eq!(*request, [0x10, 0xff, 0x83, 0xb5, sub, 0, 0]);
        if self.calls == self.slot {
            let mut reply = [0; 20];
            reply[..8].copy_from_slice(&[0x11, 0xff, 0x83, 0xb5, sub, 0x42, 0x34, 0xb0]);
            reply[8..].copy_from_slice(b"private-data");
            return Ok(bolt::decode(self.slot, &reply));
        }
        Ok(if self.calls == 1 { self.other } else { EMPTY })
    }
}

fn table(slot: u8, other: bolt::Reply) -> bolt::Summary {
    let mut receiver = Receiver {
        slot,
        other,
        calls: 0,
    };
    let result = bolt::scan(&mut receiver).unwrap();
    assert_eq!(receiver.calls, 6);
    assert!(!result.to_string().contains("private"));
    result
}

// Scripts describe wire-level reads independently of the production encoder.
// The final reply can be corrupted to prove that no further call is attempted.
struct Script {
    slot: u8,
    steps: VecDeque<([u8; 4], Vec<u8>)>,
    last: fn([u8; 20]) -> Result<Packet, &'static str>,
}

impl Script {
    fn ping(slot: u8, major: u8) -> Self {
        let mut script = Self {
            slot,
            steps: VecDeque::new(),
            last: |r| Ok(Packet::Long(r)),
        };
        script.expect([0, 1, 0, 0], &[major, 5, NONCE]);
        script
    }

    fn expect(&mut self, command: [u8; 4], reply: &[u8]) {
        self.steps.push_back((command, reply.to_vec()));
    }

    fn unified(slot: u8, index: u8) -> Self {
        let mut s = Self::ping(slot, 4);
        s.expect([0, 0, 0x10, 4], &[index, 0, 3]);
        s.expect([index, 0, 0, 0], &[15, 3]);
        s.expect([index, 1, 0, 0], &[97, 8, 1, 1]);
        s
    }

    fn controls(&mut self, index: u8, count: u8) {
        self.expect([0, 0, 0x1b, 4], &[index, 0, 5]);
        self.expect([index, 0, 0, 0], &[count]);
    }

    fn descriptors(&mut self, index: u8, cids: &[u8]) {
        self.controls(index, cids.len() as u8);
        for (n, &cid) in cids.iter().enumerate() {
            self.expect([index, 1, n as u8, 0], &[0, cid, 0, 0, 0x31, 0, 2, 3, 5]);
        }
    }

    fn reporting(&mut self, index: u8) {
        for cid in [0x53, 0x56, 0xc3] {
            self.expect([index, 2, 0, cid], &[0, cid, 0x10, 0, cid, 1]);
        }
    }

    fn run(self) -> Summary {
        self.run_for(WheelQuery::None)
    }

    fn run_for(mut self, wheel_query: WheelQuery) -> Summary {
        let expected = self.steps.len();
        let fresh = table(self.slot, EMPTY);
        let result = inspect(&mut self, &fresh, NONCE, wheel_query)
            .unwrap()
            .unwrap();
        assert!(self.steps.is_empty());
        assert_eq!(result.requests(), expected);
        assert!(expected <= MAX_REQUESTS);
        result
    }
}

impl Transport for Script {
    type Error = &'static str;

    fn get(&mut self, request: &mut Request) -> Result<Packet, Self::Error> {
        let ([index, function, hi, lo], payload) =
            self.steps.pop_front().expect("unplanned request");
        let bytes = request.packet().bytes();
        let swid = bytes[3] & 15;
        assert!(!matches!(swid, 0 | 7 | 10 | 11 | 13 | 15));
        let command = function << 4 | swid;
        if index == 0 && function == 1 {
            assert_eq!(bytes, [0x10, self.slot, 0, command, 0, 0, NONCE]);
        } else {
            let mut expected = [0u8; 20];
            expected[..6].copy_from_slice(&[0x11, self.slot, index, command, hi, lo]);
            assert_eq!(bytes, expected);
        }
        let mut answer = [0; 20];
        answer[..4].copy_from_slice(&[0x11, self.slot, index, command]);
        answer[4..4 + payload.len()].copy_from_slice(&payload);
        answer[13..].copy_from_slice(b"private");
        if self.steps.is_empty() {
            (self.last)(answer)
        } else {
            Ok(Packet::Long(answer))
        }
    }
}

#[test]
fn observed_pairing_and_remapped_slot_and_indices_only_use_approved_reads() {
    for (slot, battery, controls) in [(2, 8, 9), (6, 18, 13)] {
        let mut s = Script::unified(slot, battery);
        s.descriptors(controls, &[0x50, 0x51, 0x52, 0x53, 0x56, 0xc3, 0xc4, 0xd7]);
        s.reporting(controls);
        let result = s.run();
        assert!(result.complete());
        assert_eq!(result.protocol, Some((4, 5)));
        assert_eq!(result.requests(), 17);
        for (button, cid) in result.buttons.iter().zip([0x53, 0x56, 0xc3]) {
            assert_eq!(button.flags, Some(0x0531));
            assert_eq!(button.reporting, Some((0x110, cid)));
        }
        let text = result.to_string();
        assert!(text.contains("percent=97 status=1"));
        assert!(!text.contains("private") && !text.contains("CID=00D7"));
    }
}

#[test]
fn explicit_unified_absence_allows_legacy_and_the_largest_valid_scan() {
    let mut s = Script::ping(1, 2);
    s.expect([0, 0, 0x10, 4], &[0]);
    s.expect([0, 0, 0x10, 0], &[3, 0, 1]);
    s.expect([3, 1, 0, 0], &[100, 6]);
    s.expect([3, 0, 0, 0], &[40, 39, 0]);
    s.descriptors(5, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 0xc3, 0x53, 0x56]);
    s.reporting(5);
    let report = s.run();
    assert!(report.complete());
    assert!(report.to_string().contains("percent=40 status=0"));
    assert_eq!(report.requests(), 22);
    assert_eq!(report.requests(), MAX_REQUESTS);
}

#[test]
fn no_ping_on_missing_ambiguous_or_unclassified_pairing() {
    for other in [
        bolt::Reply::Other,
        bolt::Reply::Mouse(0xb034),
        bolt::Reply::Mouse(0x1234),
        bolt::Reply::Error(3),
        bolt::Reply::Error(2),
        EMPTY,
    ] {
        let slot = if other == EMPTY { 0 } else { 2 };
        let mut s = Script::ping(2, 4);
        s.steps.clear();
        assert!(
            inspect(&mut s, &table(slot, other), NONCE, WheelQuery::None)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn unsupported_features_and_partial_controls_remain_incomplete() {
    let mut absent = Script::ping(2, 4);
    for [hi, lo] in [[0x10, 4], [0x10, 0], [0x1b, 4]] {
        absent.expect([0, 0, hi, lo], &[0]);
    }
    let result = absent.run();
    assert!(result.battery.is_none() && result.count.is_none() && !result.complete());
    let mut partial = Script::unified(2, 8);
    partial.descriptors(9, &[0x50, 0x56]);
    partial.expect([9, 2, 0, 0x56], &[0, 0x56, 0, 0, 0, 0]);
    let result = partial.run();
    assert!(!result.complete());
    assert_eq!(result.buttons[1].reporting, Some((0, 0)));
    for count in [13, 255] {
        let mut s = Script::unified(2, 8);
        s.controls(9, count);
        assert_eq!(s.run().stop, Some(Stop::BadCount));
    }
}

#[test]
fn bad_ping_and_mismatched_response_headers_stop_before_feature_discovery() {
    for major in [0, 1, 3, 5, 0x8f] {
        assert_eq!(Script::ping(2, major).run().stop, Some(Stop::BadPing));
    }
    fn flip<const OFFSET: usize>(mut bytes: [u8; 20]) -> Result<Packet, &'static str> {
        bytes[OFFSET] ^= 1;
        Ok(Packet::Long(bytes))
    }

    // Mutate report ID, device slot, index and software ID separately.
    for (mutate, reason) in [flip::<0>, flip::<1>, flip::<2>, flip::<3>]
        .into_iter()
        .zip([
            Mismatch::Format,
            Mismatch::Slot,
            Mismatch::Feature,
            Mismatch::SoftwareId,
        ])
    {
        let mut s = Script::ping(2, 4);
        s.last = mutate;
        assert_eq!(s.run().stop, Some(Stop::Unexpected(reason)));
    }
    let mut nonce = Script::ping(2, 4);
    nonce.last = flip::<6>;
    assert_eq!(nonce.run().stop, Some(Stop::BadPing));
}

#[test]
fn receiver_and_device_errors_do_not_trigger_legacy_fallback() {
    let mut receiver = Script::ping(2, 4);
    receiver.last = |r| Ok(Packet::Short([0x10, r[1], 0x8f, r[2], r[3], 4, 0]));
    assert_eq!(receiver.run().stop, Some(Stop::Receiver(4)));
    let mut device = Script::ping(2, 4);
    device.expect([0, 0, 0x10, 4], &[0]);
    device.last = |mut r| {
        r.copy_within(2..4, 3);
        r[2] = 0xff;
        r[5] = 8;
        Ok(Packet::Long(r))
    };
    assert_eq!(device.run().stop, Some(Stop::Device(8)));
}

#[test]
fn invalid_hidden_obsolete_and_reused_feature_indices_stop() {
    for (index, flags) in [(0x80, 0), (0xff, 0), (8, 0x80), (8, 0x40)] {
        let mut s = Script::ping(2, 4);
        s.expect([0, 0, 0x10, 4], &[index, flags, 1]);
        assert_eq!(s.run().stop, Some(Stop::BadFeature));
    }
    let mut s = Script::unified(2, 8);
    s.expect([0, 0, 0x1b, 4], &[8]);
    assert_eq!(s.run().stop, Some(Stop::BadFeature));
}

#[test]
fn reject_duplicate_reserved_truncated_and_unmatched_buttons() {
    let mut duplicate = Script::unified(2, 8);
    duplicate.descriptors(9, &[0x53, 0x53]);
    assert_eq!(duplicate.run().stop, Some(Stop::BadControl));
    for cid in [[0, 0], [0xff, 0xff]] {
        let mut s = Script::unified(2, 8);
        s.controls(9, 1);
        s.expect([9, 1, 0, 0], &cid);
        assert_eq!(s.run().stop, Some(Stop::BadControl));
    }
    let mut short = Script::unified(2, 8);
    short.descriptors(9, &[0x53]);
    short.last = |r| Ok(Packet::Short([0x10, r[1], r[2], r[3], 0, 0x53, 0]));
    assert_eq!(short.run().stop, Some(Stop::BadControl));
    let mut mismatch = Script::unified(2, 8);
    mismatch.descriptors(9, &[0x53]);
    mismatch.expect([9, 2, 0, 0x53], &[0, 0x56]);
    assert_eq!(mismatch.run().stop, Some(Stop::BadControl));
}

#[test]
fn transport_error_retains_prior_observations_and_budget_stops_before_io() {
    let mut s = Script::unified(2, 8);
    s.expect([0, 0, 0x1b, 4], &[9]);
    s.last = |_| Err("timeout");
    let (report, err) = inspect(&mut s, &table(2, EMPTY), NONCE, WheelQuery::None).unwrap_err();
    assert_eq!(err, "timeout");
    assert_eq!(report.stop, Some(Stop::Transport));
    assert!(report.battery.is_some() && !report.complete());
    assert!(s.steps.is_empty());
    let mut probe = Probe {
        io: &mut s,
        slot: 2,
        wheel_query: WheelQuery::None,
        result: Summary {
            requests: MAX_REQUESTS,
            ..Default::default()
        },
        transport_error: None,
    };
    assert!(matches!(
        probe.read("ping", Read::Ping(NONCE)),
        Err(Stop::Limit)
    ));
}

// 8c22084, Windows C548: observed 1004 v3 and 1B04 v5 readings. Other
// control IDs and unobserved bytes in these synthetic responses are fixtures.
fn observed_buttons(s: &mut Script, controls: u8) {
    s.descriptors(controls, &[0x50, 0x51, 0x52, 0x53, 0x56, 0xc3, 0xc4, 0xd7]);
    for cid in [0x53, 0x56, 0xc3] {
        let flags = if cid == 0xc3 { 0x11 } else { 1 };
        s.expect([controls, 2, 0, cid], &[0, cid, flags, 0, cid, 1]);
    }
}

fn observed_mouse() -> Summary {
    let mut s = Script::ping(2, 4);
    s.expect([0, 0, 0x10, 4], &[8, 0, 3]);
    s.expect([8, 0, 0, 0], &[15, 3]);
    s.expect([8, 1, 0, 0], &[100, 8, 0, 0]);
    observed_buttons(&mut s, 9);
    s.run()
}

#[test]
fn windows_mx_readings_arm_an_observation_without_any_set_request() {
    let mut report = observed_mouse();
    assert!(report.complete());
    assert_eq!(report.requests(), 17);
    assert_eq!(report.passive_index(), Some(9));
    assert_eq!(report.action_index(), Some(9));
    assert_eq!(report.input_indices(), None);
    let text = report.to_string();
    for line in [
        "Ping OK | HID++ 4.5",
        "percent=100 status=0 hint=Discharging externalPower=0",
        "reporting=0101 mapped=0053",
        "reporting=0101 mapped=0056",
        "reporting=0111 mapped=00C3",
    ] {
        assert!(text.contains(line));
    }
    report.battery = None;
    report.features[2].as_mut().unwrap().index = 14;
    assert_eq!(report.passive_index(), Some(14));
    assert_eq!(report.action_index(), Some(14));
    report.features[2].as_mut().unwrap().version = 4;
    assert_eq!(report.passive_index(), None);
    assert_eq!(report.action_index(), None);
}

#[test]
fn wheel_scan_requires_verified_buttons_and_reads_the_live_index() {
    for (slot, battery, controls, wheel) in [(2, 8, 9, 14), (6, 13, 5, 0x3f)] {
        let mut s = Script::unified(slot, battery);
        observed_buttons(&mut s, controls);
        s.expect([0, 0, 0x21, 0x50], &[wheel, 0, 0]);
        let result = s.run_for(WheelQuery::Index);
        assert!(crate::mix_trial::Buttons::from_probe(slot, &result).is_some());
        assert!(crate::mix_trial::Buttons::from_probe(1, &result).is_none());
        assert_eq!(result.requests(), 18);
        assert_eq!(
            result.input_indices(),
            Some((controls, Some(battery), Some(wheel)))
        );
        assert!(
            result
                .to_string()
                .contains(&format!("Feature 2150 index={wheel} version=0"))
        );
    }
    let mut s = Script::unified(2, 8);
    observed_buttons(&mut s, 9);
    // A changed reporting flag disables even the extra root lookup.
    s.steps.back_mut().unwrap().1[2] = 0;
    let result = s.run_for(WheelQuery::Index);
    assert!(crate::mix_trial::Buttons::from_probe(2, &result).is_none());
    assert_eq!(result.requests(), 17);
    assert_eq!(result.input_indices(), None);
}

#[test]
fn absence_legacy_or_unknown_versions_do_not_authorize_ignored_events() {
    let mut s = Script::ping(2, 4);
    s.expect([0, 0, 0x10, 4], &[0]);
    s.expect([0, 0, 0x10, 0], &[5, 0, 3]);
    s.expect([5, 1, 0, 0], &[100, 6]);
    s.expect([5, 0, 0, 0], &[95, 94, 0]);
    observed_buttons(&mut s, 9);
    s.expect([0, 0, 0x21, 0x50], &[0]);
    let result = s.run_for(WheelQuery::Index);
    assert_eq!(result.requests(), 19);
    assert_eq!(result.input_indices(), Some((9, None, None)));
    let mut s = Script::unified(2, 8);
    s.steps[1].1[2] = 4;
    observed_buttons(&mut s, 9);
    s.expect([0, 0, 0x21, 0x50], &[12, 0, 1]);
    assert_eq!(
        s.run_for(WheelQuery::Index).input_indices(),
        Some((9, None, None))
    );
}

#[test]
fn wheel_scan_stops_on_reserved_indices_ambiguous_wheel_or_failed_lookup() {
    let mut s = Script::ping(2, 4);
    s.expect([0, 0, 0x10, 4], &[0x40, 0, 3]);
    assert_eq!(s.run_for(WheelQuery::Index).stop, Some(Stop::BadFeature));
    let mut s = Script::unified(2, 8);
    s.expect([0, 0, 0x1b, 4], &[0x41, 0, 5]);
    assert_eq!(s.run_for(WheelQuery::Index).stop, Some(Stop::BadFeature));
    for reply in [[8, 0, 0], [9, 0, 0], [0x40, 0, 0], [13, 0x80, 0]] {
        let mut s = Script::unified(2, 8);
        observed_buttons(&mut s, 9);
        s.expect([0, 0, 0x21, 0x50], &reply);
        let report = s.run_for(WheelQuery::Index);
        assert_eq!(report.stop, Some(Stop::BadFeature));
        assert_eq!(report.input_indices(), None);
    }
    let mut s = Script::unified(2, 8);
    observed_buttons(&mut s, 9);
    s.expect([0, 0, 0x21, 0x50], &[14, 0, 0]);
    s.last = |_| Err("timeout");
    let (report, err) = inspect(&mut s, &table(2, EMPTY), NONCE, WheelQuery::Index).unwrap_err();
    assert!(s.steps.is_empty());
    assert_eq!(err, "timeout");
    assert_eq!(report.stop, Some(Stop::Transport));
    assert_eq!(report.input_indices(), None);
}

#[test]
fn passive_capability_alone_never_arms_windows_actions() {
    for n in 0..3 {
        let mut report = observed_mouse();
        report.buttons[n].flags = Some(0x21);
        assert!(report.passive_index().is_some());
        assert_eq!(report.action_index(), None);
        let mut report = observed_mouse();
        report.buttons[n].reporting.as_mut().unwrap().0 ^= 0x10;
        assert!(report.passive_index().is_some());
        assert_eq!(report.action_index(), None);
        let mut report = observed_mouse();
        report.buttons[n].reporting.as_mut().unwrap().1 = 0;
        assert!(report.passive_index().is_some());
        assert_eq!(report.action_index(), None);
    }
    let mut report = observed_mouse();
    report.protocol = Some((4, 4));
    assert_eq!(report.action_index(), None);
    report.protocol = Some((4, 5));
    report.count = Some(7);
    assert_eq!(report.action_index(), None);
}

#[test]
fn no_guide_for_missing_changed_or_undiverted_buttons() {
    for (n, cid) in TARGETS.into_iter().enumerate() {
        for flags in [0, 4, 5, 0x100, 0x110, 0x141, 0xffff] {
            let mut report = observed_mouse();
            report.buttons[n].reporting = Some((flags, cid));
            assert_eq!(report.passive_index(), None);
        }
        for flags in [0x0001, 0x0011, 0x00a1] {
            let mut report = observed_mouse();
            report.buttons[n].flags = Some(flags);
            assert_eq!(report.passive_index(), None);
        }
        let mut report = observed_mouse();
        report.buttons[n].reporting = Some((1, 0x50));
        assert_eq!(report.passive_index(), None);
        report.buttons[n].reporting = None;
        assert_eq!(report.passive_index(), None);
    }
    let mut report = observed_mouse();
    report.stop = Some(Stop::Transport);
    assert_eq!(report.passive_index(), None);
    report.stop = None;
    report.protocol = None;
    assert_eq!(report.passive_index(), None);
}

// Synthetic 2150 v0 responses. Only the index 16 was observed on 9ea909f.
fn wheel_script(slot: u8, index: u8, version: u8) -> Script {
    let mut s = Script::unified(slot, 8);
    observed_buttons(&mut s, 9);
    s.expect([0, 0, 0x21, 0x50], &[index, 0, version]);
    s
}

#[test]
fn batch_rechecks_live_indices_and_keeps_changed_settings_out_of_actions() {
    for (slot, wheel, mode) in [(2, 16, 1), (6, 23, 0)] {
        let mut s = wheel_script(slot, wheel, 0);
        // Temporary diversion is gone on Back. Forward maps to another CID.
        s.steps[14].1 = vec![0, 0x53, 0, 0, 0x53, 1];
        s.steps[15].1 = vec![0, 0x56, 1, 0, 0x50, 1];
        s.expect([wheel, 0, 0, 0], &[0, 18, 0, 120, 0]);
        s.expect([wheel, 1, 0, 0], &[mode, 0]);
        let result = s.run_for(WheelQuery::Batch);
        assert_eq!(result.requests(), 20);
        assert!(result.passive_index().is_none());
        assert!(result.action_index().is_none());
        assert!(result.wheel_info().is_none());
        let sample = result.batch_sample().unwrap();
        assert_eq!(sample.percent, Some(97));
        assert_eq!(
            (sample.status, sample.external, sample.level_mask),
            (1, Some(1), 8)
        );
        assert_eq!(
            sample.buttons,
            [
                (0x0531, 0x0100, 0x0053),
                (0x0531, 0x0101, 0x0050),
                (0x0531, 0x0111, 0x00c3),
            ]
        );
        assert_eq!(sample.wheel.mode == WheelMode::Diverted, mode == 1);
        assert_eq!((sample.wheel.native, sample.wheel.diverted), (18, 120));
        assert!(!format!("{sample:?}").contains("private"));
    }
}

#[test]
fn batch_rejects_incompatible_hardware_before_the_next_read() {
    for (step, byte, value, reason) in [
        (0, 1, 4, Stop::BadPing),
        (1, 0, 0, Stop::BadFeature), // no legacy fallback
        (1, 2, 4, Stop::BadFeature),
        (4, 0, 0, Stop::BadFeature),
        (4, 2, 4, Stop::BadFeature),
        (5, 0, 9, Stop::BadCount),
        (17, 2, 1, Stop::BadFeature),
    ] {
        let mut s = wheel_script(2, 16, 0);
        s.steps[step].1[byte] = value;
        s.steps.truncate(step + 1);
        let result = s.run_for(WheelQuery::Batch);
        assert_eq!(result.stop, Some(reason));
        assert!(result.batch_sample().is_none());
    }
    for (byte, value) in [(1, 0x54), (4, 0x21)] {
        let mut s = wheel_script(2, 16, 0);
        s.steps[9].1[byte] = value; // missing Back or changed descriptor
        s.steps.truncate(14);
        let result = s.run_for(WheelQuery::Batch);
        assert_eq!(result.stop, Some(Stop::BadControl));
        assert!(result.batch_sample().is_none());
    }
}

#[test]
fn batch_needs_wheel_details_and_preserves_unknown_battery_fields() {
    assert!(observed_mouse().batch_sample().is_none());
    let mut s = wheel_script(2, 16, 0);
    s.expect([16, 0, 0, 0], &[0, 18, 0, 120, 0]);
    s.expect([16, 1, 0, 0], &[1, 0]);
    let mut report = s.run_for(WheelQuery::Batch);
    report.battery = battery::parse(UNIFIED, &[15, 3], &[255, 4, 7]);
    let sample = report.batch_sample().unwrap();
    assert_eq!((sample.percent, sample.external), (None, None));
    assert_eq!((sample.status, sample.level_mask), (7, 4));
    report.stop = Some(Stop::Transport);
    assert!(report.batch_sample().is_none());
}

#[test]
fn wheel_details_use_only_zero_parameter_getters_and_live_direction_bits() {
    for (slot, index, direction, status, mode) in [
        (2, 16, 1, [1, 6], WheelMode::Diverted),
        (6, 23, 0, [0, 7], WheelMode::Native),
    ] {
        let mut s = wheel_script(slot, index, 0);
        s.expect([index, 0, 0, 0], &[1, 2, 3, 4, direction, 0x0f, 0, 1]);
        s.expect([index, 1, 0, 0], &status);
        let result = s.run_for(WheelQuery::Details);
        assert_eq!(result.requests(), 20);
        assert_eq!(result.input_indices(), Some((9, Some(8), Some(index))));
        assert_eq!(
            result.wheel_info(),
            Some(WheelInfo {
                native: 258,
                diverted: 772,
                positive_right: direction == 1,
                inverted: status[1] == 7,
                mode,
            })
        );
        let text = result.to_string();
        assert!(text.contains(&format!(
            "Wheel 2150 mode={mode:?} nativeResolution=258 divertedResolution=772"
        )));
        assert!(!text.contains("private"));
    }
}

#[test]
fn no_wheel_detail_gets_without_opt_in_verified_buttons_and_supported_version() {
    let result = wheel_script(2, 16, 0).run_for(WheelQuery::Index);
    assert!(result.wheel_info().is_none());
    assert_eq!(result.requests(), 18);
    assert!(!result.to_string().contains("Wheel 2150 mode="));
    let mut changed = Script::unified(2, 8);
    observed_buttons(&mut changed, 9);
    changed.steps.back_mut().unwrap().1[2] = 0;
    let result = changed.run_for(WheelQuery::Details);
    assert_eq!(result.requests(), 17);
    assert!(result.wheel_info().is_none());
    for (index, version) in [(0, 0), (9, 0), (0x40, 0), (16, 1)] {
        let result = wheel_script(2, index, version).run_for(WheelQuery::Details);
        assert_eq!(result.stop, Some(Stop::BadFeature));
        assert!(result.input_indices().is_none());
        assert!(result.wheel_info().is_none());
    }
}

#[test]
fn bad_wheel_info_stops_before_status_query() {
    for info in [[0, 0, 1, 2], [0, 24, 0, 0]] {
        let mut s = wheel_script(2, 16, 0);
        s.expect([16, 0, 0, 0], &info);
        let result = s.run_for(WheelQuery::Details);
        assert_eq!(result.stop, Some(Stop::BadWheel));
        assert!(result.wheel_info().is_none());
    }
    let mut short = wheel_script(2, 16, 0);
    short.expect([16, 0, 0, 0], &[0, 24, 2]);
    short.last = |r| Ok(Packet::Short([0x10, r[1], r[2], r[3], r[4], r[5], r[6]]));
    let result = short.run_for(WheelQuery::Details);
    assert_eq!(result.stop, Some(Stop::BadWheel));
    assert_eq!(result.requests(), 19);
}

#[test]
fn invalid_mode_stale_status_and_transport_failure_do_not_publish_wheel_info() {
    let status = |mode| {
        let mut s = wheel_script(2, 16, 0);
        s.expect([16, 0, 0, 0], &[0, 24, 1, 2, 1]);
        s.expect([16, 1, 0, 0], &[mode, 1]);
        s
    };
    for mode in [2, 0x81, 0xff] {
        let result = status(mode).run_for(WheelQuery::Details);
        assert_eq!(result.stop, Some(Stop::BadWheel));
        assert!(result.wheel_info().is_none());
        assert!(!result.to_string().contains("Wheel 2150 mode="));
    }
    let mut stale = status(1);
    stale.last = |mut r| {
        r[3] = 0;
        Ok(Packet::Long(r))
    };
    let result = stale.run_for(WheelQuery::Details);
    assert_eq!(
        result.stop,
        Some(Stop::Unexpected(Mismatch::Notification {
            index: 16,
            command: 0
        }))
    );
    assert!(result.wheel_info().is_none());
    let mut failed = status(1);
    failed.last = |_| Err("timeout");
    let (report, error) =
        inspect(&mut failed, &table(2, EMPTY), NONCE, WheelQuery::Details).unwrap_err();
    assert_eq!(error, "timeout");
    assert_eq!(report.stop, Some(Stop::Transport));
    assert!(report.wheel_info().is_none());
    assert!(failed.steps.is_empty());
}

#[test]
fn cable_cycle_uses_three_independent_bounded_scans_and_one_summary() {
    let mut attempts = 0;
    let (batch, result) = Batch::collect::<()>(Kind::Cable, |step, expected| {
        let fresh = table(2, EMPTY);
        let slot = fresh.observed_slot().unwrap();
        assert!(expected.is_none_or(|old| old == slot));
        // Cable fields and total requests match 186a503. Raw packets and
        // the per-open change of feature index are synthetic.
        let index = 15 + step as u8;
        let mut io = wheel_script(slot, index, 0);
        let plugged = u8::from(step == 2);
        io.steps[3].1 = vec![95, 8, plugged, plugged];
        io.expect([index, 0, 0, 0], &[0, 18, 0, 120, 0]);
        io.expect([index, 1, 0, 0], &[1, 0]);
        let mouse = inspect(&mut io, &fresh, NONCE, WheelQuery::Batch)
            .unwrap()
            .unwrap();
        assert!(io.steps.is_empty());
        assert_eq!(mouse.requests(), BATCH_REQUESTS);
        attempts += fresh.requests() + mouse.requests();
        Ok(Some((slot, mouse.batch_sample().unwrap())))
    });
    result.unwrap();
    assert!(batch.passed());
    assert_eq!(attempts, 78);
    let text = batch.to_string();
    assert_eq!(text.lines().count(), 1);
    assert!(!text.contains("private"));
}

#[test]
fn power_cycle_rediscovers_all_indices_and_observes_resets_without_writing_settings() {
    // Synthetic before/after snapshots. The user operates the switch; the
    // two reads alone cannot prove an intervening wireless disconnection.
    for reset in [false, true] {
        let mut attempts = 0;
        let (batch, result) = Batch::collect::<()>(Kind::PowerCycle, |step, expected| {
            let fresh = table(2, EMPTY);
            let slot = fresh.observed_slot().unwrap();
            assert_eq!(expected, (step == 2).then_some(slot));
            let (battery, controls, wheel) = [(8, 9, 16), (12, 6, 19)][step - 1];
            let mut io = Script::unified(slot, battery);
            io.steps[3].1 = vec![95, 8, 0, 0];
            observed_buttons(&mut io, controls);
            let lost = reset && step == 2;
            if lost {
                // Clear temporary diversion on all three buttons.
                for (_, payload) in io.steps.iter_mut().rev().take(3) {
                    payload[2] &= !1;
                }
            }
            io.expect([0, 0, 0x21, 0x50], &[wheel, 0, 0]);
            io.expect([wheel, 0, 0, 0], &[0, 18, 0, 120, 0]);
            io.expect([wheel, 1, 0, 0], &[u8::from(!lost), 0]);
            let mouse = inspect(&mut io, &fresh, NONCE, WheelQuery::Batch)
                .unwrap()
                .unwrap();
            assert!(io.steps.is_empty());
            assert_eq!(mouse.requests(), BATCH_REQUESTS);
            assert_eq!(mouse.action_index(), (!lost).then_some(controls));
            attempts += fresh.requests() + mouse.requests();
            Ok(Some((slot, mouse.batch_sample().unwrap())))
        });
        result.unwrap();
        assert_eq!(attempts, 52);
        assert_eq!(batch.passed(), !reset);
        let text = batch.to_string();
        let comparison = if reset { "CHANGED" } else { "SAME" };
        assert!(text.contains(&format!("buttons={comparison} wheel={comparison}")));
        assert!(!text.contains("private"));
    }
}

#[test]
fn status_trial_reads_only_the_observed_unified_battery() {
    for index in [8, 11] {
        let mut io = Script::unified(2, index);
        io.steps[3].1 = vec![95, 8, 0, 0];
        let result = io.run_for(WheelQuery::BatteryOnly);
        assert_eq!(result.requests(), POWER_REQUESTS);
        let sample = result.power_sample().unwrap();
        assert_eq!(sample.percent, Some(95));
        assert_eq!(sample.charge(), crate::lights::Charge::Discharging);
        assert!(result.action_index().is_none());
        assert!(result.batch_sample().is_none());
    }
    for (step, field, value) in [(0, 1, 4), (1, 0, 0), (1, 2, 2)] {
        let mut io = Script::unified(2, 8);
        io.steps[step].1[field] = value;
        io.steps.truncate(step + 1);
        let summary = io.run_for(WheelQuery::BatteryOnly);
        assert!(summary.power_sample().is_none());
        assert!(summary.stop.is_some());
    }
}

fn notification(slot: u8, index: u8, command: u8, data: [u8; 4]) -> [u8; 20] {
    let mut bytes = [0xab; 20];
    bytes[..4].copy_from_slice(&[0x11, slot, index, command]);
    bytes[4..8].copy_from_slice(&data);
    bytes
}

#[test]
fn power_feed_requires_same_slot_observed_caps_and_valid_initial_status() {
    let result = Script::unified(2, 8).run_for(WheelQuery::BatteryOnly);
    for slot in [0, 1, 3, 6, 7, 0xff] {
        assert!(result.power_feed(slot).is_none());
    }
    for (step, offset, value) in [
        (2, 0, 7),
        (2, 1, 1),
        (2, 1, 2),
        (3, 0, 101),
        (3, 1, 3),
        (3, 2, 4),
        (3, 3, 2),
    ] {
        let mut io = Script::unified(2, 8);
        io.steps[step].1[offset] = value;
        assert!(io.run_for(WheelQuery::BatteryOnly).power_feed(2).is_none());
    }
    let mut short = Script::unified(2, 8);
    short.last = |r| Ok(Packet::Short(r[..7].try_into().unwrap()));
    assert!(
        short
            .run_for(WheelQuery::BatteryOnly)
            .power_feed(2)
            .is_none()
    );
}

#[test]
fn power_feed_follows_fresh_feature_lookup_and_preserves_uncertain_charge() {
    use crate::lights::Charge;
    for (slot, index) in [(2, 8), (6, 11)] {
        let summary = Script::unified(slot, index).run_for(WheelQuery::BatteryOnly);
        let feed = summary.power_feed(slot).unwrap();
        for (data, charge) in [
            ([0, 1, 0, 0], Charge::Discharging),
            ([95, 8, 1, 1], Charge::Charging),
            ([31, 2, 1, 0], Charge::Unknown),
            ([63, 4, 0, 1], Charge::Unknown),
            ([95, 8, 2, 1], Charge::Unknown),
            ([99, 8, 3, 1], Charge::Unknown),
            ([100, 8, 0, 0], Charge::Discharging),
        ] {
            let value = feed
                .observe(&notification(slot, index, 0, data))
                .unwrap()
                .unwrap();
            assert_eq!(value.percent, Some(data[0]));
            assert_eq!(value.status, data[2]);
            assert_eq!(value.external, Some(data[3]));
            assert_eq!(value.charge(), charge);
        }
        for (other, command) in [(9, 0), (9, 0x20), (16, 0), (1, 0x10)] {
            assert!(
                feed.observe(&notification(slot, other, command, [0xff; 4]))
                    .unwrap()
                    .is_none()
            );
        }
        if index != 8 {
            assert!(
                feed.observe(&notification(slot, 8, 0, [95, 8, 1, 1]))
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(summary.requests(), POWER_REQUESTS);
    }
}

#[test]
fn power_feed_rejects_replies_reserved_indices_malformed_values_and_other_slots() {
    let feed = Script::unified(2, 8)
        .run_for(WheelQuery::BatteryOnly)
        .power_feed(2)
        .unwrap();
    let good = notification(2, 8, 0, [95, 8, 1, 1]);
    for (offset, value) in [
        (0, 0x10),
        (1, 0),
        (1, 1),
        (1, 0xff),
        (2, 0),
        (2, 0x40),
        (2, 0x8f),
        (2, 0xff),
        (3, 1),
        (3, 0x10),
        (3, 0x1e),
        (4, 101),
        (4, 0xff),
        (5, 0),
        (5, 3),
        (5, 0x10),
        (6, 4),
        (6, 0xff),
        (7, 2),
    ] {
        let mut bad = good;
        bad[offset] = value;
        assert!(feed.observe(&bad).is_err());
    }
    assert!(feed.observe(&notification(2, 9, 0x19, [0; 4])).is_err());
}

#[test]
fn temporary_trial_needs_a_complete_native_snapshot_of_the_same_b034() {
    use super::temporary::Snapshot;
    let mut io = wheel_script(2, 16, 0);
    for (_, payload) in io.steps.iter_mut().skip(14).take(3) {
        payload[2..].fill(0);
    }
    io.steps[3].1 = vec![95, 8, 0, 0];
    io.expect([16, 0, 0, 0], &[0, 18, 0, 120, 0]);
    io.expect([16, 1, 0, 0], &[0, 0]);
    let mut mouse = io.run_for(WheelQuery::Batch);
    assert_eq!(mouse.batch_sample().unwrap().buttons, [(0x0531, 0, 0); 3]);
    assert!(Snapshot::from_probe(2, &mouse).is_some());
    assert!(Snapshot::from_probe(3, &mouse).is_none());
    mouse.wheel.as_mut().unwrap().mode = WheelMode::Diverted;
    assert!(Snapshot::from_probe(2, &mouse).is_none());
    mouse.wheel.as_mut().unwrap().mode = WheelMode::Native;
    mouse.features[3].as_mut().unwrap().index = 9;
    assert!(Snapshot::from_probe(2, &mouse).is_none());
    mouse.features[3].as_mut().unwrap().index = 16;
    mouse.requests -= 1;
    assert!(Snapshot::from_probe(2, &mouse).is_none());
}

// Use the original GET order for the recorded failure. The log did not
// contain the offending header, so the mismatched software ID is synthetic.
#[test]
fn pilot_e97b8dd_stopped_before_reporting_or_device_control() {
    let mut io = wheel_script(2, 16, 0);
    io.steps[3].1 = vec![95, 8, 0, 0];
    io.steps.truncate(12);
    io.last = |mut packet| {
        assert_eq!(&packet[..4], &[0x11, 2, 9, 0x1e]);
        packet[3] = 0x1c;
        Ok(Packet::Long(packet))
    };
    let report = io.run_for(WheelQuery::Batch);
    assert_eq!(3 + 6 + report.requests(), 21);
    assert_eq!(
        report.buttons.map(|b| b.flags),
        [Some(0x531), Some(0x531), None]
    );
    assert!(report.buttons.iter().all(|b| b.reporting.is_none()));
    assert!(temporary::Snapshot::from_probe(2, &report).is_none());
    let reason = crate::pilot_trial::record::mx_setup_failure(6, Some(&report));
    assert_eq!(
        reason,
        "MX setup | MX requests=12 | control info #6 | Unexpected(SoftwareId) | skipped notices=0 | no settings changed"
    );
}

fn temporary_script(wheel_index: u8, mode: u8) -> Script {
    let mut script = wheel_script(2, wheel_index, 0);
    // Only the feature lookup moves before the first descriptor.
    let wheel = script.steps.remove(17).unwrap();
    script.steps.insert(6, wheel);
    script.expect([wheel_index, 0, 0, 0], &[0, 18, 0, 120, 0]);
    script.expect([wheel_index, 1, 0, 0], &[mode, 0]);
    script
}

#[test]
fn pilot_4037194_completes_reads_but_leaves_the_existing_diverted_profile_alone() {
    let pairing = table(2, EMPTY);
    let slot = pairing.observed_slot().unwrap();
    let mut io = temporary_script(16, 1);
    io.steps[3].1 = vec![95, 8, 0, 0];
    let mouse = inspect(&mut io, &pairing, NONCE, WheelQuery::Temporary)
        .unwrap()
        .unwrap();
    assert!(io.steps.is_empty());
    assert!(mouse.batch_sample().unwrap().observed_settings());
    assert!(temporary::Snapshot::from_probe(slot, &mouse).is_none());

    // Both runs produced the same console scan and original local stop reason.
    // Keep that fixture intact when extending the pilot file.
    let log = include_str!("../../tests/fixtures/pilot-4037194-profile.txt").replace("\r\n", "\n");
    let attempts = 3 + pairing.requests() + mouse.requests();
    assert!(log.starts_with(&format!(
        "Glance HID write attempts={attempts}\n{pairing}\n{mouse}\n"
    )));
    let original = format!("MX setup | {}", mouse.scan_diagnostic());
    assert!(log.contains(&format!("\nStopped | {original} | no settings changed\n")));
    let reason = crate::pilot_trial::record::mx_setup_failure(pairing.requests(), Some(&mouse));
    assert_eq!(
        reason,
        format!(
            "{original} | profile=KnownNonNative | wheel=Diverted | reporting/mapped Back=0101/0053 Forward=0101/0056 Thumb=0111/00C3 | no settings changed"
        )
    );
}

#[test]
fn pilot_profile_labels_only_the_exact_observed_button_and_wheel_settings() {
    let reason = |mouse: &Summary| crate::pilot_trial::record::mx_setup_failure(6, Some(mouse));
    let native = temporary_script(16, 0).run_for(WheelQuery::Temporary);
    assert!(reason(&native).contains("profile=Other | wheel=Native"));

    for i in 0..3 {
        let mut mouse = temporary_script(16, 1).run_for(WheelQuery::Temporary);
        let (flags, cid) = mouse.buttons[i].reporting.unwrap();
        for changed in [(flags, 0), (0, cid)] {
            mouse.buttons[i].reporting = Some(changed);
            let text = reason(&mouse);
            assert!(text.contains("profile=Other | wheel=Diverted"));
            let label = ["Back", "Forward", "Thumb"][i];
            assert!(text.contains(&format!("{label}={:04X}/{:04X}", changed.0, changed.1)));
            assert!(temporary::Snapshot::from_probe(2, &mouse).is_none());
        }
    }
}

#[test]
fn pilot_setup_never_infers_settings_from_partial_or_failed_reads() {
    let mut io = temporary_script(16, 1);
    io.last = |mut reply| {
        reply[4] = 2; // invalid wheel mode on the final GET
        Ok(Packet::Long(reply))
    };
    let failed = io.run_for(WheelQuery::Temporary);
    assert_eq!(failed.requests(), BATCH_REQUESTS);
    let mut partial = temporary_script(16, 1).run_for(WheelQuery::Temporary);
    partial.requests -= 1;
    let mut missing = temporary_script(16, 1).run_for(WheelQuery::Temporary);
    missing.buttons[2].reporting = None;
    let complete = temporary_script(16, 1).run_for(WheelQuery::Temporary);
    for (requests, mouse) in [(6, failed), (6, partial), (6, missing), (5, complete)] {
        assert_eq!(
            crate::pilot_trial::record::mx_setup_failure(requests, Some(&mouse)),
            format!(
                "MX setup | {} | no settings changed",
                mouse.scan_diagnostic()
            )
        );
    }
}

struct Interleaved {
    script: Script,
    pending: VecDeque<Packet>,
}

impl Interleaved {
    fn new(pending: Vec<Packet>) -> Self {
        let mut script = temporary_script(19, 0);
        for (_, payload) in script.steps.iter_mut().skip(15).take(3) {
            payload[2..].fill(0);
        }
        Self {
            script,
            pending: pending.into(),
        }
    }

    fn scan(&mut self) -> Summary {
        inspect(self, &table(2, EMPTY), NONCE, WheelQuery::Temporary)
            .unwrap()
            .unwrap()
    }
}

impl Transport for Interleaved {
    type Error = &'static str;

    fn get(&mut self, request: &mut Request) -> Result<Packet, Self::Error> {
        let mut response = Some(self.script.get(request));
        let sixth = request.packet().bytes()[2..5] == [9, 0x18, 5];
        request.receive(|| {
            if sixth && let Some(packet) = self.pending.pop_front() {
                return Ok(packet);
            }
            response.take().expect("read past matching reply")
        })
    }
}

fn wheel_notice(index: u8) -> Packet {
    let mut bytes = notification(2, index, 0, [0; 4]);
    bytes[8..10].copy_from_slice(&[1, 0]);
    Packet::Long(bytes)
}

#[test]
fn temporary_scan_waits_for_descriptor_without_resubmitting_or_counting_events_as_replies() {
    let mut io = Interleaved::new(vec![
        wheel_notice(19),
        Packet::Long(notification(2, 8, 0, [99, 8, 1, 1])),
    ]);
    let report = io.scan();
    assert_eq!(report.requests(), BATCH_REQUESTS);
    assert!(io.pending.is_empty() && io.script.steps.is_empty());
    assert_eq!(report.skipped_notices(), 2);
    assert_eq!(report.batch_sample().unwrap().percent, Some(97));
    assert!(temporary::Snapshot::from_probe(2, &report).is_some());
}

#[test]
fn temporary_scan_rejects_unrelated_headers_invalid_notifications_and_buttons() {
    for packet in [
        wheel_notice(16), // historical index, not the one observed now
        Packet::Long(notification(2, 19, 0, [0; 4])), // invalid wheel flags
        Packet::Long(notification(2, 8, 0, [101, 8, 0, 0])),
        Packet::Long(notification(3, 8, 0, [95, 8, 0, 0])),
        Packet::Long(notification(2, 9, 0, [0, 0xc3, 0, 0])),
        Packet::Long(notification(2, 9, 0, [0; 4])),
        Packet::Long(notification(2, 9, 0x10, [0; 4])),
        Packet::Long(notification(2, 9, 0x19, [0; 4])),
        Packet::Long(notification(2, 9, 0x28, [0; 4])),
        Packet::Long(notification(2, 0xff, 9, [0x18, 2, 0, 0])),
        Packet::Short([0x10, 2, 0x8f, 9, 0x18, 2, 0]),
        Packet::Short([0x10, 2, 8, 0, 95, 8, 0]),
    ] {
        let mut io = Interleaved::new(vec![wheel_notice(19), packet, wheel_notice(19)]);
        let report = io.scan();
        assert_eq!(report.skipped_notices(), 1);
        assert_eq!(report.requests(), 13);
        assert_eq!(io.pending.len(), 1);
        assert!(report.scan_diagnostic().contains("control info #6"));
        assert!(temporary::Snapshot::from_probe(2, &report).is_none());
    }
}

#[test]
fn notification_limit_and_read_failure_cannot_authorize_a_snapshot() {
    for count in [MAX_NOTICES, MAX_NOTICES + 1] {
        let mut io = Interleaved::new((0..count).map(|_| wheel_notice(19)).collect());
        let report = io.scan();
        assert_eq!(report.skipped_notices(), MAX_NOTICES);
        if count == MAX_NOTICES {
            assert!(report.complete());
        } else {
            assert_eq!(report.stop, Some(Stop::Unexpected(Mismatch::NoticeLimit)));
            assert!(report.batch_sample().is_none());
        }
    }

    let mut io = Interleaved::new(vec![wheel_notice(19)]);
    io.script.steps.truncate(13);
    io.script.last = |_| Err("timeout");
    let (report, error) =
        inspect(&mut io, &table(2, EMPTY), NONCE, WheelQuery::Temporary).unwrap_err();
    assert_eq!(error, "timeout");
    assert_eq!(report.skipped_notices(), 1);
    assert_eq!(report.stop, Some(Stop::Transport));
    assert!(report.batch_sample().is_none());
}

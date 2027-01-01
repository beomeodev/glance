// Synthetic responses model the observed native baseline. No HID handles.
use super::*;
use crate::mx_reports::Route;

const CIDS: [u8; 3] = [0x53, 0x56, 0xc3];
const INITIAL: Snapshot = Snapshot {
    device: Device {
        slot: 2,
        controls: 9,
        battery: 8,
        wheel: 16,
    },
    settings: [(0, 0); 3],
};

#[derive(Clone, Copy)]
enum Fault {
    None,
    BeforeSubmit,
    SelfMapped,
    LostAck(usize),
    WrongEcho(usize),
    Refused(usize),
    Cancel,
    WrongOrder,
    ChangedTarget,
    Detached,
    Foreign((u16, u16)),
}

struct Mouse {
    state: Snapshot,
    fault: Fault,
    writes: Vec<(u8, u8)>,
    calls: usize,
    observed: bool,
    refreshed: bool,
}

impl Mouse {
    fn new(fault: Fault) -> Self {
        Self {
            state: INITIAL,
            fault,
            writes: vec![],
            calls: 0,
            observed: false,
            refreshed: false,
        }
    }
}

impl Host for Mouse {
    type Error = &'static str;

    fn exchange(&mut self, cmd: &Command) -> Result<Packet, Self::Error> {
        self.calls += 1;
        let mut p = cmd.checked_bytes(self.refreshed).unwrap();
        assert_eq!(&p[..3], &[0x11, 2, 9]);
        assert_eq!(p[4], 0);
        let i = CIDS.iter().position(|&cid| cid == p[5]).unwrap();
        // No remap destination, extended flags, raw movement or trailing data.
        assert_eq!(p[7..], [0; 13]);
        match (p[3] >> 4, p[6]) {
            (2, 0) => {
                assert!(matches!(p[3] & 15, 8 | 9 | 12 | 14));
                let (flags, mapping) = self.state.settings[i];
                [p[6], p[9]] = flags.to_le_bytes();
                p[7..9].copy_from_slice(&mapping.to_be_bytes());
            }
            (3, mode @ (2 | 3)) => {
                assert_eq!(self.refreshed, mode == 2);
                assert_eq!(p[3] & 15, if mode == 2 { 8 } else { 9 });
                if matches!(self.fault, Fault::BeforeSubmit) {
                    return Err("cancel before submit");
                }
                self.writes.push((p[5], mode));
                let n = self.writes.len();
                if !matches!(self.fault, Fault::Refused(at) if n == at) {
                    let mapping = if mode == 3 && matches!(self.fault, Fault::SelfMapped) {
                        u16::from(CIDS[i])
                    } else {
                        0
                    };
                    self.state.settings[i] = (u16::from(mode & 1), mapping);
                }
                match self.fault {
                    Fault::LostAck(at) if n == at => return Err("timeout"),
                    Fault::WrongEcho(at) if n == at => p[5] ^= 1,
                    _ => {}
                }
            }
            _ => panic!("unexpected command"),
        }
        Ok(Packet::Long(p))
    }

    fn submitted(&self) -> bool {
        !matches!(self.fault, Fault::BeforeSubmit)
    }

    fn observe(&mut self, routes: Reports, signals: &mut Capture) -> Result<(), Self::Error> {
        assert_eq!(self.state.settings, [(1, 0); 3]);
        assert!(!self.observed && !self.refreshed);
        self.observed = true;
        if matches!(self.fault, Fault::Cancel) {
            return Err("cancel");
        }
        let mut order = CIDS;
        if matches!(self.fault, Fault::WrongOrder) {
            order.swap(0, 1);
        }
        for cid in order {
            for value in [cid, 0] {
                let mut p = [0u8; 20];
                p[..6].copy_from_slice(&[0x11, 2, 9, 0, 0, value]);
                assert_eq!(routes.route(&p), Route::Button);
                if !signals.feed(&p) {
                    return Err("order");
                }
            }
        }
        Ok(())
    }

    fn refresh(&mut self, slot: u8) -> Result<Option<Snapshot>, Self::Error> {
        assert!(!self.refreshed);
        assert_eq!(slot, 2);
        self.refreshed = true;
        match self.fault {
            Fault::ChangedTarget => self.state.device.controls = 7,
            Fault::Detached => return Err("disconnected"),
            Fault::Foreign(value) => self.state.settings[1] = value,
            _ => {}
        }
        Ok(Some(self.state))
    }
}

#[test]
fn three_releases_are_observed_before_verified_reverse_cleanup() {
    let mut mouse = Mouse::new(Fault::None);
    let outcome = run(&mut mouse, INITIAL);
    assert!(outcome.passed());
    assert!(!outcome.needs_recovery());
    assert_eq!(mouse.state.settings, INITIAL.settings);
    assert_eq!(mouse.calls, 18);
    assert_eq!(SUCCESS_ATTEMPTS, 2 * 26 + mouse.calls);
    assert_eq!(
        mouse.writes,
        [
            (0x53, 3),
            (0x56, 3),
            (0xc3, 3),
            (0xc3, 2),
            (0x56, 2),
            (0x53, 2)
        ]
    );
    // ccba5e5 recorded the trial summary, not raw HID packets. The first
    // line belongs to the Windows CLI, outside the portable state machine.
    let code = if outcome.passed() { 0 } else { 3 };
    let replay =
        format!("{outcome}\nGlance HID write attempts={SUCCESS_ATTEMPTS}\nExitCode={code}");
    let recorded = include_str!("../../../tests/fixtures/mx-temp-ccba5e5.txt");
    assert_eq!(
        replay.lines().collect::<Vec<_>>(),
        recorded.lines().skip(1).collect::<Vec<_>>()
    );
}

#[test]
fn reject_non_native_baselines_and_recheck_before_each_write() {
    for i in 0..3 {
        for foreign in [(1, 0), (0, 0x53), (0x101, 0x56), (0x111, 0xc3)] {
            let mut mouse = Mouse::new(Fault::None);
            mouse.state.settings[i] = foreign;
            let baseline = mouse.state;
            let rejected = run(&mut mouse, baseline);
            assert!(!rejected.passed());
            let reason = rejected.to_string();
            assert!(reason.contains("Stopped: Baseline"));
            assert!(reason.contains(&format!("before={:04X}/{:04X}", foreign.0, foreign.1)));
            assert_eq!(mouse.calls, 0);
            assert!(!mouse.refreshed);
            // The same change between discovery and SET must be preserved too.
            let outcome = run(&mut mouse, INITIAL);
            assert!(!outcome.passed());
            assert!(!outcome.needs_recovery());
            assert_eq!(mouse.writes.len(), 2 * i);
            assert_eq!(mouse.state.settings, baseline.settings);
        }
    }
}

#[test]
fn ambiguous_enable_restores_the_attempted_prefix_including_the_last_cid() {
    for n in 1..=3 {
        for fault in [Fault::LostAck(n), Fault::WrongEcho(n), Fault::Refused(n)] {
            let mut mouse = Mouse::new(fault);
            let outcome = run(&mut mouse, INITIAL);
            assert!(!mouse.observed);
            assert!(!outcome.passed());
            assert!(!outcome.needs_recovery());
            assert_eq!(mouse.state.settings, INITIAL.settings);
            let written = n - usize::from(matches!(fault, Fault::Refused(_)));
            let expected: Vec<_> = CIDS[..n]
                .iter()
                .map(|&cid| (cid, 3))
                .chain(CIDS[..written].iter().rev().map(|&cid| (cid, 2)))
                .collect();
            assert_eq!(mouse.writes, expected);
        }
    }
}

#[test]
fn failed_observation_still_restores_but_detachment_or_identity_change_blocks_writes() {
    for fault in [
        Fault::Cancel,
        Fault::WrongOrder,
        Fault::ChangedTarget,
        Fault::Detached,
    ] {
        let mut mouse = Mouse::new(fault);
        let outcome = run(&mut mouse, INITIAL);
        let detached = matches!(fault, Fault::ChangedTarget | Fault::Detached);
        assert!(mouse.observed && mouse.refreshed);
        assert!(!outcome.passed());
        assert_eq!(mouse.writes.len(), if detached { 3 } else { 6 });
        assert_eq!(outcome.needs_recovery(), detached);
    }
}

#[test]
fn foreign_mapping_or_flags_are_never_cleared_but_other_buttons_are_restored() {
    for foreign in [(1, 0x53), (5, 0), (0x101, 0x56)] {
        let mut mouse = Mouse::new(Fault::Foreign(foreign));
        let outcome = run(&mut mouse, INITIAL);
        assert!(!outcome.passed());
        assert!(outcome.needs_recovery());
        assert_eq!(mouse.state.settings, [BASE, foreign, BASE]);
        assert_eq!(mouse.writes[3..], [(0xc3, 2), (0x53, 2)]);
    }
}

#[test]
fn release_readback_distinguishes_lost_ack_from_unrestored_state_without_retries() {
    for n in 4..=6 {
        for fault in [Fault::LostAck(n), Fault::WrongEcho(n), Fault::Refused(n)] {
            let mut mouse = Mouse::new(fault);
            let outcome = run(&mut mouse, INITIAL);
            assert!(!outcome.passed());
            assert_eq!(outcome.needs_recovery(), matches!(fault, Fault::Refused(_)));
            assert_eq!(mouse.writes.len(), 6);
            assert_eq!(
                outcome.needs_recovery(),
                mouse.state.settings != INITIAL.settings
            );
        }
    }
}

#[test]
fn never_claim_an_unsent_enable_or_allow_bad_bytes_in_either_phase() {
    let mut mouse = Mouse::new(Fault::BeforeSubmit);
    let outcome = run(&mut mouse, INITIAL);
    assert!(!outcome.passed() && !outcome.needs_recovery());
    assert!(mouse.writes.is_empty() && !mouse.refreshed);
    let cmd = Command::new(INITIAL.device, 0, Some(true), 9);
    assert!(cmd.checked_bytes(true).is_none());
    for (i, v) in [
        (0, 0x10),
        (1, 0),
        (1, 7),
        (2, 0),
        (2, 64),
        (3, 0x40),
        (4, 1),
        (5, 0x50),
        (6, 0x33),
        (6, 0x0f),
        (7, 1),
        (8, 0x53),
        (9, 1),
        (19, 1),
    ] {
        let mut raw = cmd.0;
        raw[i] = v;
        assert!(Command(raw).checked_bytes(false).is_none());
        assert!(Command(raw).checked_bytes(true).is_none());
    }
    let off = Command::new(INITIAL.device, 1, Some(false), 8);
    assert!(off.checked_bytes(false).is_none());
}

#[test]
fn integrated_idle_run_needs_no_prescribed_input_and_reports_only_verified_settings() {
    let mut mouse = Mouse::new(Fault::None);
    let result = session(&mut mouse, INITIAL, |m, routes| {
        assert_eq!(m.state.settings, [(1, 0); 3]);
        assert_eq!(routes.buttons(), (2, 9));
        assert_eq!(m.calls, 9);
        // No reports requested or clicks synthesized during the dwell.
        Ok(())
    });
    assert!(result.passed() && !result.needs_recovery());
    assert_eq!(mouse.state.settings, INITIAL.settings);
    assert_eq!(mouse.calls, 18);
    let recorded = include_str!("../../../tests/fixtures/pilot-4037194-complete.txt");
    assert_eq!(
        result.to_string(),
        recorded.lines().take(2).collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn integrated_session_recovers_on_body_failure_and_does_not_arm_unobserved_mapping() {
    for fault in [
        Fault::SelfMapped,
        Fault::LostAck(2),
        Fault::None,
        Fault::Detached,
    ] {
        let mut mouse = Mouse::new(fault);
        let mut armed = false;
        let result = session(&mut mouse, INITIAL, |_, _| {
            armed = true;
            Err("pending reader failed")
        });
        assert_eq!(armed, matches!(fault, Fault::None | Fault::Detached));
        assert!(!result.passed());
        assert_eq!(result.needs_recovery(), matches!(fault, Fault::Detached));
        if !result.needs_recovery() {
            assert_eq!(mouse.state.settings, INITIAL.settings);
        }
    }
}

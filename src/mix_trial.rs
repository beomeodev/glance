//! A single Back/Forward pair during a live desk session. Only a complete
//! short click can request an audio change. There is no repeat timer.
use crate::{
    desk_trial,
    input::{Direction, volume},
    mx_probe,
    mx_reports::{Reports, Route},
    mx_signals::Capture,
};
use std::fmt;

// Query the wheel index for routing, omitting the two wheel detail GETs.
pub(crate) const MOUSE_REQUESTS: usize = mx_probe::BATCH_REQUESTS - 2;
const MAX_CLICK_MS: u64 = 1_500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Lower,
    Restore,
}

pub(crate) struct Buttons {
    reports: Reports,
    capture: Capture,
    pressed_ms: u64,
    generation: Option<u64>,
    stopped: Option<&'static str>,
}

impl Buttons {
    pub(crate) fn from_probe(slot: u8, mouse: &mx_probe::Summary) -> Option<Self> {
        // An exact, still-diverted layout and a verified power feed on the
        // same slot are required. Never send SET to create that layout.
        mouse.power_feed(slot)?;
        let (buttons, Some(battery), Some(wheel)) = mouse.input_indices()? else {
            return None;
        };
        Some(Self::new(slot, buttons, battery, wheel))
    }

    fn new(slot: u8, buttons: u8, battery: u8, wheel: u8) -> Self {
        Self {
            reports: Reports::new(slot, buttons, Some(battery), Some(wheel)),
            capture: Capture::side_pair(slot, buttons),
            pressed_ms: 0,
            generation: None,
            stopped: None,
        }
    }

    fn reject(&mut self, reason: &'static str) -> Result<Option<Action>, &'static str> {
        self.stopped = Some(reason);
        Err(reason)
    }

    pub(crate) fn observe(
        &mut self,
        bytes: &[u8],
        now_ms: u64,
        generation: Option<u64>,
    ) -> Result<Option<Action>, &'static str> {
        if let Some(reason) = self.stopped {
            return Err(reason);
        }
        match self.reports.route(bytes) {
            Route::Background | Route::Wheel { .. } => return Ok(None),
            Route::Stop => return self.reject("UnexpectedReport"),
            // Ignore extra clicks while the final volume bar is visible.
            Route::Button if self.capture.passed() => return Ok(None),
            Route::Button => {}
        }
        let held = self.capture.held();
        if !self.capture.feed(bytes) {
            return self.reject("ButtonSequence");
        }
        if (held || self.capture.held())
            && (generation.is_none() || (held && self.generation != generation))
        {
            return self.reject("ButtonNotArmed");
        }
        if held && !matches!(now_ms.checked_sub(self.pressed_ms), Some(0..=MAX_CLICK_MS)) {
            return self.reject("StaleClick");
        }
        if held == self.capture.held() {
            return Ok(None); // Duplicates cannot refresh the press time.
        }
        if self.capture.held() {
            self.pressed_ms = now_ms;
            self.generation = generation;
            return Ok(None);
        }
        match self.capture.completed() {
            1 => Ok(Some(Action::Lower)),
            2 => Ok(Some(Action::Restore)),
            _ => self.reject("ButtonSequence"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AudioResult {
    pub levels: [Option<u8>; 3],
    pub displayed: usize,
}

impl AudioResult {
    fn passed(&self) -> bool {
        let [Some(start @ 1..=100), Some(lower), Some(restored)] = self.levels else {
            return false;
        };
        self.displayed == 2 && lower == volume(start, Direction::Down) && restored == start
    }
}

#[derive(Debug)]
pub struct Summary {
    pub desk: desk_trial::Summary,
    pub audio: AudioResult,
}

impl Summary {
    pub fn expected_attempts(&self) -> usize {
        // No pause or reacquisition. Replace the single battery-only scan.
        match self.desk.expected_attempts() {
            0 => 0,
            count => count + MOUSE_REQUESTS - mx_probe::POWER_REQUESTS,
        }
    }

    pub fn passed(&self) -> bool {
        self.desk.passed() && self.audio.passed()
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.desk)?;
        let [start, lower, restored] = self
            .audio
            .levels
            .map(|p| p.map_or_else(|| "?".into(), |v| v.to_string()));
        write!(
            f,
            "Volume readback: {start} -> {lower} -> {restored} | OSD={}/2 | mix={}",
            self.audio.displayed,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button(cid: u8) -> [u8; 20] {
        let mut packet = [0; 20];
        packet[..6].copy_from_slice(&[0x11, 2, 9, 0, 0, cid]);
        packet
    }

    fn buttons() -> Buttons {
        Buttons::new(2, 9, 8, 16)
    }

    #[test]
    fn one_action_per_release_despite_duplicates_background_and_extra_clicks() {
        let mut b = buttons();
        let mut wheel = button(0x53);
        wheel[2] = 16;
        let mut battery = button(0);
        battery[2] = 8;
        battery[4..8].copy_from_slice(&[95, 8, 1, 1]);
        let mut aux = button(0);
        aux[3] = 0x10;
        for packet in [wheel, battery, aux, button(0)] {
            assert_eq!(b.observe(&packet, 0, None), Ok(None));
        }
        for (cid, at, action) in [(0x53, 100, Action::Lower), (0x56, 3000, Action::Restore)] {
            assert_eq!(b.observe(&button(cid), at, Some(1)), Ok(None));
            for packet in [button(cid), wheel, battery, aux] {
                assert_eq!(b.observe(&packet, at + 100, Some(1)), Ok(None));
            }
            assert_eq!(
                b.observe(&button(0), at + MAX_CLICK_MS, Some(1)),
                Ok(Some(action))
            );
            assert_eq!(b.observe(&button(0), at + MAX_CLICK_MS, Some(1)), Ok(None));
        }
        for cid in [0x53, 0, 0x56, 0] {
            assert_eq!(b.observe(&button(cid), 5000, Some(1)), Ok(None));
        }
    }

    #[test]
    fn disarmed_or_stale_click_is_terminal() {
        for (press, release, at) in [
            (None, Some(1), 110),
            (Some(1), None, 110),
            (Some(1), Some(2), 110),
            (Some(1), Some(1), 99),
            (Some(1), Some(1), 1601),
        ] {
            let mut b = buttons();
            assert_eq!(
                b.observe(&button(0x53), 100, press).is_ok(),
                press.is_some()
            );
            if at > 1000 {
                assert_eq!(b.observe(&button(0x53), 1000, Some(1)), Ok(None));
            }
            assert!(b.observe(&button(0), at, release).is_err());
            assert!(b.observe(&button(0x53), 2000, Some(1)).is_err());
            assert!(b.observe(&button(0), 2100, Some(1)).is_err());
        }
    }

    #[test]
    fn unexpected_button_order_or_report_cannot_authorize_a_release() {
        let mut overlap = button(0x53);
        overlap[7] = 0x56;
        let mut other_slot = button(0);
        other_slot[1] = 1;
        let mut reply = button(0);
        reply[3] = 8;
        for bad in [button(0x56), button(0xc3), overlap, other_slot, reply] {
            let mut b = buttons();
            assert!(b.observe(&bad, 0, Some(1)).is_err());
            assert!(b.observe(&button(0), 20, Some(1)).is_err());
        }
        let mut b = buttons();
        assert_eq!(b.observe(&button(0x53), 0, Some(1)), Ok(None));
        assert!(b.observe(&button(0x56), 10, Some(1)).is_err());
        assert!(b.observe(&button(0), 20, Some(1)).is_err());
    }

    #[test]
    fn match_requires_both_displays_exact_readbacks_and_a_valid_desk() {
        assert_eq!(MOUSE_REQUESTS - mx_probe::POWER_REQUESTS, 14);
        for start in 1..=100 {
            let mut audio = AudioResult {
                levels: [
                    Some(start),
                    Some(volume(start, Direction::Down)),
                    Some(start),
                ],
                displayed: 2,
            };
            assert!(audio.passed());
            audio.displayed = 1;
            assert!(!audio.passed());
            audio.displayed = 2;
            audio.levels[2] = None;
            assert!(!audio.passed());
        }
        for levels in [[0, 0, 0], [11, 9, 11], [11, 10, 12], [101, 98, 101]] {
            assert!(
                !AudioResult {
                    levels: levels.map(Some),
                    displayed: 2
                }
                .passed()
            );
        }
        let summary = Summary {
            desk: desk_trial::Summary::default(),
            audio: AudioResult {
                levels: [11, 10, 11].map(Some),
                displayed: 2,
            },
        };
        assert!(!summary.passed());
        assert_eq!(summary.expected_attempts(), 0);
        assert!(
            summary
                .to_string()
                .contains("11 -> 10 -> 11 | OSD=2/2 | mix=CHECK")
        );
    }
}

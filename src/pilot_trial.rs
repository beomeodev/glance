//! Report a temporary brightness change separately from optional mouse actions,
//! the device lifecycle and the resource samples.
pub(crate) mod access;
pub(crate) mod record;

use crate::{
    desk_trial, mx_probe,
    mx_reports::{Reports, Route},
    pilot_metrics,
};
use std::fmt;

pub(crate) const SECONDS: u64 = 120;
const MAX_CLICK_MS: u64 = 1_500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Down,
    Up,
    Desktop,
}

struct Press {
    at: u64,
    action: Action,
    generation: Option<u64>,
    foreground: usize,
}

pub(crate) struct Buttons {
    routes: Reports,
    held: Option<Press>,
}

impl Buttons {
    pub(crate) fn new(routes: Reports) -> Self {
        Self { routes, held: None }
    }

    // An empty CID set is the release. A press across an unarmed interval
    // (including mode readback) cannot create a new click on re-arm.
    pub(crate) fn observe(
        &mut self,
        bytes: &[u8; 20],
        now: u64,
        generation: Option<u64>,
        foreground: impl FnOnce() -> usize,
    ) -> Result<Option<Action>, &'static str> {
        match self.routes.route(bytes) {
            Route::Background | Route::Wheel { .. } => return Ok(None),
            Route::Stop => return Err("UnexpectedReport"),
            Route::Button => {}
        }
        if bytes[6..12] != [0; 6] {
            return Err("OverlappingButtons");
        }
        let action = match u16::from_be_bytes([bytes[4], bytes[5]]) {
            0 => {
                let Some(p) = self.held.take() else {
                    return Ok(None);
                };
                if generation.is_none()
                    || generation != p.generation
                    || !matches!(now.checked_sub(p.at), Some(0..=MAX_CLICK_MS))
                    || (p.action == Action::Desktop
                        && (p.foreground == 0 || p.foreground != foreground()))
                {
                    return Ok(None);
                }
                return Ok(Some(p.action));
            }
            0x53 => Action::Down,
            0x56 => Action::Up,
            0xc3 => Action::Desktop,
            _ => return Err("UnknownButton"),
        };
        if let Some(previous) = &self.held {
            return if previous.action == action {
                Ok(None)
            } else {
                Err("MissingRelease")
            };
        }
        self.held = Some(Press {
            at: now,
            action,
            generation,
            foreground: if action == Action::Desktop {
                foreground()
            } else {
                0
            },
        });
        Ok(None)
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Actions {
    pub(crate) volume: [usize; 2],
    // Accepted requests only. Screen transitions remain unverified.
    pub(crate) taskbar: usize,
    // Subset of taskbar invocations issued from the Explorer desktop.
    pub(crate) from_desktop: usize,
    // Requests skipped before Invoke, by age or another guard.
    pub(crate) expired: usize,
    pub(crate) blocked: usize,
}

impl Actions {
    pub(crate) fn merge(&mut self, other: Self) {
        self.volume[0] += other.volume[0];
        self.volume[1] += other.volume[1];
        self.taskbar += other.taskbar;
        self.from_desktop += other.from_desktop;
        self.expired += other.expired;
        self.blocked += other.blocked;
    }
}

pub struct Summary {
    // Earlier recorded pilots had no brightness editor.
    pub(crate) require_brightness: bool,
    pub(crate) desk: desk_trial::Summary,
    pub(crate) actions: Actions,
    pub(crate) setup_notices: usize,
    pub(crate) resources: pilot_metrics::Summary,
    pub(crate) win_down_at_end: bool,
}

impl Summary {
    pub fn expected_attempts(&self) -> usize {
        // Replace each battery-only scan counted by the dashboard with a
        // complete MX transaction. Preserve the actual K100 checks and frames.
        let extra = mx_probe::temporary::SUCCESS_ATTEMPTS - (6 + mx_probe::POWER_REQUESTS);
        self.desk.expected_attempts() + self.desk.sessions() * extra
    }

    fn brightness_verified(&self) -> bool {
        let edit = self.desk.brightness();
        edit.applied > 0
            && edit.requests == edit.applied + edit.unchanged
            && edit.opened == edit.requests + edit.cancelled
    }

    pub fn passed(&self) -> bool {
        // Only a verified MX return can build Summary.
        self.desk.passed()
            && !self.win_down_at_end
            && (!self.require_brightness || self.brightness_verified())
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.desk)?;
        writeln!(f, "MX setup | skipped notices={}", self.setup_notices)?;
        writeln!(
            f,
            "Win key down detected | start=false end={}{}",
            self.win_down_at_end,
            if self.win_down_at_end { " | CHECK" } else { "" }
        )?;
        let Actions {
            volume: [down, up],
            taskbar,
            from_desktop,
            expired,
            blocked,
        } = self.actions;
        writeln!(
            f,
            "Optional actions | volume down={down} up={up} Taskbar.Invoke={taskbar} \
             fromDesktop={from_desktop} expired={expired} blocked={blocked} | wheel=Native (no injection)"
        )?;
        if self.require_brightness {
            let edit = self.desk.brightness();
            writeln!(
                f,
                "Temporary brightness | opened={} requests={} changedACKs={} unchanged={} cancelled={} | result={}",
                edit.opened,
                edit.requests,
                edit.applied,
                edit.unchanged,
                edit.cancelled,
                if self.brightness_verified() {
                    "MATCH"
                } else {
                    "CHECK"
                }
            )?;
        }
        writeln!(f, "{}", self.resources)?;
        // No summary is constructed if either device failed to return.
        // A pause can be the final action, with no subsequent session.
        let sessions = self.desk.sessions();
        write!(
            f,
            "Pilot | sessions={sessions} pausesVerified={} resumes={} MX returns verified={sessions}",
            self.desk.pauses(),
            sessions.saturating_sub(1),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn buttons() -> Buttons {
        Buttons::new(Reports::new(2, 9, Some(8), Some(16)))
    }
    fn button(cid: u8) -> [u8; 20] {
        let mut packet = [0; 20];
        packet[..6].copy_from_slice(&[0x11, 2, 9, 0, 0, cid]);
        packet
    }

    #[test]
    fn resumed_actions_accumulate_accepted_and_skipped_requests_separately() {
        let mut total = Actions::default();
        total.merge(Actions {
            volume: [1, 0],
            taskbar: 1,
            from_desktop: 0,
            expired: 2,
            blocked: 0,
        });
        total.merge(Actions::default());
        total.merge(Actions {
            volume: [2, 4],
            taskbar: 3,
            from_desktop: 2,
            expired: 1,
            blocked: 1,
        });
        assert_eq!(total.volume, [3, 4]);
        assert_eq!((total.taskbar, total.from_desktop), (4, 2));
        assert_eq!((total.expired, total.blocked), (3, 1));
    }

    #[test]
    fn optional_clicks_in_any_order_include_idle_and_duplicate_notifications() {
        let mut b = buttons();
        for (i, (cid, action)) in [
            (0xc3, Action::Desktop),
            (0x56, Action::Up),
            (0x56, Action::Up),
            (0x53, Action::Down),
        ]
        .into_iter()
        .enumerate()
        {
            let t = i as u64 * 100;
            let mut observe =
                |cid, time| b.observe(&button(cid), t + time, Some(1), || 11).unwrap();
            assert_eq!(observe(0, 0), None);
            assert_eq!(observe(cid, 10), None);
            assert_eq!(observe(cid, 20), None);
            assert_eq!(observe(0, 30), Some(action));
            assert_eq!(observe(0, 31), None);
        }
    }

    #[test]
    fn resume_never_releases_a_button_pressed_in_the_previous_session() {
        for cid in [0x53, 0x56, 0xc3] {
            let mut previous = buttons();
            assert_eq!(previous.observe(&button(cid), 0, Some(1), || 11), Ok(None));
            // Independent readers may both start with local generation 1.
            let mut resumed = buttons();
            assert_eq!(resumed.observe(&button(0), 20, Some(1), || 11), Ok(None));
            assert_eq!(previous.observe(&button(0), 21, None, || 11), Ok(None));
            assert_eq!(resumed.observe(&button(cid), 40, Some(1), || 11), Ok(None));
            assert!(
                resumed
                    .observe(&button(0), 60, Some(1), || 11)
                    .unwrap()
                    .is_some()
            );
        }
    }

    #[test]
    fn no_late_click_or_desktop_after_interruption_or_focus_change() {
        for (start, end, at, first, last) in [
            (None, Some(1), 25, 88, 88),
            (Some(1), None, 25, 88, 88),
            (Some(1), Some(3), 25, 88, 88),
            (Some(1), Some(1), 1501, 88, 88),
            (Some(1), Some(1), 20, 88, 99),
            (Some(1), Some(1), 20, 0, 0),
        ] {
            let mut b = buttons();
            assert_eq!(b.observe(&button(0xc3), 0, start, || first), Ok(None));
            assert_eq!(b.observe(&button(0), at, end, || last), Ok(None));
        }
    }

    #[test]
    fn invalid_reports_stop_and_wheel_never_triggers_an_action() {
        for (i, v) in [
            (0, 0x10),
            (1, 3),
            (2, 7),
            (3, 0x21),
            (4, 1),
            (5, 0x50),
            (6, 1),
            (11, 1),
        ] {
            let mut p = button(0x56);
            p[i] = v;
            assert!(buttons().observe(&p, 1, Some(1), || 0).is_err());
        }
        let mut b = buttons();
        let mut wheel = button(0);
        wheel[2] = 16;
        assert_eq!(b.observe(&wheel, 0, Some(1), || 0), Ok(None));
        assert_eq!(b.observe(&button(0x53), 2, Some(1), || 0), Ok(None));
        assert!(b.observe(&button(0x56), 3, Some(1), || 0).is_err());
    }
}

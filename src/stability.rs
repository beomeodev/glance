//! Automatic returns exercise the real device owners. They are distinct from
//! unplugging a device or suspending Windows, neither of which we initiate.
use crate::{pilot_metrics::StabilitySummary, pilot_trial, settings_cycle::Sample, startup_check};
use std::{
    fmt,
    time::{Duration, Instant},
};

pub(crate) const CYCLES: usize = 10;
pub(crate) const LIMIT_SECS: u64 = 18 * 60;
const ACTIVE: Duration = Duration::from_millis(3500);
const REST: Duration = Duration::from_millis(1500);
// Leave room for the last sample to complete before stopping the owners.
const STEADY: Duration = Duration::from_secs(120 + 600 + 4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Pause,
    Resume,
    Finish,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Schedule {
    returned: usize,
    waiting_release: bool,
    due: Option<(Instant, Step)>,
    finished: bool,
}

impl Schedule {
    // Only a confirmed frame starts a hold. Only a verified return of both
    // devices starts a rest. Never catch up missed steps after a long stall.
    pub(crate) fn acknowledge(&mut self, active: bool, now: Instant) -> Result<(), ()> {
        if self.due.is_some() || self.finished || active == self.waiting_release {
            return Err(());
        }
        self.due = Some(if !active {
            self.waiting_release = false;
            self.returned += 1;
            (now + REST, Step::Resume)
        } else if self.returned == CYCLES {
            (now + STEADY, Step::Finish)
        } else {
            (now + ACTIVE, Step::Pause)
        });
        Ok(())
    }

    pub(crate) fn timing(&self) -> Option<(Instant, Step)> {
        self.due
    }

    pub(crate) fn advance(&mut self, now: Instant) -> Option<Step> {
        let (due, step) = self.due?;
        if now < due {
            return None;
        }
        self.due = None;
        match step {
            Step::Pause => self.waiting_release = true,
            Step::Resume => {}
            Step::Finish => self.finished = true,
        }
        Some(step)
    }

    pub(crate) fn finished(&self) -> bool {
        self.finished
    }

    pub(crate) fn returned(&self) -> usize {
        self.returned
    }
}

pub struct Report {
    pub(crate) pilot: pilot_trial::Summary,
    pub(crate) startup: Result<(), startup_check::Error>,
    pub(crate) measurements: StabilitySummary,
    pub(crate) releases: Vec<Sample>,
    pub(crate) automatic_end: bool,
}

impl Report {
    pub fn expected_attempts(&self) -> usize {
        self.pilot.expected_attempts()
    }

    fn cycles_complete(&self) -> bool {
        self.pilot.desk.pauses() == CYCLES
            && self.pilot.desk.sessions() == CYCLES + 1
            && self.releases.len() == CYCLES
    }

    pub fn passed(&self) -> bool {
        self.pilot.passed()
            && self.automatic_end
            && self.startup.is_ok()
            && self.cycles_complete()
            && self.measurements.complete()
            && self.pilot.actions.taskbar == 0
            && self.pilot.actions.volume == [0; 2]
    }

    pub fn text(&self, attempts: usize) -> String {
        let expected = self.expected_attempts();
        let code = if attempts != expected {
            1
        } else if self.passed() {
            0
        } else {
            3
        };
        format!(
            "{self}\nExpected HID write attempts={expected}\nGlance HID write attempts={attempts}\nExitCode={code}"
        )
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.startup {
            Ok(()) => writeln!(
                f,
                "Startup | isolated write/read/remove/rollback=MATCH | duplicate blocked=true | login untested"
            )?,
            Err(reason) => writeln!(
                f,
                "Startup | {reason:?} | duplicate blocked=true | login untested"
            )?,
        }
        let sessions = self.pilot.desk.sessions();
        writeln!(f, "{}", self.pilot)?;
        writeln!(
            f,
            "Reacquired | verified={}/{CYCLES} | verified releases={sessions} | USB unplug and OS sleep untested",
            sessions.saturating_sub(1)
        )?;
        for (i, sample) in self.releases.iter().enumerate() {
            writeln!(f, "After return {} | {sample}", i + 1)?;
        }
        writeln!(f, "{}", self.measurements)?;
        write!(
            f,
            "Batch | automaticEnd={} result={}",
            self.automatic_end,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_new_acquisitions_then_one_unbroken_measurement() {
        let mut s = Schedule::default();
        let start = Instant::now();
        let mut now = start;
        assert!(s.acknowledge(false, now).is_err());
        for i in 1..=CYCLES {
            s.acknowledge(true, now).unwrap();
            assert!(s.acknowledge(true, now).is_err());
            assert_eq!(s.timing(), Some((now + ACTIVE, Step::Pause)));
            assert_eq!(s.advance(now + ACTIVE - Duration::from_millis(1)), None);
            now += ACTIVE;
            assert_eq!(s.advance(now), Some(Step::Pause));
            assert!(s.acknowledge(true, now).is_err());
            now += Duration::from_secs(2);
            assert_eq!(s.advance(now), None);
            assert_eq!(s.returned(), i - 1);
            s.acknowledge(false, now).unwrap();
            assert_eq!(s.returned(), i);
            assert!(!s.finished());
            assert!(s.acknowledge(true, now).is_err());
            now += REST;
            assert_eq!(s.advance(now), Some(Step::Resume));
            assert!(s.acknowledge(false, now).is_err());
            now += Duration::from_secs(4);
        }
        s.acknowledge(true, now).unwrap();
        assert_eq!(s.timing(), Some((now + STEADY, Step::Finish)));
        assert_eq!(s.advance(now + Duration::from_secs(720)), None);
        assert!(!s.finished());
        assert_eq!(s.advance(now + STEADY), Some(Step::Finish));
        assert!(s.finished());
        assert_eq!(s.advance(now + STEADY), None);
        assert!(s.acknowledge(true, now).is_err());
        assert!(now + STEADY < start + Duration::from_secs(LIMIT_SECS));
    }
}

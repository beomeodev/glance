//! One read-only cable or power cycle. Only compare completed, separately opened
//! snapshots. A percentage, a power byte or an unchanged setting in isolation
//! cannot establish that a mouse is charging.
use crate::mx_probe::BatchSample;
use std::fmt;

const CABLE_STEPS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Cable,
    PowerCycle,
}

impl Kind {
    fn steps(self) -> usize {
        match self {
            Self::Cable => CABLE_STEPS,
            Self::PowerCycle => 2,
        }
    }
}

pub(crate) struct Batch {
    kind: Kind,
    samples: Vec<BatchSample>,
}

impl Batch {
    /// Ask once per physical state. Keep the successful prefix for diagnostics
    /// on cancel, incompatible metadata, a changed pairing or a transport error.
    pub(crate) fn collect<E>(
        kind: Kind,
        mut read: impl FnMut(usize, Option<u8>) -> Result<Option<(u8, BatchSample)>, E>,
    ) -> (Self, Result<(), E>) {
        let mut batch = Self {
            kind,
            samples: Vec::with_capacity(kind.steps()),
        };
        let mut expected_slot = None;
        for step in 1..=kind.steps() {
            match read(step, expected_slot) {
                Ok(Some((slot, sample))) if expected_slot.is_none_or(|s| s == slot) => {
                    expected_slot = Some(slot);
                    batch.samples.push(sample);
                }
                Ok(_) => break,
                Err(error) => return (batch, Err(error)),
            }
        }
        (batch, Ok(()))
    }

    fn status(&self) -> &'static str {
        let [before, cable, after] = self.samples.as_slice() else {
            return "INCOMPLETE";
        };
        match [before.status, cable.status, after.status] {
            [0, 1, 0] => "Charging",
            [0, 3, 0] => "Full",
            // Do not attribute an unverified intermediate code to fast,
            // slow or nearly complete charging on this firmware.
            _ => "CHECK",
        }
    }

    fn same_buttons(&self) -> bool {
        self.samples
            .windows(2)
            .all(|s| s[0].buttons == s[1].buttons)
    }

    fn same_wheel(&self) -> bool {
        self.samples.windows(2).all(|s| s[0].wheel == s[1].wheel)
    }

    pub(crate) fn passed(&self) -> bool {
        if self.samples.len() != self.kind.steps() || !self.same_buttons() || !self.same_wheel() {
            return false;
        }
        match self.kind {
            Kind::Cable => {
                matches!(self.status(), "Charging" | "Full")
                    && self.samples.iter().all(|s| s.percent.is_some())
                    && self
                        .samples
                        .iter()
                        .map(|s| s.external)
                        .eq([Some(0), Some(1), Some(0)])
            }
            // Two identical unconfigured snapshots cannot demonstrate
            // retention of the profile used by the input trials.
            Kind::PowerCycle => self
                .samples
                .iter()
                .all(|s| s.status == 0 && s.external == Some(0) && s.observed_settings()),
        }
    }

    fn comparison(&self, same: bool) -> &'static str {
        if !same {
            "CHANGED"
        } else if self.samples.len() == self.kind.steps() {
            "SAME"
        } else {
            "INCOMPLETE"
        }
    }

    fn power_report(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "MX cycle {}/2 | buttons={} wheel={} | switch=manual | result={}",
            self.samples.len(),
            self.comparison(self.same_buttons()),
            self.comparison(self.same_wheel()),
            if self.passed() { "MATCH" } else { "CHECK" }
        )?;
        for (stage, s) in ["Before", "After"].into_iter().zip(&self.samples) {
            write!(f, "\n{stage} | reporting/mapping")?;
            for (name, (_, flags, mapped)) in
                ["Back", "Forward", "Thumb"].into_iter().zip(s.buttons)
            {
                write!(f, " {name}={flags:04X}/{mapped:04X}")?;
            }
            let w = s.wheel;
            write!(
                f,
                " | wheel={:?} resolution={}/{} positiveRight={} inverted={}",
                w.mode, w.native, w.diverted, w.positive_right, w.inverted
            )?;
            write!(
                f,
                " | code={} external={} observedSettings={}",
                s.status,
                s.external.map_or_else(|| "?".into(), |v| v.to_string()),
                s.observed_settings()
            )?;
        }
        Ok(())
    }
}

impl fmt::Display for Batch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.kind == Kind::PowerCycle {
            return self.power_report(f);
        }
        let n = self.samples.len();
        write!(
            f,
            "MX batch {n}/{CABLE_STEPS} | status={} | ",
            self.status()
        )?;
        let field = |f: &mut fmt::Formatter<'_>, key, get: fn(&BatchSample) -> Option<u8>| {
            write!(f, "{key}=")?;
            for (i, sample) in self.samples.iter().enumerate() {
                if i > 0 {
                    write!(f, "/")?;
                }
                match get(sample) {
                    Some(value) => write!(f, "{value}")?,
                    None => write!(f, "?")?,
                }
            }
            write!(f, " | ")
        };
        if n > 0 {
            field(f, "percent", |s| s.percent)?;
            field(f, "code", |s| Some(s.status))?;
            field(f, "external", |s| s.external)?;
            field(f, "level", |s| Some(s.level_mask))?;
        }
        write!(
            f,
            "reopened={}/2 | buttons={} wheel={} | result={}",
            n.saturating_sub(1),
            self.comparison(self.same_buttons()),
            self.comparison(self.same_wheel()),
            if self.passed() { "MATCH" } else { "CHECK" }
        )?;
        for (index, sample) in self.samples.iter().enumerate() {
            if index > 0 && sample.buttons != self.samples[index - 1].buttons {
                writeln!(f)?;
                write!(f, "Changed at step {} | reporting/mapping", index + 1)?;
                for (_, reporting, mapped) in sample.buttons {
                    write!(f, " {reporting:04X}/{mapped:04X}")?;
                }
            }
            if index > 0 && sample.wheel != self.samples[index - 1].wheel {
                write!(f, "\nChanged at step {} | {:?}", index + 1, sample.wheel)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

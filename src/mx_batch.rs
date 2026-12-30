//! One read-only cable cycle. Only compare completed, separately opened
//! snapshots. A percentage, a power byte or an unchanged setting in isolation
//! cannot establish that a mouse is charging.
use crate::mx_probe::BatchSample;
use std::fmt;

const STEPS: usize = 3;

#[derive(Default)]
pub(crate) struct Batch {
    samples: Vec<BatchSample>,
}

impl Batch {
    /// Ask once per physical state. Keep the successful prefix for diagnostics
    /// on cancel, incompatible metadata, a changed pairing or a transport error.
    pub(crate) fn collect<E>(
        mut read: impl FnMut(usize, Option<u8>) -> Result<Option<(u8, BatchSample)>, E>,
    ) -> (Self, Result<(), E>) {
        let mut batch = Self::default();
        let mut expected_slot = None;
        for step in 1..=STEPS {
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
        self.samples.len() == STEPS
            && matches!(self.status(), "Charging" | "Full")
            && self.samples.iter().all(|s| s.percent.is_some())
            && self
                .samples
                .iter()
                .map(|s| s.external)
                .eq([Some(0), Some(1), Some(0)])
            && self.same_buttons()
            && self.same_wheel()
    }
}

impl fmt::Display for Batch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.samples.len();
        write!(f, "MX batch {n}/{STEPS} | status={} | ", self.status())?;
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
        let comparison = |same| match (same, n) {
            (false, _) => "CHANGED",
            (true, STEPS) => "SAME",
            _ => "INCOMPLETE",
        };
        write!(
            f,
            "reopened={}/2 | buttons={} wheel={} | result={}",
            n.saturating_sub(1),
            comparison(self.same_buttons()),
            comparison(self.same_wheel()),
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

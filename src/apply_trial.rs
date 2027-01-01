//! Show the saved preview palette on the K100 for a single bounded window.
//! The preview clock advances independently of the real keyboard clock.
//! No settings I/O or performance queries occur in Software mode.
use crate::{
    config::Lights,
    light_trial::{Display, HoldGuide},
    lights::{Dashboard, Focus, Key, Language, Locks, OFF},
    rgb,
    status_trial::{self, Step},
};
use std::fmt;

pub const WINDOW_MS: u64 = status_trial::WINDOW_MS;
pub(crate) const DIM: u64 = 4_000;
pub(crate) const DARK: u64 = 7_000;
pub(crate) const WAKE: u64 = 9_000;
pub(crate) const ENGLISH: u64 = 12_000;

pub(crate) struct Preview {
    steps: Vec<Step>,
    idle: bool,
}

impl Preview {
    /// Construct every packet before opening the command handle. The same
    /// Dashboard renderer drives the native editor swatches.
    pub(crate) fn prepare(lights: Lights, gauges: [Option<f64>; 3], locks: Locks) -> Option<Self> {
        let mut dashboard = Dashboard::default();
        dashboard.locks = locks;
        dashboard.metrics(gauges);
        let generation = dashboard.focus_changed();
        dashboard.ime(
            generation,
            0,
            Focus {
                language: Language::Korean,
                overwrite: None,
            },
        );
        let korean = dashboard.frame(&lights, 0);
        let dim_at = lights.dim_after_seconds * 1000;
        let off_at = lights.off_after_seconds * 1000;
        let dim = dashboard.frame(&lights, dim_at);
        let dark = dashboard.frame(&lights, off_at);
        let wake_at = off_at + 1;
        dashboard.activity(wake_at);
        let wake = dashboard.frame(&lights, wake_at);
        dashboard.ime(
            generation,
            wake_at + 1,
            Focus {
                language: Language::English,
                overwrite: None,
            },
        );
        let english = dashboard.frame(&lights, wake_at + 1);

        let a = korean.color(Key::Character('A'));
        let b = english.color(Key::Character('A'));
        if a == OFF || b == OFF || a == b {
            return None;
        }

        let mut steps: Vec<Step> = Vec::with_capacity(5);
        for (at, frame) in [
            (0, korean),
            (DIM, dim),
            (DARK, dark),
            (WAKE, wake),
            (ENGLISH, english),
        ] {
            let packet = rgb::preview_frame(&frame);
            if steps.last().is_none_or(|(_, last)| last != &packet) {
                steps.push((at, packet));
            }
        }
        Some(Self {
            steps,
            idle: lights.idle_enabled,
        })
    }
}

pub struct Summary {
    idle: bool,
    planned: usize,
    sent: usize,
    stopped: bool,
    pub already_hardware: bool,
}

impl Summary {
    pub fn expected_attempts(&self) -> usize {
        status_trial::keyboard_attempts(self.sent, self.already_hardware)
    }

    pub fn passed(&self) -> bool {
        !self.stopped && !self.already_hardware && self.sent == self.planned
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Saved preview | idle={} | frame ACKs={}/{} stopped={} | result={}",
            if self.idle { "simulated" } else { "disabled" },
            self.sent,
            self.planned,
            self.stopped,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

pub(crate) fn run<T: Display>(
    io: &mut T,
    guide: &impl HoldGuide,
    preview: &Preview,
) -> Result<Summary, status_trial::Error<T::Error>> {
    let mut summary = Summary {
        idle: preview.idle,
        planned: preview.steps.len(),
        sent: 0,
        stopped: false,
        already_hardware: false,
    };
    summary.already_hardware = status_trial::with_display(io, guide, &mut summary, |io, state| {
        status_trial::display(
            io,
            guide,
            &mut state.sent,
            &mut state.stopped,
            &preview.steps,
        )
    })?;
    Ok(summary)
}

#[cfg(test)]
mod tests;

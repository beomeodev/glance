//! Keep the normalized endpoint level distinct from its displayed percentage.
use crate::input::{Direction, volume};
use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    MuteChanged,
    InvalidScalar,
    VolumeChanged,
    AboveInitial,
    ReadbackMismatch,
}

fn percent(scalar: f32) -> Result<u8, Error> {
    if !(0.0..=1.0).contains(&scalar) {
        return Err(Error::InvalidScalar);
    }
    Ok((scalar * 100.0).round() as u8)
}

pub(crate) struct Levels {
    pub(crate) initial: f32,
    expected: Cell<f32>,
    muted: bool,
}

impl Levels {
    pub(crate) fn start(initial: f32, muted: bool) -> Result<Self, Error> {
        percent(initial)?;
        Ok(Self {
            initial,
            expected: Cell::new(initial),
            muted,
        })
    }

    pub(crate) fn muted(&self) -> bool {
        self.muted
    }

    pub(crate) fn expected(&self) -> f32 {
        self.expected.get()
    }

    pub(crate) fn verify(&self, scalar: f32, muted: bool) -> Result<u8, Error> {
        if muted != self.muted {
            return Err(Error::MuteChanged);
        }
        let value = percent(scalar)?;
        // Detect outside edits even within the same displayed percentage.
        if scalar != self.expected() {
            return Err(Error::VolumeChanged);
        }
        Ok(value)
    }

    /// One side click in the tray pilot steps from a fresh device reading.
    /// At 0% or 100%, keep the true scalar even if the rounded value is exact.
    /// The guided diagnostic still uses target() with its original ceiling.
    pub(crate) fn click_target(&self, direction: Direction) -> Result<f32, Error> {
        let current = self.verify(self.initial, self.muted())?;
        let next = volume(current, direction);
        Ok(if next == current {
            self.initial
        } else {
            f32::from(next) / 100.0
        })
    }

    pub(crate) fn target(&self, value: u8) -> Result<f32, Error> {
        match value.cmp(&percent(self.initial)?) {
            std::cmp::Ordering::Greater => Err(Error::AboveInitial),
            std::cmp::Ordering::Equal => Ok(self.initial),
            std::cmp::Ordering::Less => Ok(f32::from(value) / 100.0),
        }
    }

    pub(crate) fn accept(&self, target: f32, scalar: f32, muted: bool) -> Result<u8, Error> {
        if muted != self.muted {
            return Err(Error::MuteChanged);
        }
        let value = percent(scalar)?;
        // Allow float round-off in Core Audio's scalar/dB conversion. Never
        // claim a different hardware step or concurrent edit as our write.
        if (scalar - target).abs() > 4.0 * f32::EPSILON || value != percent(target)? {
            return Err(Error::ReadbackMismatch);
        }
        self.expected.set(scalar);
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_range_includes_both_endpoints_and_rejects_nan() {
        for value in 0..=100 {
            assert_eq!(percent(f32::from(value) / 100.0), Ok(value));
        }
        for value in [-0.01, 1.01, f32::NAN, f32::INFINITY] {
            assert_eq!(percent(value), Err(Error::InvalidScalar));
        }
    }

    #[test]
    fn restoring_uses_the_original_scalar_and_never_rounds_up() {
        let initial = 0.697;
        let trial = Levels::start(initial, true).unwrap();
        assert!(trial.muted());
        assert_eq!(trial.verify(initial, true), Ok(70));
        assert_eq!(trial.target(68), Ok(0.68));
        assert_eq!(trial.accept(0.68, 0.68, true), Ok(68));
        assert_eq!(trial.target(70), Ok(initial));
        assert_eq!(trial.accept(initial, initial, true), Ok(70));
        assert_eq!(trial.target(71), Err(Error::AboveInitial));
        assert_eq!(trial.target(255), Err(Error::AboveInitial));
    }

    #[test]
    fn external_edit_or_changed_mute_blocks_restoration() {
        let trial = Levels::start(0.7, false).unwrap();
        let observed = 0.68 + f32::EPSILON;
        assert_eq!(trial.accept(0.68, observed, false), Ok(68));
        assert_eq!(trial.verify(observed, false), Ok(68));
        assert_eq!(trial.verify(0.681, false), Err(Error::VolumeChanged));
        assert_eq!(trial.verify(observed, true), Err(Error::MuteChanged));
    }

    #[test]
    fn an_unexpected_readback_does_not_authorize_another_write() {
        let trial = Levels::start(0.7, false).unwrap();
        assert_eq!(trial.accept(0.68, 0.68, true), Err(Error::MuteChanged));
        assert_eq!(
            trial.accept(0.68, 0.679, false),
            Err(Error::ReadbackMismatch)
        );
        assert_eq!(trial.verify(0.679, false), Err(Error::VolumeChanged));
    }

    #[test]
    fn pilot_steps_from_the_current_scalar_without_relaxing_trial_limits() {
        for muted in [true, false] {
            for (start, direction, expected) in [
                (0.003, Direction::Down, 0.003),
                (0.0, Direction::Up, 0.01),
                (0.1, Direction::Down, 0.09),
                (0.1, Direction::Up, 0.12),
                (0.467, Direction::Up, 0.49),
                (0.997, Direction::Up, 0.997),
            ] {
                let baseline = Levels::start(start, muted).unwrap();
                assert_eq!(baseline.click_target(direction), Ok(expected));
                assert_eq!(baseline.muted(), muted);
                assert_eq!(baseline.expected(), start);
            }
        }
        let original = Levels::start(0.45, false).unwrap();
        assert_eq!(original.target(47), Err(Error::AboveInitial));
    }
}

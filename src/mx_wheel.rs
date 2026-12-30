//! Local-only horizontal scroll. The reporting mode is observed once, never
//! changed. Keep native messages and HID++ rotation independent.
use crate::{
    mx_input::Native,
    mx_probe::{WheelInfo, WheelMode},
    mx_reports::{Reports, Route},
};
use std::fmt;

pub(crate) const SECONDS: u64 = 15;
const SETTLE_MS: u64 = 750;
pub(crate) const WHEEL_DELTA: i64 = 120;
const PIXELS_PER_DETENT: i64 = 48;
const LIMIT: i64 = 4096;
const MIN_TRAVEL: i32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) diverted: bool,
    pub(crate) left: bool,
    pub(crate) right: bool,
    pub(crate) offset: i32,
}

/// Fixed-point conversion. Keep fractional increments across packets so
/// a slow turn and the same movement in one report travel equally far.
#[derive(Default)]
pub(crate) struct Rotation {
    remainder: i64,
}

impl Rotation {
    pub(crate) fn units(&mut self, info: WheelInfo, rotation: i16) -> i64 {
        // Widen before negating. Use the reported positive direction once.
        // The device's inversion setting is diagnostic, not a second flip.
        let sign = if info.positive_right { 1 } else { -1 };
        let scale = i64::from(info.diverted);
        let numerator =
            self.remainder + sign * i64::from(rotation) * i64::from(info.native) * WHEEL_DELTA;
        self.remainder = numerator % scale;
        numerator / scale
    }
}

#[derive(Debug, Clone, Copy)]
enum End {
    Matched,
    Deadline,
    Interrupted,
    PointerOutside,
    UnexpectedReport,
    UnexpectedButton,
    MixedSources,
    InvalidResolution,
}

pub(crate) struct Trial {
    reports: Reports,
    info: WheelInfo,
    rotation: Rotation,
    // Number of validated nonzero rotations, by wire sign before normalization.
    negative: u32,
    positive: u32,
    zero: u32,
    inactive: u32,
    native: Native,
    // Store position in 1/120ths of a pixel to preserve small movements.
    position: i64,
    low: i32,
    high: i32,
    left: bool,
    right: bool,
    quiet_since: Option<u64>,
    end: Option<End>,
}

impl Trial {
    pub(crate) fn new(reports: Reports, info: WheelInfo) -> Self {
        Self {
            reports,
            info,
            rotation: Rotation::default(),
            negative: 0,
            positive: 0,
            zero: 0,
            inactive: 0,
            native: Native::default(),
            position: 0,
            low: 0,
            high: 0,
            left: false,
            right: false,
            quiet_since: None,
            end: (info.native == 0 || info.diverted == 0).then_some(End::InvalidResolution),
        }
    }

    pub(crate) fn view(&self) -> View {
        View {
            diverted: self.info.mode == WheelMode::Diverted,
            left: self.left,
            right: self.right,
            offset: (self.position / WHEEL_DELTA) as i32,
        }
    }

    pub(crate) fn passed(&self) -> bool {
        matches!(self.end, Some(End::Matched))
    }

    fn finish(&mut self, end: End) -> bool {
        self.end.get_or_insert(end);
        false
    }

    pub(crate) fn timeout(&mut self) {
        self.finish(End::Deadline);
    }

    fn scroll(&mut self, units: i64) {
        self.position = (self.position + units * PIXELS_PER_DETENT)
            .clamp(-LIMIT * WHEEL_DELTA, LIMIT * WHEEL_DELTA);
        self.quiet_since = None;
    }

    /// Count only travel that reached a rendered guide frame, not a pair
    /// of opposite deltas which cancelled before the next paint.
    pub(crate) fn displayed(&mut self, view: View) {
        self.left |= self.high - view.offset >= MIN_TRAVEL;
        self.right |= view.offset - self.low >= MIN_TRAVEL;
        self.low = self.low.min(view.offset);
        self.high = self.high.max(view.offset);
    }

    pub(crate) fn advance(
        &mut self,
        now_ms: u64,
        packet: Option<&[u8; 20]>,
        native: Native,
        inside: bool,
        current: bool,
    ) -> bool {
        if self.end.is_some() {
            return false;
        }
        if now_ms >= SECONDS * 1000 {
            return self.finish(End::Deadline);
        }
        let previous = std::mem::replace(&mut self.native, native);
        if native.stopped {
            return self.finish(End::Interrupted);
        }
        if native.navigation != 0 || native.clicks != [0; 3] {
            return self.finish(End::UnexpectedButton);
        }
        if native.horizontal != previous.horizontal {
            if !inside {
                return self.finish(End::PointerOutside);
            }
            if self.info.mode != WheelMode::Native {
                return self.finish(End::MixedSources);
            }
            self.scroll(native.horizontal_units - previous.horizontal_units);
        }
        if let Some(bytes) = packet {
            match self.reports.route(bytes) {
                Route::Stop => return self.finish(End::UnexpectedReport),
                Route::Button if bytes[4..12] != [0; 8] => {
                    return self.finish(End::UnexpectedButton);
                }
                Route::Button | Route::Background => {}
                Route::Wheel { rotation: 0, .. } => self.zero += 1,
                Route::Wheel { active: false, .. } => self.inactive += 1,
                Route::Wheel { rotation, .. } => {
                    if rotation < 0 {
                        self.negative += 1;
                    } else {
                        self.positive += 1;
                    }
                    if !inside {
                        return self.finish(End::PointerOutside);
                    }
                    if self.info.mode != WheelMode::Diverted {
                        return self.finish(End::MixedSources);
                    }
                    let units = self.rotation.units(self.info, rotation);
                    self.scroll(units);
                }
            }
        }
        if !self.left || !self.right || !current {
            self.quiet_since = None;
            return true;
        }
        let start = self.quiet_since.get_or_insert(now_ms);
        if now_ms.saturating_sub(*start) < SETTLE_MS {
            return true;
        }
        self.finish(End::Matched)
    }
}

impl fmt::Display for Trial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.reports)?;
        writeln!(
            f,
            "HID++ rotation: negative={} positive={} zero={} inactiveNonzero={}",
            self.negative, self.positive, self.zero, self.inactive
        )?;
        let [left, right] = self.native.horizontal;
        writeln!(f, "Windows horizontal: left={left} right={right}")?;
        let source = if self.info.mode == WheelMode::Diverted {
            "HID++"
        } else {
            "Windows"
        };
        write!(
            f,
            "Guide scroll: source={source} left={} right={} | ",
            self.left, self.right
        )?;
        match self.end {
            Some(End::Matched) => write!(f, "preview=MATCH"),
            Some(reason) => write!(f, "preview=CHECK stopped={reason:?}"),
            None => write!(f, "preview=CHECK incomplete"),
        }
    }
}

impl fmt::Debug for Trial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests;

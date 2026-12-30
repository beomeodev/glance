//! A short, passive comparison of two independent streams. Windows mouse
//! messages belong to the focused guide, not to a specific HID device.
use crate::{
    mx_reports::{Reports, Route},
    mx_signals::Capture,
};
use std::fmt;

pub(crate) const SECONDS: u64 = 30;
const SETTLE_MS: u64 = 750;

/// Only counters and flags leave the window procedure. Opposing wheel
/// messages count separately even if the net displacement is zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Native {
    pub(crate) horizontal: [u16; 2],
    pub(crate) horizontal_units: i64,
    pub(crate) vertical: [u16; 2],
    pub(crate) clicks: [u16; 3],
    pub(crate) navigation: u16,
    pub(crate) stopped: bool,
    held: [bool; 3],
}

impl Native {
    pub(crate) fn wheel(&mut self, horizontal: bool, delta: i16) {
        if delta == 0 {
            return;
        }
        let axis = if horizontal {
            self.horizontal_units = self.horizontal_units.saturating_add(i64::from(delta));
            &mut self.horizontal
        } else {
            &mut self.vertical
        };
        let count = &mut axis[usize::from(delta > 0)];
        *count = count.saturating_add(1);
    }

    pub(crate) fn button(&mut self, index: usize, down: bool) {
        if !down && self.held[index] {
            self.clicks[index] = self.clicks[index].saturating_add(1);
        }
        self.held[index] = down;
    }

    pub(crate) fn navigation(&mut self) {
        self.navigation = self.navigation.saturating_add(1);
    }

    pub(crate) fn ready(&self) -> bool {
        !self.horizontal.contains(&0)
            && !self.vertical.contains(&0)
            && !self.clicks.contains(&0)
            && !self.held.contains(&true)
    }
}

#[derive(Debug)]
enum End {
    Matched,
    Navigation,
    PointerOutside,
    Interrupted,
    Sequence,
    UnexpectedReport,
    Deadline,
}

pub(crate) struct Trial {
    reports: Reports,
    sides: Capture,
    native: Native,
    ready_since: Option<u64>,
    end: Option<End>,
}

impl Trial {
    pub(crate) fn new(reports: Reports) -> Self {
        let (slot, buttons) = reports.buttons();
        Self {
            reports,
            sides: Capture::side_pair(slot, buttons),
            native: Native::default(),
            ready_since: None,
            end: None,
        }
    }

    pub(crate) fn completed(&self) -> usize {
        self.sides.completed()
    }

    pub(crate) fn passed(&self) -> bool {
        matches!(self.end, Some(End::Matched))
    }

    fn finish(&mut self, reason: End) -> bool {
        self.end.get_or_insert(reason);
        false
    }

    pub(crate) fn timeout(&mut self) {
        self.finish(End::Deadline);
    }

    /// A quiet snapshot is required after all actions so delayed navigation
    /// messages cannot turn into a spurious instant pass on the final release.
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
        if self.native != native {
            self.ready_since = None;
            self.native = native;
        }
        if native.stopped {
            return self.finish(End::Interrupted);
        }
        if let Some(bytes) = packet {
            match self.reports.route(bytes) {
                Route::Background | Route::Wheel { .. } => {}
                Route::Stop => return self.finish(End::UnexpectedReport),
                Route::Button => {
                    let previous = self.sides.held();
                    if !self.sides.feed(bytes) {
                        return self.finish(End::Sequence);
                    }
                    if previous != self.sides.held() && !inside {
                        return self.finish(End::PointerOutside);
                    }
                }
            }
        }
        if !native.ready() || !self.sides.passed() || !current {
            self.ready_since = None;
            return true;
        }
        let since = self.ready_since.get_or_insert(now_ms);
        if now_ms.saturating_sub(*since) < SETTLE_MS {
            return true;
        }
        self.finish(if native.navigation == 0 {
            End::Matched
        } else {
            End::Navigation
        })
    }
}

impl fmt::Display for Trial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Native {
            horizontal: [left, right],
            vertical: [down, up],
            clicks: [l, r, m],
            navigation,
            ..
        } = self.native;
        writeln!(f, "{}\n{}", self.sides, self.reports)?;
        writeln!(
            f,
            "Guide wheels: left={left} right={right} up={up} down={down}"
        )?;
        writeln!(
            f,
            "Guide clicks: left={l} right={r} middle={m} | navigation messages={navigation}"
        )?;
        if self.passed() {
            write!(f, "Guide input=MATCH")
        } else if let Some(reason) = &self.end {
            write!(f, "Guide input=CHECK stopped={reason:?}")
        } else {
            write!(f, "Guide input=CHECK incomplete")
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

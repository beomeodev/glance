//! Bounded external wheel trial. At most one physical detent per direction
//! is forwarded. A send is not a pass: the local browser page must report
//! actual native travel in the same directions and a quiet interval.
use crate::{
    mx_probe::{WheelInfo, WheelMode},
    mx_reports::{Reports, Route},
    mx_wheel::{Rotation, WHEEL_DELTA},
};
use std::fmt;

pub(crate) const SECONDS: u64 = 30;
const QUIET_MS: u64 = 750;
const GESTURE_GAP_MS: u64 = 300;
const LEFT: u8 = 1;
const RIGHT: u8 = 2;
const BOTH: u8 = LEFT | RIGHT;
const STABLE: u8 = 4;

// Parse only the short synthetic prefix. Do not retain or print user titles.
pub(crate) fn title(nonce: &str, text: &[u16]) -> Option<(u8, u8)> {
    if nonce.len() != 32
        || !nonce
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let prefix = "Glance-"
        .encode_utf16()
        .chain(nonce.encode_utf16())
        .chain([b'-' as u16]);
    let [prefix_text @ .., state, mask, space] = text.get(..43)? else {
        return None;
    };
    if *space != 32 || !prefix.eq(prefix_text.iter().copied()) {
        return None;
    }
    let state = u8::try_from(*state).ok()?;
    let mask = u8::try_from(*mask).ok()?.checked_sub(b'0')?;
    match (state, mask) {
        (b'W', 0) | (b'A' | b'X', 0..=3 | 7) => Some((state, mask)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Matched,
    NoTarget,
    Deadline,
    FocusLost,
    UnexpectedInput,
    UnexpectedMovement,
    SendFailed,
}

pub(crate) struct Trial {
    reports: Reports,
    info: WheelInfo,
    armed: bool,
    rotation: Rotation,
    accumulated: i64,
    last_motion: Option<u64>,
    sent: u8,
    browser: u8,
    quiet: bool,
    end: Option<End>,
}

impl Trial {
    // Only the mode, scale and orientation actually observed in a053e41.
    // An already-native mouse must never get duplicate synthetic scrolling.
    pub(crate) fn new(reports: Reports, info: WheelInfo) -> Option<Self> {
        if info.mode != WheelMode::Diverted
            || info.native != 18
            || info.diverted != 120
            || info.inverted
            || info.positive_right
        {
            return None;
        }
        Some(Self {
            reports,
            info,
            armed: false,
            rotation: Rotation::default(),
            accumulated: 0,
            last_motion: None,
            sent: 0,
            browser: 0,
            quiet: false,
            end: None,
        })
    }

    pub(crate) fn passed(&self) -> bool {
        self.end == Some(End::Matched)
    }

    fn finish(&mut self, reason: End) -> bool {
        self.end.get_or_insert(reason);
        false
    }

    pub(crate) fn timeout(&mut self) {
        self.finish(if self.armed {
            End::Deadline
        } else {
            End::NoTarget
        });
    }

    /// `page` is absent until the identified local table has focus and
    /// the pointer is inside it. No pre-activation movement is carried over.
    pub(crate) fn advance<E>(
        &mut self,
        now: u64,
        packet: Option<&[u8; 20]>,
        page: Option<u8>,
        current: bool,
        send: impl FnOnce(i32) -> Result<(), E>,
    ) -> Result<bool, E> {
        if self.end.is_some() {
            return Ok(false);
        }
        if now >= SECONDS * 1000 {
            self.timeout();
            return Ok(false);
        }
        let rotation = if let Some(p) = packet {
            match self.reports.route(p) {
                Route::Button if p[4..12] != [0; 8] => return Ok(self.finish(End::UnexpectedInput)),
                Route::Stop => return Ok(self.finish(End::UnexpectedInput)),
                Route::Wheel {
                    rotation,
                    active: true,
                } => rotation,
                _ => 0,
            }
        } else {
            0
        };
        let Some(mask) = page else {
            return Ok(if self.armed {
                self.finish(End::FocusLost)
            } else {
                true
            });
        };
        if !matches!(mask, 0..=3 | 7)
            || mask & BOTH & !self.sent != 0
            || self.browser & mask != self.browser
        {
            return Ok(self.finish(End::UnexpectedMovement));
        }
        self.browser = mask;
        if !self.armed {
            self.armed = true;
            return Ok(true);
        }
        if rotation != 0 {
            let previous = self.last_motion.replace(now);
            self.quiet = false;
            // A delayed or already superseded report must not emit a step.
            // Also wait for browser evidence before allowing a reversal.
            if !current || self.sent == BOTH || self.browser != self.sent {
                self.accumulated = 0;
                return Ok(true);
            }
            let units = self.rotation.units(self.info, rotation);
            if previous.is_some_and(|at| now.saturating_sub(at) > GESTURE_GAP_MS)
                || units.signum() != self.accumulated.signum()
            {
                self.accumulated = 0;
            }
            let direction = if units < 0 { LEFT } else { RIGHT };
            if self.sent & direction == 0 {
                self.accumulated += units;
                if self.accumulated.abs() >= WHEEL_DELTA {
                    self.accumulated = 0;
                    let delta = (units.signum() * WHEEL_DELTA) as i32;
                    send(delta).inspect_err(|_| {
                        self.finish(End::SendFailed);
                    })?;
                    self.sent |= direction;
                }
            }
        }
        self.quiet = current
            && self
                .last_motion
                .is_some_and(|at| now.saturating_sub(at) >= QUIET_MS);
        if self.browser == BOTH | STABLE && self.quiet {
            return Ok(self.finish(End::Matched));
        }
        Ok(true)
    }
}

impl fmt::Display for Trial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.reports)?;
        writeln!(
            f,
            "Scroll sent: left={} right={} | armed={}",
            self.sent & LEFT,
            (self.sent & RIGHT) >> 1,
            self.armed
        )?;
        write!(
            f,
            "Browser travel: left={} right={} | pageQuiet750ms={} wheelQuiet750ms={}",
            self.browser & LEFT != 0,
            self.browser & RIGHT != 0,
            self.browser & STABLE != 0,
            self.quiet
        )?;
        match self.end {
            Some(End::Matched) => write!(f, " | scroll=MATCH"),
            Some(reason) => write!(f, " | scroll=CHECK stopped={reason:?}"),
            None => write!(f, " | scroll=CHECK incomplete"),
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

//! Short K100 1B7C normal-profile exercise. The only real effects are
//! activation of an existing app and two wheel events for our own guide.
use crate::{
    config::{Config, NormalAction},
    events::{Selected, selected},
    input::{Action, Foreground, Keyboard, Keys, Press},
};
use std::fmt;

pub const SECONDS: u64 = 55;
pub(crate) const WHEEL_TAG: isize = 0x474c4e43;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum AppResult {
    Focused,
    Missing,
    Ambiguous,
    Denied,
    Cancelled,
}

#[derive(Default, Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct View {
    pub listening: bool,
    pub ready: bool,
    pub seen: [bool; 7],
    pub apps: [Option<AppResult>; 2],
    pub scroll: [bool; 2],
    pub away: bool,
    pub done: bool,
}

#[derive(Default, Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum End {
    #[default]
    Deadline,
    Complete,
    Enter,
    Cancelled,
    Malformed,
    Blocked,
    ExtraWheel,
    Controller,
}

#[derive(Default)]
pub struct Summary {
    view: View,
    clicks: [u32; 7],
    steps: [u32; 2],
    wheel_sent: [bool; 2],
    wheel_seen: [u32; 2],
    pub(crate) end: End,
    pub already_hardware: bool,
}

impl Summary {
    pub fn expected_attempts(&self) -> usize {
        // Three properties, four mode requests, idle readback + optional cleanup.
        if self.already_hardware { 8 } else { 10 }
    }

    fn routes(&self) -> bool {
        self.view.done && matches!(self.end, End::Complete | End::Enter)
    }
    pub fn passed(&self) -> bool {
        !self.already_hardware && self.routes() && self.view.apps == [Some(AppResult::Focused); 2]
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Guide clicks G1..G6 + center={:?} | normal routes={}",
            self.clicks,
            if self.routes() { "MATCH" } else { "CHECK" }
        )?;
        writeln!(
            f,
            "Existing windows | ChatGPT={:?} Terminal={:?}",
            self.view.apps[0], self.view.apps[1]
        )?;
        writeln!(
            f,
            "Preview only | Snip={} ClipboardHistory={} Dictation={} PlayPause={} | G6 unassigned={}",
            self.view.seen[2],
            self.view.seen[3],
            self.view.seen[4],
            self.view.seen[6],
            self.view.seen[5]
        )?;
        write!(
            f,
            "Left dial | CW/CCW steps={:?} | down/up sent={:?} received={:?} | end={:?} result={}",
            self.steps,
            self.wheel_sent,
            self.wheel_seen,
            self.end,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

pub(crate) trait Target {
    fn activate(&self, app: NormalAction) -> AppResult;
    // Ok(false) means the pointer or foreground was not eligible.
    fn wheel(&self, delta: i32) -> Result<bool, ()>;
}

pub(crate) struct Trial {
    config: Config,
    keyboard: Keyboard,
    generation: u64,
    focus: Foreground,
    previous: Option<u8>,
    pending: Option<(usize, Press)>,
    pub report: Summary,
}

impl Trial {
    pub fn new() -> Self {
        let mut keyboard = Keyboard::default();
        let generation = keyboard.connect();
        Self {
            config: Config::default(),
            keyboard,
            generation,
            focus: Foreground::Unknown,
            previous: None,
            pending: None,
            report: Summary::default(),
        }
    }

    // A guide click is a clean down/up in the same foreground generation.
    // Release before activating an app, so holding G1/G2 cannot repeat and
    // a focus loss, missed release or overlapping press cancels the request.
    fn keys(&mut self, mask: u8, focus: Foreground, target: &impl Target) {
        let old = self.previous.replace(mask);
        if old == Some(mask) {
            return;
        }
        let keys = Keys {
            g: std::array::from_fn(|i| mask & (1 << i) != 0),
            dial: mask & 64 != 0,
        };
        let mut pressed = self
            .keyboard
            .keys(self.generation, keys, focus, &self.config.ssh);
        if mask != 0 {
            self.pending = None;
            if old == Some(0)
                && mask.count_ones() == 1
                && focus != Foreground::Unknown
                && let Some(press) = pressed.pop()
            {
                self.pending = Some((mask.trailing_zeros() as usize, press));
            }
            return;
        }
        self.report.view.ready = true;
        let Some((i, press)) = self.pending.take() else {
            return;
        };
        if focus == Foreground::Unknown {
            return;
        }
        let action = self.keyboard.resolve(press, focus, &self.config);
        let report = &mut self.report;
        // Match exact default slots. None from a stale resolve must never
        // count as an unassigned key. The caller clears pending on epoch change.
        use NormalAction::{Chatgpt, ClipboardHistory, Dictation, Snip, Terminal};
        match (i, action) {
            (0, Some(Action::Normal(Chatgpt))) | (1, Some(Action::Normal(Terminal))) => {
                if report.view.apps[i].is_none() {
                    let result = target.activate(self.config.actions.normal[i]);
                    if result == AppResult::Cancelled {
                        return;
                    }
                    report.view.apps[i] = Some(result);
                }
            }
            (2, Some(Action::Normal(Snip)))
            | (3, Some(Action::Normal(ClipboardHistory)))
            | (4, Some(Action::Normal(Dictation)))
            | (5, Option::None)
            | (6, Some(Action::PlayPause)) => {}
            _ => return,
        }
        report.clicks[i] += 1;
        report.view.seen[i] = true;
    }

    fn dial(&mut self, delta: i16, target: &impl Target) -> Result<(), End> {
        if self.previous != Some(0) || delta == 0 {
            return Ok(());
        }
        let i = usize::from(delta < 0);
        self.report.steps[i] += u32::from(delta.unsigned_abs());
        if self.report.wheel_sent[i] {
            return Ok(());
        }
        // The diagnostic caps each direction at one Windows detent. Use
        // the sign of the configured effect, never a raw HID magnitude.
        let Some(Action::Scroll(lines)) =
            self.keyboard
                .turn(self.generation, delta.signum() as i8, &self.config.actions)
        else {
            return Ok(());
        };
        if lines == 0 || (lines > 0) != (i == 1) {
            return Err(End::Blocked);
        }
        self.report.wheel_sent[i] = target
            .wheel(i32::from(lines.signum()) * 120)
            .map_err(|_| End::Blocked)?;
        Ok(())
    }

    pub fn sample(
        &mut self,
        packet: Option<&[u8]>,
        epoch: Option<u64>,
        received: [u32; 2],
        target: &impl Target,
    ) -> Result<View, End> {
        let focus = epoch.map_or(Foreground::Unknown, Foreground::Normal);
        if self.focus != focus {
            self.pending = None;
            self.focus = focus;
        }
        let r = &mut self.report;
        r.view.listening = true;
        r.view.away = epoch.is_none();
        r.wheel_seen = received;
        for (i, &count) in received.iter().enumerate() {
            if count > u32::from(r.wheel_sent[i]) || (r.view.scroll[i] && count == 0) {
                return Err(End::ExtraWheel);
            }
            r.view.scroll[i] = count == 1;
        }
        if let Some(packet) = packet {
            match selected(packet).ok_or(End::Malformed)? {
                Selected::Bitmap { left, .. } => self.keys(left, focus, target),
                Selected::Dial(delta) if epoch.is_some() => self.dial(delta, target)?,
                _ => {}
            }
        }
        let view = &mut self.report.view;
        view.done = !view.away
            && self.previous == Some(0)
            && view.seen == [true; 7]
            && view.scroll == [true; 2];
        Ok(*view)
    }
}

/// Preserve any capture error until after a verified hardware return.
/// If software mode expired during the exercise, never re-enter or pass.
pub(crate) fn run<T: crate::mode::Transport, E>(
    io: &mut T,
    cancelled: impl FnOnce() -> bool,
    capture: impl FnMut() -> Result<Summary, E>,
) -> Result<Result<Summary, E>, crate::mode::Error<T::Error>> {
    use crate::mode::{self, IdleRead};
    let (summary, early) = mode::with_idle_readback(
        io,
        cancelled,
        |_| Ok(capture),
        |_, capture, _| IdleRead::Terminal(capture()),
        |_| Ok(()),
    )?;
    Ok(summary.map(|mut report| {
        report.already_hardware = early;
        report
    }))
}

#[cfg(test)]
mod tests;

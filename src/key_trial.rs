//! K100 1B7C diagnostics. Only the three-key trial may request registered
//! app activation. Only the nine-item trial may send wheel events.
//! System shortcuts require their own confirmation and guide. The terminal
//! trial checks policy without accepting an effect adapter.
pub(crate) use crate::events::KeyTrial as Kind;
use crate::{
    config::{Config, NormalAction},
    events::{Selected, selected},
    input::{Action, Foreground, Keyboard, Keys, Press},
    shortcuts::{Outcome, Shortcut},
};
use std::fmt;

pub const SECONDS: u64 = 55;
pub(crate) const WHEEL_TAG: isize = 0x474c4e43;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum AppResult {
    Focused,
    Opening,
    Opened,
    Dispatched,
    Unavailable,
    Unverified,
    Missing,
    Ambiguous,
    Denied,
    Cancelled,
}

#[derive(Default, Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct View {
    pub kind: Kind,
    pub terminal: bool,
    pub rearm: bool,
    pub listening: bool,
    pub ready: bool,
    pub seen: [bool; 7],
    pub apps: [Option<AppResult>; 3],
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
    ReleaseFailed,
    Controller,
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(crate) enum Package {
    #[default]
    Unchecked,
    Classic,
    Unified,
    Terminal,
    Missing,
    Ambiguous,
    Unavailable,
}

/// Counts and bounded status only. No handles, paths, titles or PIDs.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Scan {
    pub classic: u16,
    pub unified: u16,
    pub terminal: u16,
    pub images: u16,
    pub eligible: u16,
    pub minimized: bool,
    pub package: Package,
    pub requested: bool,
}

#[derive(Default)]
pub struct Summary {
    pub(crate) scans: [Scan; 2],
    failed_shortcut: Option<Shortcut>,
    terminal: TerminalReport,
    pub(crate) crown_link: Option<crate::crown_link::Problem>,
    crown_preview: bool,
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
    fn confirmed(&self) -> usize {
        let [chat, terminal, _] = self.view.apps;
        let chat_ok = matches!(chat, Some(AppResult::Focused | AppResult::Opened));
        // The original keys-only diagnostic can switch existing windows.
        // When launches are enabled G2 must produce a new window.
        let terminal_ok = match self.view.kind {
            Kind::Apps => terminal == Some(AppResult::Opened) && self.scans[1].requested,
            _ => matches!(terminal, Some(AppResult::Focused | AppResult::Opened)),
        };
        usize::from(chat_ok) + usize::from(terminal_ok)
    }
    pub fn passed(&self) -> bool {
        !self.already_hardware
            && self.routes()
            && match self.view.kind {
                Kind::Keys => self.confirmed() == 2,
                Kind::Apps => {
                    self.confirmed() == 2 && self.view.apps[2] == Some(AppResult::Dispatched)
                }
                Kind::Shortcuts => self.failed_shortcut.is_none() && !self.view.rearm,
                Kind::Terminal => self.terminal.detected && self.view.seen == [true; 7],
            }
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.view.kind == Kind::Terminal {
            return self.terminal.fmt_report(f, self);
        }
        if self.view.kind == Kind::Shortcuts {
            let sent = [2, 3, 4, 6].map(|i| self.view.seen[i]);
            writeln!(
                f,
                "Shortcut batches G3/G4/G5/Center={sent:?} | sent={}/4 | end={:?}",
                sent.iter().filter(|&&s| s).count(),
                self.end
            )?;
            if let Some(action) = self.failed_shortcut {
                writeln!(f, "Input failure={action:?} | no retry")?;
            }
            if self.end == End::ReleaseFailed {
                writeln!(
                    f,
                    "WARNING: key release incomplete. Check Win, Shift and the action key before typing."
                )?;
            }
            return write!(
                f,
                "Guide click pending={} | delivery={} | visual check required",
                self.view.rearm,
                if self.passed() { "MATCH" } else { "CHECK" }
            );
        }
        if self.view.kind == Kind::Apps {
            let [chat, terminal] = self.scans;
            writeln!(
                f,
                "App clicks G1/G2/G6={:?} | end={:?}",
                [self.clicks[0], self.clicks[1], self.clicks[5]],
                self.end
            )?;
            writeln!(
                f,
                "G1 | Classic={} unified={} images={} eligible={} minimized={} package={:?} requested={} | ChatGPT={:?}",
                chat.classic,
                chat.unified,
                chat.images,
                chat.eligible,
                chat.minimized,
                chat.package,
                chat.requested,
                self.view.apps[0]
            )?;
            writeln!(
                f,
                "G2 | terminal={} images={} eligible={} minimized={} package={:?} requested={} | Terminal={:?}",
                terminal.terminal,
                terminal.images,
                terminal.eligible,
                terminal.minimized,
                terminal.package,
                terminal.requested,
                self.view.apps[1]
            )?;
            writeln!(
                f,
                "G6 | PWA link={} | Crown={:?} | visual check required",
                match self.crown_link {
                    Some(reason) => format!("{reason:?}"),
                    None => "Ready".to_owned(),
                },
                self.view.apps[2]
            )?;
            return write!(
                f,
                "Window switches={}/2 | result={}",
                self.confirmed(),
                if self.passed() { "MATCH" } else { "CHECK" }
            );
        }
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
            "Preview only | Snip={} ClipboardHistory={} Dictation={} PlayPause={} | {}={}",
            self.view.seen[2],
            self.view.seen[3],
            self.view.seen[4],
            self.view.seen[6],
            if self.crown_preview {
                "G6 Crown preview"
            } else {
                "G6 unassigned"
            },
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
    fn shortcut(&self, action: Shortcut) -> Outcome;
    fn guide_clicks(&self) -> u64;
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
    wait_after: u64,
    pub report: Summary,
}

impl Trial {
    pub fn new(kind: Kind) -> Self {
        let mut keyboard = Keyboard::default();
        let generation = keyboard.connect();
        Self {
            config: Config::default(),
            keyboard,
            generation,
            focus: Foreground::Unknown,
            previous: None,
            pending: None,
            wait_after: 0,
            report: Summary {
                view: View {
                    kind,
                    ..Default::default()
                },
                ..Default::default()
            },
        }
    }

    pub fn kind(&self) -> Kind {
        self.report.view.kind
    }

    pub fn settle(&mut self, index: usize, outcome: AppResult) {
        let view = &mut self.report.view;
        let Some(&key) = [0, 1, 5].get(index) else {
            return;
        };
        if view.kind == Kind::Apps
            && view.apps[index] == Some(AppResult::Opening)
            && matches!(
                (index, outcome),
                (0 | 1, AppResult::Opened)
                    | (2, AppResult::Dispatched)
                    | (_, AppResult::Denied | AppResult::Unverified)
            )
        {
            view.apps[index] = Some(outcome);
            view.seen[key] = true;
        }
    }

    // A guide click is a clean down/up in the same foreground generation.
    // Release before activating an app, so holding G1/G2/G6 cannot repeat and
    // a focus loss, missed release or overlapping press cancels the request.
    fn released(&mut self, mask: u8, focus: Foreground) -> Option<(usize, Press)> {
        // The terminal trial must first have observed a neutral bitmap
        // while the user still has the local guide focused.
        if mask == 0 && (self.kind() != Kind::Terminal || matches!(focus, Foreground::Normal(_))) {
            self.report.view.ready = true;
        }
        let old = self.previous.replace(mask);
        if old == Some(mask) {
            return None;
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
                && self.report.view.ready
                && !self.report.view.rearm
                && !self.report.view.apps.contains(&Some(AppResult::Opening))
                && mask.count_ones() == 1
                && focus != Foreground::Unknown
                && let Some(press) = pressed.pop()
            {
                self.pending = Some((mask.trailing_zeros() as usize, press));
            }
            return None;
        }
        self.pending.take()
    }

    fn keys(&mut self, mask: u8, focus: Foreground, target: &impl Target) -> Result<(), End> {
        let Some((i, press)) = self.released(mask, focus) else {
            return Ok(());
        };
        if focus == Foreground::Unknown
            || self.report.view.kind == Kind::Apps && !matches!(i, 0 | 1 | 5)
        {
            return Ok(());
        }
        let action = self.keyboard.resolve(press, focus, &self.config);
        let report = &mut self.report;
        // Match exact default slots. None from a stale resolve must never
        // count as an unassigned key. The caller clears pending on epoch change.
        use NormalAction::{Chatgpt, ClipboardHistory, Crown, Dictation, Snip, Terminal};
        if report.view.kind == Kind::Shortcuts {
            return self.dispatch_shortcut(i, action, target);
        }
        match (i, action) {
            (5, Some(Action::Normal(Crown))) if report.view.kind == Kind::Keys => {
                report.crown_preview = true
            }
            (0, Some(Action::Normal(Chatgpt)))
            | (1, Some(Action::Normal(Terminal)))
            | (5, Some(Action::Normal(Crown))) => {
                let slot = if i == 5 { 2 } else { i };
                if report.view.apps[slot].is_none() {
                    let result = target.activate(self.config.actions.normal[i]);
                    if result == AppResult::Cancelled {
                        return Ok(());
                    }
                    report.view.apps[slot] = Some(result);
                }
            }
            (2, Some(Action::Normal(Snip)))
            | (3, Some(Action::Normal(ClipboardHistory)))
            | (4, Some(Action::Normal(Dictation)))
            | (5, Option::None)
            | (6, Some(Action::PlayPause)) => {}
            _ => return Ok(()),
        }
        report.clicks[i] += 1;
        report.view.seen[i] = !report.view.apps.contains(&Some(AppResult::Opening));
        Ok(())
    }

    fn dispatch_shortcut(
        &mut self,
        i: usize,
        action: Option<Action>,
        target: &impl Target,
    ) -> Result<(), End> {
        let report = &mut self.report;
        let shortcut = match (i, action) {
            (2, Some(Action::Normal(NormalAction::Snip))) => Shortcut::Snip,
            (3, Some(Action::Normal(NormalAction::ClipboardHistory))) => Shortcut::ClipboardHistory,
            (4, Some(Action::Normal(NormalAction::Dictation))) => Shortcut::Dictation,
            (6, Some(Action::PlayPause)) => Shortcut::PlayPause,
            _ => return Ok(()),
        };
        if report.view.seen[i] || report.view.rearm || report.failed_shortcut.is_some() {
            return Ok(());
        }
        match target.shortcut(shortcut) {
            Outcome::Sent => {
                self.wait_after = target.guide_clicks();
                report.view.rearm = true;
                report.view.seen[i] = true;
                report.clicks[i] += 1;
                Ok(())
            }
            Outcome::Cancelled => Ok(()),
            failure => {
                report.failed_shortcut = Some(shortcut);
                Err(if failure == Outcome::ReleaseFailed {
                    End::ReleaseFailed
                } else {
                    End::Blocked
                })
            }
        }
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

    fn observe_focus(&mut self, focus: Foreground) {
        if self.focus != focus {
            self.pending = None;
            self.focus = focus;
        }
        self.report.view.listening = true;
        self.report.view.away = !matches!(focus, Foreground::Normal(_));
    }

    pub fn sample(
        &mut self,
        packet: Option<&[u8]>,
        epoch: Option<u64>,
        received: [u32; 2],
        target: &impl Target,
    ) -> Result<View, End> {
        if self.kind() == Kind::Terminal {
            return Err(End::Blocked);
        }
        let focus = epoch.map_or(Foreground::Unknown, Foreground::Normal);
        self.observe_focus(focus);
        let r = &mut self.report;
        r.wheel_seen = received;
        for (i, &count) in received.iter().enumerate() {
            if count > u32::from(r.wheel_sent[i]) || (r.view.scroll[i] && count == 0) {
                return Err(End::ExtraWheel);
            }
            r.view.scroll[i] = count == 1;
        }
        if let Some(packet) = packet {
            match selected(packet).ok_or(End::Malformed)? {
                Selected::Bitmap { left, .. } => self.keys(left, focus, target)?,
                Selected::Dial(delta) if epoch.is_some() && self.kind() == Kind::Keys => {
                    self.dial(delta, target)?
                }
                _ => {}
            }
        }
        let view = &mut self.report.view;
        // Never reuse an earlier click or replay a key held while a panel
        // was open. Require a return click even after the final action.
        if view.rearm {
            let clicks = target.guide_clicks();
            if clicks != self.wait_after {
                self.wait_after = clicks;
                if !view.away && self.previous == Some(0) {
                    view.rearm = false;
                }
            }
        }
        view.done = !view.away
            && self.previous == Some(0)
            && match view.kind {
                Kind::Terminal => return Err(End::Blocked),
                Kind::Apps => view.seen[0] && view.seen[1] && view.seen[5],
                Kind::Keys => view.seen == [true; 7] && view.scroll == [true; 2],
                Kind::Shortcuts => !view.rearm && [2, 3, 4, 6].iter().all(|&i| view.seen[i]),
            };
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

mod terminal;
use terminal::TerminalReport;

#[cfg(test)]
mod tests;

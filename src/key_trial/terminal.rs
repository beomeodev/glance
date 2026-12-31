//! Observe the guide -> unlinked Windows Terminal -> guide transition.
//! No Target, shell binding or output channel enters this path.
use super::{End, Kind, Trial, View};
use crate::{
    config::NormalAction,
    events::{Selected, selected},
    input::{Action, Foreground},
};
use std::fmt;

#[derive(Default)]
pub(super) struct TerminalReport {
    pub(super) detected: bool,
    notices: u32,
    lost_focus: u32,
    unclassified: u32,
    suppressed: [u32; 6],
}

impl TerminalReport {
    pub(super) fn fmt_report(
        &self,
        f: &mut fmt::Formatter<'_>,
        report: &super::Summary,
    ) -> fmt::Result {
        writeln!(
            f,
            "Terminal detected={} | foreground notices={} | unclassified visits={} | cancelled holds={}",
            self.detected, self.notices, self.unclassified, self.lost_focus
        )?;
        writeln!(
            f,
            "Unlinked Terminal G1..G6 suppressed={:?} | guide G1 preview={} | end={:?}",
            self.suppressed, report.view.seen[6], report.end
        )?;
        write!(
            f,
            "Policy={} | dry run only | no simulated input, app launch or co request",
            if report.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

impl Trial {
    pub fn terminal_sample(
        &mut self,
        packet: Option<&[u8]>,
        focus: Foreground,
        notices: u32,
    ) -> Result<View, End> {
        if self.kind() != Kind::Terminal {
            return Err(End::Blocked);
        }
        // This diagnostic is deliberately incapable of enrolling a shell.
        // Treat zero generations as unavailable. Do not reinterpret unrelated
        // application windows as ordinary guide focus.
        let focus = match focus {
            Foreground::Terminal(_, Some(_)) => return Err(End::Blocked),
            Foreground::Terminal(0, None) | Foreground::Normal(0) => Foreground::Unknown,
            other => other,
        };
        let stats = &mut self.report.terminal;
        stats.notices = notices;
        if focus != self.focus {
            if self.pending.is_some() {
                stats.lost_focus += 1;
            }
            if focus == Foreground::Unknown {
                stats.unclassified += 1;
            }
        }
        self.observe_focus(focus);
        self.report.view.terminal = matches!(focus, Foreground::Terminal(_, None));
        self.report.terminal.detected |= self.report.view.terminal;

        if let Some(packet) = packet
            && let Selected::Bitmap { left, .. } = selected(packet).ok_or(End::Malformed)?
            && let Some((key, press)) = self.released(left, focus)
            && key < 6
        {
            let action = self.keyboard.resolve(press, focus, &self.config);
            let view = &mut self.report.view;
            match focus {
                Foreground::Terminal(_, None) => {
                    // A resolved action here would be a policy regression.
                    if action.is_some() {
                        return Err(End::Blocked);
                    }
                    self.report.terminal.suppressed[key] += 1;
                    view.seen[key] = true;
                }
                Foreground::Normal(_) if key == 0 && view.seen[..6] == [true; 6] => {
                    if action != Some(Action::Normal(NormalAction::Chatgpt)) {
                        return Err(End::Blocked);
                    }
                    // The last slot is a guide preview, never a dial click.
                    view.seen[6] = true;
                }
                _ => {}
            }
        }
        let view = &mut self.report.view;
        view.done = !view.away && self.previous == Some(0) && view.seen == [true; 7];
        Ok(*view)
    }
}

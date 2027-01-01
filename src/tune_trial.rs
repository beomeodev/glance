//! A bounded preview of the resident settings path. The device owner never
//! runs a window loop or waits for disk I/O. Only verified saves reach it.
use crate::{
    bragi::REPORT_LEN,
    config::Lights,
    light_trial::{self, REQUEST_MS},
    lights::{Dashboard, Focus, Language},
    mode::{IdleRead, Transport},
    rgb, settings_trial, status_trial,
    tray_trial::{CHECK_MS, CONFLICT_MS, Event, Guide},
};
use std::fmt;

pub(crate) const LIMIT_MS: u64 = 180_000;

pub(crate) trait TuneGuide: Guide {
    fn editing(&self, open: bool) -> Result<(), u32>;
}

#[derive(Debug)]
pub(crate) enum Error<A, D> {
    Acquire(A),
    Editor(settings_trial::Error),
    Device(status_trial::Error<D>),
}

#[derive(Debug, Default, PartialEq, Eq)]
enum End {
    #[default]
    Interrupted,
    Exit,
    Deadline,
    HardwareEarly,
}

#[derive(Debug, Default)]
pub struct Summary {
    sessions: usize,
    saves: usize,
    updates: usize,
    cancelled: usize,
    checks: usize,
    end: End,
}

impl Summary {
    pub fn passed(&self) -> bool {
        self.end == End::Exit && self.updates > 0
    }

    pub fn expected_attempts(&self) -> usize {
        // One initial frame per acquisition, plus distinct saved changes.
        self.sessions * status_trial::keyboard_attempts(1, false) + self.updates + self.checks
            - if self.end == End::HardwareEarly { 3 } else { 0 }
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Tune | saves={} updates={} cancelled={} | frame ACKs={} mode checks={}",
            self.saves,
            self.updates,
            self.cancelled,
            self.sessions + self.updates,
            self.checks
        )?;
        write!(
            f,
            "Hardware returns verified={} | end={:?} result={}",
            self.sessions,
            self.end,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

// Fixed language and no idle transitions. Saving unrelated fields cannot
// create a refresh, and a cancel never publishes a replacement packet.
fn packet(lights: Lights) -> [u8; REPORT_LEN] {
    let mut board = Dashboard::default();
    let focus = board.focus_changed();
    board.ime(
        focus,
        0,
        Focus {
            language: Language::Korean,
            overwrite: None,
        },
    );
    rgb::tuning_frame(&board.frame(&lights, 0))
}

struct State {
    summary: Summary,
    current: [u8; REPORT_LEN],
    editing: bool,
    pending: Option<[u8; REPORT_LEN]>,
}

type WindowError = settings_trial::Error;

impl State {
    fn handle(
        &mut self,
        guide: &impl TuneGuide,
        event: Event,
    ) -> Result<Option<Event>, WindowError> {
        match event {
            Event::Settings if !self.editing => {
                guide.editing(true).map_err(WindowError::Windows)?;
                self.editing = true;
            }
            Event::Saved(lights) if self.editing => {
                self.summary.saves += 1;
                let next = packet(lights);
                if next != self.current {
                    // First verify that the firmware still owns the same
                    // Software interval. A Hardware reply discards the update.
                    self.pending = Some(next);
                } else {
                    self.close_editor(guide)?;
                }
            }
            Event::Discarded if self.editing => {
                self.summary.cancelled += 1;
                self.close_editor(guide)?;
            }
            Event::EditorFailed(e) => return Err(e),
            Event::Timeout => {}
            Event::Exit | Event::Pause if !self.editing => return Ok(Some(event)),
            Event::Interrupted => return Ok(Some(event)),
            _ => return Err(WindowError::State),
        }
        Ok(None)
    }

    fn close_editor(&mut self, guide: &impl TuneGuide) -> Result<(), WindowError> {
        self.editing = false;
        guide.editing(false).map_err(WindowError::Windows)
    }
}

fn active<T: Transport>(
    io: &mut T,
    guide: &impl TuneGuide,
    state: &mut State,
) -> Result<(Event, bool), status_trial::Error<T::Error>> {
    use IdleRead::{Checkpoint, Terminal};
    let (event, early) = status_trial::with_checkpoints(io, guide, state, |io, state, checks| {
        if checks != 0 {
            state.summary.checks += 1;
        }
        if checks == 0 || state.pending.is_some() {
            let packet = state.pending.as_ref().unwrap_or(&state.current);
            let deadline = io.now_ms().saturating_add(REQUEST_MS);
            let written = light_trial::check(io).and_then(|()| {
                if guide.cancelled() {
                    return Err(light_trial::Failure::Cancelled);
                }
                light_trial::send(io, packet, deadline)
            });
            if let Err(e) = written {
                return Terminal(Err(e));
            }
            let ready = if let Some(next) = state.pending.take() {
                state.summary.updates += 1;
                state.current = next;
                state.close_editor(guide)
            } else {
                state.summary.sessions += 1;
                if state.summary.sessions == 1 {
                    state.editing = true;
                    guide.editing(true).map_err(WindowError::Windows)
                } else {
                    guide.set_active(true).map_err(WindowError::Windows)
                }
            };
            if let Err(e) = ready {
                return Terminal(Ok(Event::EditorFailed(e)));
            }
        }
        let until = io.now_ms().saturating_add(CHECK_MS);
        loop {
            let left = guide.remaining_ms();
            if left == 0 {
                return Terminal(Ok(Event::Timeout));
            }
            if guide.cancelled() {
                return Terminal(Ok(Event::Interrupted));
            }
            let delay = until.saturating_sub(io.now_ms());
            if state.pending.is_some() || delay == 0 {
                return Checkpoint(Ok(Event::Timeout));
            }
            let event = match guide.wait(left.min(delay).min(CONFLICT_MS)) {
                Ok(event) => event,
                Err(code) => return Terminal(Ok(Event::EditorFailed(WindowError::Windows(code)))),
            };
            if guide.remaining_ms() == 0 {
                return Terminal(Ok(Event::Timeout));
            }
            if guide.cancelled() {
                return Terminal(Ok(Event::Interrupted));
            }
            if let Err(e) = light_trial::check(io) {
                return Terminal(Err(e));
            }
            match state.handle(guide, event) {
                Ok(Some(event)) => return Terminal(Ok(event)),
                Ok(None) => {}
                Err(e) => return Terminal(Ok(Event::EditorFailed(e))),
            }
        }
    })?;
    Ok((event.map_err(status_trial::Error::Display)?, early))
}

pub(crate) fn run<T: Transport, A>(
    guide: &impl TuneGuide,
    initial: Lights,
    mut acquire: impl FnMut() -> Result<T, A>,
) -> Result<Summary, Error<A, T::Error>> {
    let mut state = State {
        summary: Summary::default(),
        current: packet(initial),
        editing: false,
        pending: None,
    };
    let ui = |code| Error::Editor(WindowError::Windows(code));
    state.summary.end = loop {
        if guide.remaining_ms() == 0 {
            break End::Deadline;
        }
        if guide.cancelled() {
            break End::Interrupted;
        }
        let (event, early) = {
            let mut io = acquire().map_err(Error::Acquire)?;
            active(&mut io, guide, &mut state).map_err(Error::Device)?
        }; // Drop exclusive handle before enabling Resume or waiting.
        if let Event::EditorFailed(e) = event {
            return Err(Error::Editor(e));
        }
        if early {
            break End::HardwareEarly;
        }
        match event {
            Event::Exit => break End::Exit,
            Event::Timeout => break End::Deadline,
            Event::Interrupted => break End::Interrupted,
            Event::Pause => guide.set_active(false).map_err(ui)?,
            _ => return Err(Error::Editor(WindowError::State)),
        }
        let left = guide.remaining_ms();
        if left == 0 {
            break End::Deadline;
        }
        match guide.wait(left).map_err(ui)? {
            Event::Exit => break End::Exit,
            Event::Resume => continue,
            Event::Interrupted => break End::Interrupted,
            Event::Timeout => break End::Deadline,
            Event::EditorFailed(e) => return Err(Error::Editor(e)),
            _ => return Err(Error::Editor(WindowError::State)),
        }
    };
    Ok(state.summary)
}

#[cfg(test)]
mod tests;

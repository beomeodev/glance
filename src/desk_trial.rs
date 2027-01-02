//! Bounded dual-device tray session. The keyboard owner waits for the next
//! event, gauge sample, blink edge or safety check. It never reads Bolt HID
//! or samples PDH directly, including during error recovery.
use crate::{
    bragi::REPORT_LEN,
    config::Lights,
    light_trial::{self, REQUEST_MS},
    lights::{Charge, Dashboard, Focus, Language},
    mode::{IdleRead, Transport},
    rgb,
    settings_trial::Error as UiError,
    status_trial::{self, Power},
    tray_trial::{CHECK_MS, CONFLICT_MS, Event},
    tune_trial::{Error, TuneGuide},
};
use std::fmt;

pub(crate) const LIMIT_MS: u64 = 45_000;
const SAMPLE_MS: u64 = 3_000;
type Sample = [Option<f64>; 3];

#[derive(Clone, Copy)]
pub(crate) struct Desktop {
    pub(crate) idle_ms: u64,
    pub(crate) locks: crate::lights::Locks,
    pub(crate) language: Language,
}

pub(crate) trait Sources {
    fn topology_changed(&self) -> bool {
        false
    }
    fn desktop(&self) -> Option<Desktop> {
        None
    }
    type Error;
    fn initial(&self) -> (Power, Sample);
    fn metrics(&self) -> Option<Sample>;
    fn check(&self) -> Result<(), Self::Error>;
    // Input is optional. Keep it disabled through setup, every K100 mode
    // readback and cleanup, including failed readbacks.
    fn arm(&self) {}
    fn suspend(&self) {}
    fn disarm(&self) {}
    fn finish(self) -> Result<(), Self::Error>;
}

#[derive(Default, Debug, PartialEq, Eq)]
enum End {
    #[default]
    Interrupted,
    Complete,
    Exit,
    HardwareEarly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Brightness {
    pub(crate) opened: usize,
    pub(crate) requests: usize,
    // Only distinct, acknowledged packets attributable to this adjustment.
    pub(crate) applied: usize,
    pub(crate) unchanged: usize,
    pub(crate) cancelled: usize,
}

#[derive(Default, Debug)]
pub struct Summary {
    sessions: usize,
    pauses: usize,
    frames: usize,
    checks: usize,
    suppressed: usize,
    samples: usize,
    valid: [usize; 3],
    live: usize,
    stale: bool,
    last: Option<Power>,
    notices: usize,
    transitions: usize,
    charging_notice: bool,
    saves: usize,
    brightness: Brightness,
    end: End,
}

impl Summary {
    pub(crate) fn hardware_early(&self) -> bool {
        self.end == End::HardwareEarly
    }

    pub(crate) fn brightness(&self) -> Brightness {
        self.brightness
    }

    pub(crate) fn sessions(&self) -> usize {
        self.sessions
    }

    pub(crate) fn pauses(&self) -> usize {
        self.pauses
    }

    pub fn expected_attempts(&self) -> usize {
        self.sessions * status_trial::expected_attempts(0, false) + self.frames + self.checks
            - if self.hardware_early() { 3 } else { 0 }
    }

    pub fn passed(&self) -> bool {
        matches!(self.end, End::Complete | End::Exit)
            && self.brightness.requests == self.brightness.applied + self.brightness.unchanged
            && self.sessions > 0
            && self.live > 0
            && !self.stale
            && self.valid.iter().all(|&count| count >= 2)
            && self
                .last
                .is_some_and(|p| p.percent.is_some() && p.charge() != Charge::Unknown)
    }

    fn record(&mut self, sample: Sample) {
        self.samples += 1;
        for (count, value) in self.valid.iter_mut().zip(sample) {
            *count += usize::from(value.is_some_and(|v| (0.0..=100.0).contains(&v)));
        }
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Desk | MX=")?;
        match self.last {
            Some(
                p @ Power {
                    percent: Some(percent),
                    ..
                },
            ) => write!(f, "{percent}% {:?}", p.charge())?,
            _ => write!(f, "Unknown")?,
        }
        writeln!(
            f,
            " | battery notices={} charge changes={} | charging notice seen={}",
            self.notices, self.transitions, self.charging_notice
        )?;
        writeln!(
            f,
            "Samples={} valid CPU/RAM/GPU={}/{}/{} stale={} | saves={} frame ACKs={} suppressed={}",
            self.samples,
            self.valid[0],
            self.valid[1],
            self.valid[2],
            self.stale,
            self.saves,
            self.frames,
            self.suppressed
        )?;
        write!(
            f,
            "Hardware returns verified={} mode checks={} | end={:?} result={}",
            self.sessions,
            self.checks,
            self.end,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Editor {
    Closed,
    Open,
    Saved,
    Brightness(u8),
}

struct Session {
    summary: Summary,
    lights: Lights,
    dashboard: Dashboard,
    mouse: u64,
    previous: Option<[u8; REPORT_LEN]>,
    mix_done: bool,
    editor: Editor,
    sample_due: u64,
    last_sample: u64,
    desktop_due: Option<u64>,
}

impl Session {
    fn begin(&mut self, at: u64, (power, sample): (Power, Sample)) {
        self.previous = None;
        self.mix_done = false;
        self.dashboard = Dashboard::default();
        self.desktop_due = Some(at);
        let focus = self.dashboard.focus_changed();
        self.dashboard.ime(
            focus,
            at,
            Focus {
                language: Language::Korean,
                overwrite: None,
            },
        );
        self.mouse = self.dashboard.mouse_changed();
        self.dashboard.battery(self.mouse, at, power.reading(false));
        self.dashboard.metrics(sample);
        self.summary.sessions += 1;
        self.summary.last = Some(power);
        self.summary.record(sample);
        self.last_sample = at;
        self.sample_due = at.saturating_add(SAMPLE_MS);
    }

    // The resident observes the current desktop on each fresh connection.
    // The diagnostics retain their fixed-language, no-idle preview.
    fn desktop(&mut self, now: u64, sources: &impl Sources) {
        if !self.desktop_due.is_some_and(|due| now >= due) {
            return;
        }
        let Some(desktop) = sources.desktop() else {
            self.desktop_due = None;
            return;
        };
        self.desktop_due = Some(now.saturating_add(250));
        self.dashboard.locks = desktop.locks;
        let focus = self.dashboard.focus_changed();
        self.dashboard.ime(
            focus,
            now,
            Focus {
                language: desktop.language,
                overwrite: None,
            },
        );
        self.dashboard.activity(now.saturating_sub(desktop.idle_ms));
    }

    fn lighting(&self) -> Lights {
        Lights {
            idle_enabled: self.desktop_due.is_some() && self.lights.idle_enabled,
            ..self.lights
        }
    }

    fn packet(&self, now: u64) -> [u8; REPORT_LEN] {
        self.packet_at(now, self.lights.brightness_pct)
    }

    fn packet_at(&self, now: u64, brightness_pct: u8) -> [u8; REPORT_LEN] {
        let lights = Lights {
            brightness_pct,
            ..self.lighting()
        };
        let frame = self.dashboard.frame(&lights, now);
        if self.desktop_due.is_some() {
            rgb::preview_frame(&frame)
        } else {
            rgb::desk_frame(&frame)
        }
    }

    fn event(
        &mut self,
        guide: &impl TuneGuide,
        now: u64,
        event: Event,
    ) -> Result<Option<Event>, UiError> {
        match event {
            Event::Power(generation, power) if generation == self.summary.sessions => {
                self.summary.notices += 1;
                self.summary.charging_notice |= power.charge() == Charge::Charging;
                if self
                    .summary
                    .last
                    .is_some_and(|old| old.charge() != power.charge())
                {
                    self.summary.transitions += 1;
                }
                self.summary.last = Some(power);
                self.dashboard
                    .battery(self.mouse, now, power.reading(false));
            }
            Event::MixDone => self.mix_done = true,
            Event::Timeout | Event::Power(..) => {}
            Event::Settings if self.editor == Editor::Closed => {
                guide.editing(true).map_err(UiError::Windows)?;
                self.summary.brightness.opened += 1;
                self.editor = Editor::Open;
            }
            Event::Saved(lights) if self.editor == Editor::Open => {
                self.summary.saves += 1;
                self.lights = lights;
                self.editor = Editor::Saved;
            }
            Event::Brightness(pct @ 0..=100) if self.editor == Editor::Open => {
                self.summary.brightness.requests += 1;
                if pct == self.lights.brightness_pct {
                    self.summary.brightness.unchanged += 1;
                    self.close(guide)?;
                } else {
                    self.editor = Editor::Brightness(pct);
                }
            }
            Event::Discarded if self.editor == Editor::Open => {
                self.summary.brightness.cancelled += 1;
                self.close(guide)?;
            }
            Event::EditorFailed(error) => return Err(error),
            Event::Pause | Event::Exit if self.editor == Editor::Closed => return Ok(Some(event)),
            Event::Interrupted => return Ok(Some(event)),
            _ => return Err(UiError::State),
        }
        Ok(None)
    }

    fn close(&mut self, guide: &impl TuneGuide) -> Result<(), UiError> {
        self.editor = Editor::Closed;
        guide.editing(false).map_err(UiError::Windows)
    }

    fn update(&mut self, now: u64, sources: &impl Sources) {
        if now < self.sample_due {
            return;
        }
        self.sample_due = now.saturating_add(SAMPLE_MS);
        if let Some(sample) = sources.metrics() {
            self.dashboard.metrics(sample);
            self.summary.record(sample);
            self.summary.live += 1;
            self.last_sample = now;
        } else if now.saturating_sub(self.last_sample) >= 2 * SAMPLE_MS {
            self.dashboard.metrics([None; 3]);
            self.summary.stale = true;
        }
    }
}

fn observe<T: Transport, S: Sources>(
    io: &mut T,
    guide: &impl TuneGuide,
    sources: &S,
    state: &mut Session,
    checks: usize,
) -> Result<IdleRead<Event>, Error<S::Error, T::Error>> {
    use IdleRead::{Checkpoint, Terminal};
    let ui = |code| Error::Editor(UiError::Windows(code));
    let display = |error| Error::Device(status_trial::Error::Display(error));
    state.summary.checks += usize::from(checks > 0);
    let mode_due = io.now_ms().saturating_add(CHECK_MS);
    let mut safety_due = io.now_ms();
    let mut armed = false;
    loop {
        let left = guide.remaining_ms();
        if left == 0 {
            return Ok(Terminal(Event::Timeout));
        }
        if guide.cancelled() {
            return Ok(Terminal(Event::Interrupted));
        }
        let now = io.now_ms();
        if now >= safety_due {
            sources.check().map_err(Error::Acquire)?;
            light_trial::check(io).map_err(display)?;
            safety_due = now.saturating_add(CONFLICT_MS);
        }
        // A device tree change is a hint only. Do not parse window message
        // pointers or open a replacement device. Suspend the action gate and
        // recheck the original exclusive K100 handle through normal cleanup.
        if now >= mode_due || sources.topology_changed() {
            return Ok(Checkpoint(Event::Timeout));
        }
        state.update(now, sources);
        state.desktop(now, sources);
        let packet = match state.editor {
            Editor::Brightness(pct) => state.packet_at(now, pct),
            _ => state.packet(now),
        };
        let changed = state.previous.as_ref() != Some(&packet);
        if changed {
            let first = state.previous.is_none();
            if guide.remaining_ms() == 0 || guide.cancelled() {
                return Ok(Terminal(Event::Interrupted));
            }
            light_trial::send(io, &packet, now.saturating_add(REQUEST_MS)).map_err(display)?;
            state.previous = Some(packet);
            state.summary.frames += 1;
            if first {
                guide.set_active(true).map_err(ui)?;
            }
        } else {
            state.summary.suppressed += 1;
        }
        if let Editor::Brightness(pct) = state.editor {
            if guide.remaining_ms() == 0 || guide.cancelled() {
                return Ok(Terminal(Event::Interrupted));
            }
            // A guard read can cross a blink or sample boundary. Compare both
            // levels against this same snapshot before attributing an ACK.
            if changed && packet != state.packet(now) {
                state.summary.brightness.applied += 1;
            } else {
                state.summary.brightness.unchanged += 1;
            }
            state.lights.brightness_pct = pct;
        }
        if matches!(state.editor, Editor::Saved | Editor::Brightness(_)) {
            state.close(guide).map_err(Error::Editor)?;
        }
        if state.mix_done && state.summary.live > 0 {
            sources.check().map_err(Error::Acquire)?;
            return Ok(Terminal(Event::MixDone));
        }
        if !armed && !state.mix_done && guide.remaining_ms() > 0 && !guide.cancelled() {
            sources.arm();
            armed = true;
        }
        let mut wake = mode_due.min(state.sample_due).min(safety_due);
        if let Some(due) = state.desktop_due {
            wake = wake.min(due);
        }
        if let Some(blink) = state.dashboard.wake_ms(&state.lighting(), now) {
            wake = wake.min(blink);
        }
        let wait = wake.saturating_sub(io.now_ms()).min(guide.remaining_ms());
        if wait == 0 {
            continue;
        }
        let event = guide.wait(wait).map_err(ui)?;
        // Preserve an explicit interruption even if the wait also reached
        // the deadline. Expiry alone is a normal end to the observation.
        if event == Event::Interrupted {
            return Ok(Terminal(event));
        }
        if guide.remaining_ms() == 0 {
            return Ok(Terminal(Event::Timeout));
        }
        if guide.cancelled() {
            return Ok(Terminal(Event::Interrupted));
        }
        let now = io.now_ms();
        if let Some(done) = state.event(guide, now, event).map_err(Error::Editor)? {
            return Ok(Terminal(done));
        }
        // Both temporary changes and saves require a fresh mode readback.
        // The same guard runs when a quiet interval expires.
        if matches!(state.editor, Editor::Brightness(_))
            || (state.editor == Editor::Saved
                && state.previous.as_ref() != Some(&state.packet(now)))
        {
            sources.check().map_err(Error::Acquire)?;
            light_trial::check(io).map_err(display)?;
            return Ok(Checkpoint(Event::Timeout));
        }
    }
}

pub(crate) fn run<T: Transport, S: Sources>(
    guide: &impl TuneGuide,
    initial: Lights,
    mut acquire: impl FnMut(usize) -> Result<(T, S), S::Error>,
) -> Result<Summary, Error<S::Error, T::Error>> {
    let mut state = Session {
        summary: Summary::default(),
        lights: initial,
        dashboard: Dashboard::default(),
        mouse: 0,
        previous: None,
        mix_done: false,
        editor: Editor::Closed,
        sample_due: 0,
        last_sample: 0,
        desktop_due: None,
    };
    let ui = |code| Error::Editor(UiError::Windows(code));
    state.summary.end = 'session: loop {
        if guide.remaining_ms() == 0 {
            break End::Complete;
        }
        if guide.cancelled() {
            break End::Interrupted;
        }
        let (mut io, sources) = acquire(state.summary.sessions + 1).map_err(Error::Acquire)?;
        state.begin(io.now_ms(), sources.initial());
        let result =
            status_trial::with_checkpoints(&mut io, guide, &mut state, |io, state, checks| {
                match observe(io, guide, &sources, state, checks) {
                    Ok(IdleRead::Checkpoint(event)) => {
                        sources.suspend();
                        IdleRead::Checkpoint(Ok(event))
                    }
                    Ok(IdleRead::Terminal(event)) => {
                        sources.disarm();
                        IdleRead::Terminal(Ok(event))
                    }
                    Err(error) => {
                        sources.disarm();
                        IdleRead::Terminal(Err(error))
                    }
                }
            });
        // Never wait on a pending receiver operation until Hardware cleanup
        // has run. A keyboard restoration failure takes reporting priority.
        drop(io);
        let released = sources.finish();
        let (result, early) = result.map_err(Error::Device)?;
        let event = result?;
        released.map_err(Error::Acquire)?;
        if early {
            break End::HardwareEarly;
        }
        match event {
            Event::MixDone | Event::Timeout => break End::Complete,
            Event::Interrupted => break End::Interrupted,
            Event::Exit => break End::Exit,
            Event::Pause => {
                // Resume becomes available only after both owners have
                // released their handles and confirmed the device returns.
                guide.set_active(false).map_err(ui)?;
                state.summary.pauses += 1;
            }
            _ => return Err(Error::Editor(UiError::State)),
        }
        loop {
            let left = guide.remaining_ms();
            if left == 0 {
                break 'session End::Complete;
            }
            match guide.wait(left).map_err(ui)? {
                Event::Power(..) => continue, // previous reader already stopped
                Event::Resume => continue 'session,
                Event::Exit => break 'session End::Exit,
                Event::Interrupted => break 'session End::Interrupted,
                Event::Timeout => break 'session End::Complete,
                _ => return Err(Error::Editor(UiError::State)),
            }
        }
    };
    Ok(state.summary)
}

#[cfg(test)]
mod tests;

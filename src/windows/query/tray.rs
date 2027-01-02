//! P6 tray diagnostics. One owner and a fresh acquisition for each resume.
//! Device cleanup always runs on the owner, never on the tray UI thread.
mod pilot;
mod stability;
use super::{ProbeError, Snapshot, confirm, console, lighting_error, open_command, probe};
use crate::{
    desk_trial,
    light_trial::HoldGuide,
    mix_trial::AudioResult,
    status_trial::Power,
    tray_trial::{self, Event, Guide, LIMIT_MS},
    tune_trial::{self, TuneGuide},
    windows::{
        bolt_probe::{self, PowerListener},
        mix::Audio,
        settings::{self, Editor},
        status_metrics::LiveMeter,
        tray::{Tray, single_instance},
    },
};
pub use pilot::pilot_trial;
pub(in crate::windows) use pilot::run_resident;
pub use stability::{stability_trial, startup_check_request};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_INVALID_HANDLE};

struct Menu {
    tray: Tray,
    end: Instant,
    editor: Option<Editor>,
}

impl HoldGuide for Menu {
    fn begin(&self) -> bool {
        !self.cancelled()
    }

    fn cancelled(&self) -> bool {
        self.remaining_ms() == 0 || console::interrupted() || self.tray.interrupted()
    }
}

impl Guide for Menu {
    fn remaining_ms(&self) -> u64 {
        self.end
            .saturating_duration_since(Instant::now())
            .as_millis() as u64
    }

    fn wait(&self, ms: u64) -> Result<Event, u32> {
        if console::interrupted() {
            return Ok(Event::Interrupted);
        }
        let event = self.tray.wait(Duration::from_millis(ms))?;
        if console::interrupted() {
            return Ok(Event::Interrupted);
        }
        Ok(event)
    }

    fn set_active(&self, active: bool) -> Result<(), u32> {
        self.tray.set_active(active)
    }
}

impl TuneGuide for Menu {
    fn editing(&self, open: bool) -> Result<(), u32> {
        self.tray.set_editing(open)?;
        if open {
            self.editor.as_ref().ok_or(ERROR_INVALID_HANDLE)?.show()?;
        }
        Ok(())
    }
}

fn acquire(menu: &Menu, first: &mut Option<Snapshot>) -> Result<super::Command, ProbeError> {
    let (view, mut command) = open_command()?;
    if let Some(old) = first.as_ref()
        && (old.commands != view.commands || old.inputs != view.inputs)
    {
        return Err(ProbeError::DeviceChanged);
    }
    if menu.cancelled() {
        return Err(ProbeError::Cancelled);
    }
    probe::run(&view.collections, &mut command).map_err(ProbeError::Query)?;
    *first = Some(view);
    Ok(command)
}

pub fn tune_trial() -> Result<tune_trial::Summary, ProbeError> {
    let _instance = single_instance().map_err(ProbeError::Guide)?;
    if !confirm::confirm_tune() {
        return Err(ProbeError::Cancelled);
    }
    let _guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    let tray = Tray::open_tuning().map_err(ProbeError::Guide)?;
    let end = Instant::now() + Duration::from_millis(tune_trial::LIMIT_MS);
    let (editor, initial) = Editor::start(&tray, end).map_err(ProbeError::Settings)?;
    let menu = Menu {
        tray,
        end,
        editor: Some(editor),
    };
    let mut first = None;
    let result = tune_trial::run(&menu, initial, || acquire(&menu, &mut first));
    finish(menu, result)
}

fn finish<R>(
    menu: Menu,
    result: Result<R, tune_trial::Error<ProbeError, crate::windows::io::Error>>,
) -> Result<R, ProbeError> {
    let result = result.map_err(|e| match e {
        tune_trial::Error::Acquire(error) => error,
        tune_trial::Error::Editor(crate::settings_trial::Error::Windows(code)) => {
            ProbeError::Guide(code)
        }
        tune_trial::Error::Editor(error) => ProbeError::Settings(error),
        tune_trial::Error::Device(crate::status_trial::Error::Mode(reason)) => {
            ProbeError::Mode(reason)
        }
        tune_trial::Error::Device(error) => ProbeError::Status(error),
    });
    // Cleanup is unconditional. Keep any device error ahead of UI failures.
    let tray = menu.tray.finish();
    let editor = menu.editor.map(Editor::finish).transpose();
    if matches!(
        result,
        Err(ProbeError::Mode(crate::mode::Error::Restore { .. }))
    ) {
        confirm::recovery_warning();
    }
    let summary = result?;
    tray.map_err(ProbeError::Guide)?;
    editor.map_err(ProbeError::Guide)?;
    Ok(summary)
}

type Sample = [Option<f64>; 3];

struct DeskSources<'a> {
    audio: Option<(Audio, &'a Cell<AudioResult>)>,
    power: Power,
    gauges: Sample,
    meter: LiveMeter,
    receiver: PowerListener,
}

impl desk_trial::Sources for DeskSources<'_> {
    type Error = ProbeError;
    fn initial(&self) -> (Power, Sample) {
        (self.power, self.gauges)
    }
    fn metrics(&self) -> Option<Sample> {
        self.meter.latest()
    }
    fn arm(&self) {
        if let Some((audio, _)) = &self.audio {
            audio.arm();
        }
    }
    fn suspend(&self) {
        if let Some((audio, _)) = &self.audio {
            audio.suspend();
        }
    }
    fn disarm(&self) {
        if let Some((audio, _)) = &self.audio {
            audio.disarm();
        }
    }
    fn check(&self) -> Result<(), Self::Error> {
        if let Some((audio, _)) = &self.audio {
            audio.check().map_err(ProbeError::Bolt)?;
        }
        self.receiver.check().map_err(ProbeError::Bolt)
    }
    fn finish(self) -> Result<(), Self::Error> {
        drop(self.meter);
        let reader = self.receiver.finish();
        if let Some((audio, result)) = self.audio {
            let volume = audio.finish();
            reader.map_err(ProbeError::Bolt)?;
            result.set(volume.map_err(ProbeError::Bolt)?);
        } else {
            reader.map_err(ProbeError::Bolt)?;
        }
        Ok(())
    }
}

pub fn desk_trial() -> Result<desk_trial::Summary, ProbeError> {
    dashboard(None)
}

pub fn mix_trial() -> Result<crate::mix_trial::Summary, ProbeError> {
    let audio = Cell::default();
    let desk = dashboard(Some(&audio))?;
    Ok(crate::mix_trial::Summary {
        desk,
        audio: audio.get(),
    })
}

fn dashboard(mix: Option<&Cell<AudioResult>>) -> Result<desk_trial::Summary, ProbeError> {
    let _instance = single_instance().map_err(ProbeError::Guide)?;
    bolt_probe::clear_before_prompt().map_err(ProbeError::Bolt)?;
    let confirmed = if mix.is_some() {
        confirm::confirm_mix()
    } else {
        confirm::confirm_desk()
    };
    if !confirmed {
        return Err(ProbeError::Cancelled);
    }
    let _guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    super::preflight()?;
    let bolt = bolt_probe::enumerate_bolt().map_err(ProbeError::Bolt)?;
    let mut first_meter = Some(LiveMeter::start().ok_or(ProbeError::Sampling)?);
    let tray = if mix.is_some() {
        Tray::open_mix()
    } else {
        Tray::open_desk()
    }
    .map_err(ProbeError::Guide)?;
    let end = Instant::now() + Duration::from_millis(desk_trial::LIMIT_MS);
    let (editor, initial) = if mix.is_some() {
        (
            None,
            settings::saved_lights().map_err(ProbeError::Settings)?,
        )
    } else {
        let (editor, lights) = Editor::start(&tray, end).map_err(ProbeError::Settings)?;
        (Some(editor), lights)
    };
    let menu = Menu { tray, end, editor };
    let mut first = None;
    let mut slot = None;
    let result = desk_trial::run(&menu, initial, |generation| {
        let (meter, gauges) = first_meter
            .take()
            .or_else(LiveMeter::start)
            .ok_or(ProbeError::Sampling)?;
        if menu.cancelled() {
            return Err(ProbeError::Cancelled);
        }
        let (events, stopped) = menu.tray.editor_channel();
        let (audio, input) = if let Some(result) = mix {
            if generation != 1 {
                return Err(ProbeError::Cancelled);
            }
            let (worker, clicks) =
                Audio::start(end, stopped.clone(), events.clone()).map_err(ProbeError::Bolt)?;
            (Some((worker, result)), Some((clicks, events.clone())))
        } else {
            (None, None)
        };
        if menu.cancelled() {
            return Err(ProbeError::Cancelled);
        }
        let (power, receiver) = bolt
            .listen_power(&mut slot, end, stopped.clone(), input, move |power| {
                if stopped.load(std::sync::atomic::Ordering::Acquire) {
                    return true;
                }
                events.try_send(Event::Power(generation, power)).is_ok()
            })
            .map_err(ProbeError::Bolt)?;
        let command = acquire(&menu, &mut first)?;
        receiver.check().map_err(ProbeError::Bolt)?;
        let gauges = meter.latest().unwrap_or(gauges);
        Ok((
            command,
            DeskSources {
                audio,
                power,
                gauges,
                meter,
                receiver,
            },
        ))
    });
    finish(menu, result)
}

pub fn tray_trial() -> Result<tray_trial::Summary, ProbeError> {
    let _instance = single_instance().map_err(ProbeError::Guide)?;
    // Exercise the same duplicate check without launching another process.
    match single_instance() {
        Err(ERROR_ALREADY_EXISTS) => {}
        Err(code) => return Err(ProbeError::Guide(code)),
        Ok(_) => return Err(ProbeError::Guide(ERROR_INVALID_HANDLE)),
    }
    if !confirm::confirm_tray() {
        return Err(ProbeError::Cancelled);
    }
    let _guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    let menu = Menu {
        tray: Tray::open().map_err(ProbeError::Guide)?,
        editor: None,
        end: Instant::now() + Duration::from_millis(LIMIT_MS),
    };
    let mut first: Option<Snapshot> = None;
    let result = tray_trial::run(
        &menu,
        || {
            let mut command = acquire(&menu, &mut first)?;
            tray_trial::active(&mut command, &menu).map_err(lighting_error)
        },
        ProbeError::Guide,
    );
    drop(menu);
    if matches!(
        result,
        Err(ProbeError::Mode(crate::mode::Error::Restore { .. }))
    ) {
        confirm::recovery_warning();
    }
    result
}

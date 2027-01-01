//! P6 tray diagnostics. One owner and a fresh acquisition for each resume.
//! Device cleanup always runs on the owner, never on the tray UI thread.
use super::{ProbeError, Snapshot, confirm, console, lighting_error, open_command, probe};
use crate::{
    light_trial::HoldGuide,
    tray_trial::{self, Event, Guide, LIMIT_MS},
    tune_trial::{self, TuneGuide},
    windows::{
        settings::Editor,
        tray::{Tray, single_instance},
    },
};
use std::time::{Duration, Instant};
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
    let result =
        tune_trial::run(&menu, initial, || acquire(&menu, &mut first)).map_err(|e| match e {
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
    drop(menu.tray);
    if let Some(editor) = menu.editor {
        editor.finish();
    }
    if matches!(
        result,
        Err(ProbeError::Mode(crate::mode::Error::Restore { .. }))
    ) {
        confirm::recovery_warning();
    }
    result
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

//! Bounded native editor. It never opens HID handles, activates apps, runs
//! commands, registers autostart, or loads the production configuration.
use super::{
    confirm, console,
    settings_window::{self, Outcome},
    tray::{Event, Tray, single_instance},
};
use crate::settings_trial::{End, Error, Session, Summary};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, PathBuf, Prefix},
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const LIMIT: Duration = Duration::from_secs(300);

fn preview_path(create: bool) -> Result<PathBuf, Error> {
    let mut root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(Error::Location)?);
    let Some(Component::Prefix(prefix)) = root.components().next() else {
        return Err(Error::Location);
    };
    if !matches!(prefix.kind(), Prefix::Disk(_))
        || !root.is_absolute()
        || root.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(Error::Location);
    }
    for child in ["Glance", "Tests"] {
        root.push(child);
        if create
            && let Err(e) = fs::create_dir(&root)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(Error::Location);
        }
        let info = fs::symlink_metadata(&root).map_err(|_| Error::Location)?;
        if !info.is_dir() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(Error::Location);
        }
    }
    Ok(root.join("settings-preview.toml"))
}

pub(super) fn saved_lights() -> Result<crate::config::Lights, Error> {
    crate::settings_trial::saved_lights(&preview_path(false)?)
}

pub fn settings_test() -> Result<Summary, Error> {
    let _instance = single_instance().map_err(Error::Windows)?;
    if !confirm::confirm_settings() {
        return Err(Error::Cancelled);
    }
    let _guard = console::Guard::install().map_err(Error::Windows)?;
    let mut session = Session::start(preview_path(true)?)?;
    let tray = Tray::open_settings().map_err(Error::Windows)?;
    let deadline = Instant::now() + LIMIT;
    let stop = || console::interrupted() || tray.interrupted() || Instant::now() >= deadline;
    let interrupted = || {
        if Instant::now() >= deadline {
            End::Deadline
        } else {
            End::Interrupted
        }
    };
    let end = loop {
        if stop() {
            break interrupted();
        }
        let base = session.open()?;
        let outcome = settings_window::edit(&base, stop, |config| {
            if stop() {
                return Err("시험이 종료되어 저장하지 않았습니다.");
            }
            session.save(config)
        })
        .map_err(Error::Windows)?;
        match outcome {
            Outcome::Saved => {}
            Outcome::Cancelled { changed } => session.cancel(changed)?,
            Outcome::Interrupted => break interrupted(),
        }
        if stop() {
            break interrupted();
        }
        tray.set_editing(false).map_err(Error::Windows)?;
        let wait = deadline.saturating_duration_since(Instant::now());
        let event = tray.wait(wait).map_err(Error::Windows)?;
        if stop() {
            break interrupted();
        }
        match event {
            Event::Settings => tray.set_editing(true).map_err(Error::Windows)?,
            Event::Exit => break End::Exit,
            Event::Timeout => break End::Deadline,
            Event::Interrupted => break End::Interrupted,
            Event::Pause | Event::Resume => return Err(Error::State),
        }
    };
    session.finish(end)
}

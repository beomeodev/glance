//! The editor never opens HID handles, activates apps, runs
//! commands or registers autostart. Trials use a separate preview file.
use super::{
    confirm, console,
    instance_gate::{self, Entry, Kind},
    settings_window::{self, LightingMode, Outcome},
    tray::{Event, Tray},
};
use crate::{
    config::{Config, Lights},
    settings_trial::{End, Error, Session, Summary},
};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, PathBuf, Prefix},
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const LIMIT: Duration = Duration::from_secs(300);

fn settings_dir(children: &[&str], create: bool) -> Result<PathBuf, Error> {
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
    for child in children {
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
    Ok(root)
}

fn preview_path(create: bool) -> Result<PathBuf, Error> {
    Ok(settings_dir(&["Glance", "Tests"], create)?.join("settings-preview.toml"))
}

pub(super) fn saved_lights() -> Result<crate::config::Lights, Error> {
    crate::settings_trial::saved_lights(&preview_path(false)?)
}

pub fn settings_test() -> Result<Option<Summary>, Error> {
    let Entry::Owner(owner) = instance_gate::enter(Kind::Settings).map_err(Error::Windows)? else {
        return Ok(None);
    };
    if !confirm::confirm_settings() {
        return Err(Error::Cancelled);
    }
    let _guard = console::Guard::install().map_err(Error::Windows)?;
    let mut session = Session::start(preview_path(true)?)?;
    let tray =
        Tray::open_settings(owner.listen().map_err(Error::Windows)?).map_err(Error::Windows)?;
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
        let outcome = settings_window::edit(
            &base,
            stop,
            |config| {
                if stop() {
                    return Err("시험이 종료되어 저장하지 않았습니다.");
                }
                session.save(config)
            },
            || tray.show_requested(),
        )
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
            _ => return Err(Error::State),
        }
    };
    tray.finish().map_err(Error::Windows)?;
    session.finish(end).map(Some)
}

/// Worker owns the form and its local state. Only the file editor receives a Session.
/// It wakes only when requested. No device handle or UI pointer crosses threads.
pub(super) struct Editor {
    open: std::sync::mpsc::SyncSender<()>,
    done: std::sync::mpsc::Receiver<()>,
}

impl Editor {
    pub(super) fn start(tray: &Tray, deadline: Instant) -> Result<(Self, Lights), Error> {
        Self::persisted(tray, deadline, LightingMode::Trial)
    }

    pub(super) fn resident(tray: &Tray, deadline: Instant) -> Result<(Self, Lights), Error> {
        Self::persisted(tray, deadline, LightingMode::Resident)
    }

    fn persisted(
        tray: &Tray,
        deadline: Instant,
        mode: LightingMode,
    ) -> Result<(Self, Lights), Error> {
        let mut session = match mode {
            LightingMode::Trial => Session::start(preview_path(false)?)?,
            LightingMode::Resident => {
                let dir = super::login::app_dir().map_err(Error::Windows)?;
                Session::resident(dir.parent().ok_or(Error::Location)?.join("settings.toml"))?
            }
        };
        let lights = session.initial_lights()?;
        let present = matches!(mode, LightingMode::Resident).then(|| tray.resident_present());
        let editor = Self::spawn(tray, deadline, move |stop| {
            let base = session.open()?;
            let mut saved = None;
            let outcome = settings_window::lighting(
                mode,
                &base,
                stop,
                |next| {
                    if stop() {
                        return Err("Glance가 종료되어 저장하지 않았습니다.");
                    }
                    let lights = next.lights;
                    session.save(next)?;
                    saved = Some(lights);
                    Ok(())
                },
                || {
                    Ok(present
                        .as_ref()
                        .is_some_and(|flag| flag.swap(false, std::sync::atomic::Ordering::AcqRel)))
                },
            )
            .map_err(Error::Windows)?;
            Ok(match outcome {
                Outcome::Saved => Event::Saved(saved.ok_or(Error::State)?),
                Outcome::Cancelled { changed } => {
                    session.cancel(changed)?;
                    Event::Discarded
                }
                Outcome::Interrupted => Event::Interrupted,
            })
        })?;
        Ok((editor, lights))
    }

    // No Session, file handle or device access in the pilot editor. The tray
    // permits reopening only once the owner finishes processing this event.
    pub(super) fn pilot(tray: &Tray, deadline: Instant, lights: Lights) -> Result<Self, Error> {
        let mut base = Config {
            lights,
            start_at_login: false,
            ..Config::default()
        };
        Self::spawn(tray, deadline, move |stop| {
            let mut requested = None;
            let outcome = settings_window::pilot(&base, stop, |next| {
                if stop() {
                    return Err("시험이 종료되어 적용하지 않았습니다.");
                }
                requested = Some(next.lights.brightness_pct);
                Ok(())
            })
            .map_err(Error::Windows)?;
            Ok(match outcome {
                Outcome::Saved if !stop() => {
                    let value = requested.ok_or(Error::State)?;
                    base.lights.brightness_pct = value;
                    Event::Brightness(value)
                }
                Outcome::Cancelled { .. } => Event::Discarded,
                Outcome::Saved | Outcome::Interrupted => Event::Interrupted,
            })
        })
    }

    fn spawn(
        tray: &Tray,
        deadline: Instant,
        mut edit: impl FnMut(&dyn Fn() -> bool) -> Result<Event, Error> + Send + 'static,
    ) -> Result<Self, Error> {
        use std::sync::{atomic::Ordering, mpsc::sync_channel};
        let (events, stopped) = tray.editor_channel();
        let (open, requests) = sync_channel(1);
        let (finished, done) = sync_channel(1);
        std::thread::Builder::new()
            .spawn(move || {
                let stop = || {
                    stopped.load(Ordering::Acquire)
                        || console::interrupted()
                        || Instant::now() >= deadline
                };
                let work = || -> Result<(), Error> {
                    while requests.recv().is_ok() && !stop() {
                        let event = edit(&stop)?;
                        events.try_send(event).map_err(|_| Error::State)?;
                    }
                    Ok(())
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                    .unwrap_or(Err(Error::State));
                if let Err(error) = result
                    && events.try_send(Event::EditorFailed(error)).is_err()
                {
                    stopped.store(true, Ordering::Release);
                    super::tray::interrupt();
                }
                let _ = finished.try_send(());
            })
            .map_err(|_| Error::Windows(windows_sys::Win32::Foundation::ERROR_GEN_FAILURE))?;
        Ok(Self { open, done })
    }

    pub(super) fn show(&self) -> Result<(), u32> {
        self.open
            .try_send(())
            .map_err(|_| windows_sys::Win32::Foundation::ERROR_GEN_FAILURE)
    }

    // Only after the keyboard has been released and tray shutdown signalled.
    pub(super) fn finish(self) -> Result<(), u32> {
        use std::sync::mpsc::RecvTimeoutError;
        use windows_sys::Win32::Foundation::{ERROR_GEN_FAILURE, ERROR_TIMEOUT};
        drop(self.open);
        self.done
            .recv_timeout(Duration::from_millis(750))
            .map_err(|e| match e {
                RecvTimeoutError::Timeout => ERROR_TIMEOUT,
                RecvTimeoutError::Disconnected => ERROR_GEN_FAILURE,
            })
    }
}

//! Shared exclusive access checks. Only confirmed device
//! trials can attempt a software mode transition.
mod tray;
pub(super) use tray::run_resident;
pub use tray::{
    desk_trial, mix_trial, pilot_trial, stability_trial, startup_check_request, tray_trial,
    tune_trial,
};

use super::{
    Endpoint, Snapshot, Stage, capabilities, confirm, conflict, console, event_guide::Guide,
    events, ime_guide::ImeGuide, io, snapshot,
};
use crate::{
    bragi::REPORT_LEN,
    events::KeyTrial,
    ime_trial, light_trial, mode,
    probe::{self, BUDGET_MS, Transport},
    properties::{Clearance, candidate},
};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE, GetLastError, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    },
};

#[derive(Debug)]
pub enum ProbeError {
    Enumeration(Stage, u32),
    Reenumeration(Stage, u32),
    Descriptor,
    Controller(Clearance),
    ExclusiveOpen(u32),
    InputOpen(u32),
    InputCaps(u32),
    Guide(u32),
    ForegroundObserver(u32),
    Capture(events::Error),
    Recheck(u32),
    DeviceChanged,
    WinKeyDownAtStart,
    PilotReport(std::io::ErrorKind),
    Query(probe::Error<io::Error>),
    Cancelled,
    ConsoleGuard(u32),
    Mode(mode::Error<io::Error>),
    Lighting(light_trial::Error<io::Error>),
    Ime(ime_trial::Error<io::Error>),
    Bolt(super::BoltError),
    Status(crate::status_trial::Error<io::Error>),
    Settings(crate::settings_trial::Error),
    NoContrast,
    Sampling,
    Page(super::browser_page::Error),
    Browser(super::scroll_target::Error),
    Tray(super::tray_pixels::Failure),
    Accessibility(super::tray_access::Failure),
    IconTimeout,
    IconChanged,
    IconUnclear,
}

fn checked_snapshot(held: Option<(&Endpoint, &OwnedHandle)>) -> Result<Snapshot, ProbeError> {
    let view = snapshot(held).map_err(|(stage, code)| {
        if held.is_some() {
            ProbeError::Reenumeration(stage, code)
        } else {
            ProbeError::Enumeration(stage, code)
        }
    })?;
    if !candidate(&view.collections)
        || view.commands.len() != 1
        || view.inputs.len() != 1
        || view.commands[0].container != view.inputs[0].container
    {
        return Err(ProbeError::Descriptor);
    }
    let status = conflict::scan();
    if status != Clearance::Clear {
        return Err(ProbeError::Controller(status));
    }
    Ok(view)
}

/// A successful preflight is never cached or used as a grant for a later process.
pub fn preflight() -> Result<(), ProbeError> {
    checked_snapshot(None).map(drop)
}

fn exclusive(endpoint: &Endpoint) -> Result<OwnedHandle, ProbeError> {
    // SAFETY: device_path built a NUL-terminated UTF-16 path. Never change
    // sharing flags or try another interface when the command path is busy.
    let handle = unsafe {
        let raw = CreateFileW(
            endpoint.path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            null_mut(),
        );
        if raw == INVALID_HANDLE_VALUE {
            return Err(ProbeError::ExclusiveOpen(GetLastError()));
        }
        OwnedHandle::from_raw_handle(raw)
    };
    // capabilities also rechecks VID and PID on this exact handle.
    let caps = capabilities(&handle).map_err(ProbeError::Recheck)?;
    if (caps.UsagePage, caps.Usage) != (0xff42, 1)
        || usize::from(caps.InputReportByteLength) != REPORT_LEN
        || usize::from(caps.OutputReportByteLength) != REPORT_LEN
    {
        return Err(ProbeError::DeviceChanged);
    }
    Ok(handle)
}

fn open_input(endpoint: &Endpoint) -> Result<OwnedHandle, ProbeError> {
    // SAFETY: this terminated path belongs to the same uniquely matched
    // device as the held command endpoint. Never fall back to a keyboard TLC.
    let handle = unsafe {
        let raw = CreateFileW(
            endpoint.path.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            null_mut(),
        );
        if raw == INVALID_HANDLE_VALUE {
            return Err(ProbeError::InputOpen(GetLastError()));
        }
        OwnedHandle::from_raw_handle(raw)
    };
    let caps = capabilities(&handle).map_err(ProbeError::InputCaps)?;
    if (caps.UsagePage, caps.Usage) != (0xff42, 2)
        || usize::from(caps.InputReportByteLength) != crate::events::REPORT_LEN
        || caps.OutputReportByteLength != 0
    {
        return Err(ProbeError::DeviceChanged);
    }
    Ok(handle)
}

struct Command {
    handle: io::Session,
    start: Instant,
}

impl Transport for Command {
    type Error = io::Error;
    fn elapsed_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn clearance(&self) -> Clearance {
        mode::Transport::clearance(self)
    }
    fn exchange(&mut self, request: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], Self::Error> {
        io::exchange(
            &mut self.handle,
            request,
            self.start + Duration::from_millis(BUDGET_MS),
        )
    }
}

impl mode::Transport for Command {
    type Error = io::Error;
    fn now_ms(&self) -> u64 {
        self.elapsed_ms()
    }
    fn clearance(&self) -> Clearance {
        let status = conflict::scan();
        if console::interrupted() {
            Clearance::Unknown
        } else {
            status
        }
    }
    fn exchange_until(
        &mut self,
        request: &[u8; REPORT_LEN],
        deadline_ms: u64,
    ) -> Result<[u8; REPORT_LEN], Self::Error> {
        io::exchange(
            &mut self.handle,
            request,
            self.start + Duration::from_millis(deadline_ms),
        )
    }
}

impl light_trial::Display for Command {
    fn wait_ms(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

fn open_command() -> Result<(Snapshot, Command), ProbeError> {
    let before = checked_snapshot(None)?;
    let handle = exclusive(&before.commands[0])?;
    // Re-enumerate with the handle held. Stop on replug, duplicate, access
    // failure, or a different container even when the VID/PID stayed the same.
    let after = checked_snapshot(Some((&before.commands[0], &handle)))?;
    if before.commands != after.commands || before.inputs != after.inputs {
        return Err(ProbeError::DeviceChanged);
    }
    let command = Command {
        handle: io::Session::new(handle),
        start: Instant::now(),
    };
    Ok((after, command))
}

pub fn properties() -> Result<probe::Info, ProbeError> {
    let (view, mut command) = open_command()?;
    probe::run(&view.collections, &mut command).map_err(ProbeError::Query)
}

pub fn mode_trial() -> Result<mode::Outcome, ProbeError> {
    trial(confirm::confirm_round_trip(), |io, _| {
        mode::round_trip(io).map_err(ProbeError::Mode)
    })
}

pub fn light_trial() -> Result<(), ProbeError> {
    trial(confirm::confirm_lighting(), |io, _| {
        light_trial::run(io).map_err(lighting_error)
    })
}

fn lighting_error(error: light_trial::Error<io::Error>) -> ProbeError {
    match error {
        light_trial::Error::Mode(reason) => ProbeError::Mode(reason),
        reason => ProbeError::Lighting(reason),
    }
}

impl light_trial::HoldGuide for Guide {
    fn begin(&self) -> bool {
        Guide::begin(self).is_some()
    }

    fn cancelled(&self) -> bool {
        console::interrupted() || Guide::cancelled(self)
    }
}

pub fn hold_trial(check_mode: bool) -> Result<light_trial::Hold, ProbeError> {
    trial(confirm::confirm_hold(check_mode), |io, _| {
        let guide = Guide::start_hold().map_err(ProbeError::Guide)?;
        if guide.cancelled() {
            return Err(ProbeError::Cancelled);
        }
        if check_mode {
            light_trial::hold_with_checks(io, &guide)
        } else {
            light_trial::hold(io, &guide)
        }
        .map_err(lighting_error)
    })
}

impl ime_trial::Guide for ImeGuide {
    fn begin(&self) -> bool {
        ImeGuide::begin(self)
    }

    fn cancelled(&self) -> bool {
        console::interrupted() || ImeGuide::cancelled(self)
    }

    fn language(&self) -> crate::lights::Language {
        ImeGuide::language(self)
    }

    fn wait_ms(&self, ms: u64) {
        ImeGuide::wait_ms(self, ms)
    }
}

pub fn ime_trial() -> Result<(ime_trial::Summary, ime_trial::Trace), ProbeError> {
    trial(confirm::confirm_ime(), |io, _| {
        let guide = ImeGuide::start().map_err(ProbeError::Guide)?;
        if guide.cancelled() {
            return Err(ProbeError::Cancelled);
        }
        let summary = ime_trial::run(io, &guide).map_err(|error| match error {
            ime_trial::Error::Mode(reason) => ProbeError::Mode(reason),
            reason => ProbeError::Ime(reason),
        })?;
        Ok((summary, guide.trace()))
    })
}

pub fn focus_trial() -> Result<crate::focus_trial::Summary, ProbeError> {
    use crate::{focus_trial, light_trial::HoldGuide, status_trial};
    if !confirm::confirm_focus() {
        return Err(ProbeError::Cancelled);
    }
    let _guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    preflight()?;
    let guide = super::focus_guide::Guide::open()?;
    if guide.cancelled() {
        return Err(ProbeError::Cancelled);
    }
    let result = confirmed_trial(|io, _| {
        focus_trial::run(io, &guide).map_err(|error| match error {
            status_trial::Error::Mode(reason) => ProbeError::Mode(reason),
            reason => ProbeError::Status(reason),
        })
    });
    if let Some(error) = guide.fault() {
        eprintln!("Tray comparison stopped: {error:?}");
    }
    result
}

fn sample_gauges() -> Result<[Option<f64>; 3], ProbeError> {
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let sampler = super::status_metrics::Sampler::start();
            std::thread::sleep(Duration::from_secs(3));
            let _ = send.send(sampler.finish());
        })
        .map_err(|_| ProbeError::Sampling)?;
    recv.recv_timeout(Duration::from_secs(10))
        .map_err(|_| ProbeError::Sampling)
}

pub fn apply_trial() -> Result<crate::apply_trial::Summary, ProbeError> {
    use crate::{apply_trial, status_trial};
    let _instance = super::tray::single_instance().map_err(ProbeError::Guide)?;
    if !confirm::confirm_apply() {
        return Err(ProbeError::Cancelled);
    }
    let _guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    let lights = super::settings::saved_lights().map_err(ProbeError::Settings)?;
    preflight()?;
    let gauges = sample_gauges()?;
    if console::interrupted() {
        return Err(ProbeError::Cancelled);
    }
    let guide = Guide::start_apply(lights).map_err(ProbeError::Guide)?;
    let preview = apply_trial::Preview::prepare(lights, gauges, guide.locks())
        .ok_or(ProbeError::NoContrast)?;
    if guide.cancelled() || console::interrupted() {
        return Err(ProbeError::Cancelled);
    }
    confirmed_trial(|io, _| {
        apply_trial::run(io, &guide, &preview).map_err(|error| match error {
            status_trial::Error::Mode(reason) => ProbeError::Mode(reason),
            reason => ProbeError::Status(reason),
        })
    })
}

/// Obtain both snapshots before opening the keyboard. A slow performance
/// provider cannot delay Hardware restoration or leave an HID handle open.
pub fn status_trial() -> Result<crate::status_trial::Summary, ProbeError> {
    use super::bolt_probe;
    use crate::status_trial;
    bolt_probe::clear_before_prompt().map_err(ProbeError::Bolt)?;
    if !confirm::confirm_status() {
        return Err(ProbeError::Cancelled);
    }
    let _guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    preflight()?;
    let gauges = sample_gauges()?;
    if console::interrupted() {
        return Err(ProbeError::Cancelled);
    }
    let power = bolt_probe::power_snapshot().map_err(ProbeError::Bolt)?;
    if console::interrupted() {
        return Err(ProbeError::Cancelled);
    }
    confirmed_trial(|io, _| {
        let guide = Guide::start_status().map_err(ProbeError::Guide)?;
        if guide.cancelled() {
            return Err(ProbeError::Cancelled);
        }
        status_trial::run(io, &guide, power, gauges, guide.locks()).map_err(|error| match error {
            status_trial::Error::Mode(reason) => ProbeError::Mode(reason),
            reason => ProbeError::Status(reason),
        })
    })
}

struct Live {
    guide: Guide,
    meter: super::status_metrics::LiveMeter,
}

impl light_trial::HoldGuide for Live {
    fn begin(&self) -> bool {
        self.guide.begin().is_some()
    }
    fn cancelled(&self) -> bool {
        console::interrupted() || self.guide.cancelled()
    }
}

impl crate::live_trial::Observer for Live {
    fn locks(&self) -> crate::lights::Locks {
        self.guide.live_locks()
    }
    fn last_input(&self) -> Option<crate::live_trial::Input> {
        use windows_sys::Win32::{
            System::SystemInformation::GetTickCount,
            UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
        };
        let mut data = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: the struct has the documented size and is live throughout.
        // Both times are in the same wrapping Windows millisecond domain.
        unsafe {
            if GetLastInputInfo(&mut data) == 0 {
                return None;
            }
            Some(crate::live_trial::Input {
                tick: data.dwTime,
                now: GetTickCount(),
            })
        }
    }
    fn metrics(&self) -> Option<[Option<f64>; 3]> {
        self.meter.latest()
    }
    fn show(&self, stage: crate::live_trial::Stage) {
        self.guide.show_live(stage);
    }
    fn wait(&self, ms: u64) {
        self.guide.wait_live(ms);
    }
}

pub fn live_trial() -> Result<crate::live_trial::Summary, ProbeError> {
    use super::{bolt_probe, status_metrics::LiveMeter};
    use crate::{live_trial, status_trial};
    bolt_probe::clear_before_prompt().map_err(ProbeError::Bolt)?;
    if !confirm::confirm_live() {
        return Err(ProbeError::Cancelled);
    }
    let _guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    preflight()?;
    let (meter, gauges) = LiveMeter::start().ok_or(ProbeError::Sampling)?;
    if console::interrupted() {
        return Err(ProbeError::Cancelled);
    }
    let power = bolt_probe::power_snapshot().map_err(ProbeError::Bolt)?;
    if console::interrupted() {
        return Err(ProbeError::Cancelled);
    }
    confirmed_trial(|io, _| {
        let guide = Guide::start_live().map_err(ProbeError::Guide)?;
        let initial = guide.locks();
        if guide.cancelled() || [initial.caps, initial.num, initial.scroll].contains(&None) {
            return Err(ProbeError::Cancelled);
        }
        let gauges = meter.latest().unwrap_or(gauges);
        let live = Live { guide, meter };
        live_trial::run(io, &live, power, gauges, initial).map_err(|error| match error {
            status_trial::Error::Mode(reason) => ProbeError::Mode(reason),
            reason => ProbeError::Status(reason),
        })
    })
}

pub fn key_trial(kind: KeyTrial) -> Result<crate::key_trial::Summary, ProbeError> {
    let approved = match kind {
        KeyTrial::Keys => confirm::confirm_keys(),
        KeyTrial::Apps => confirm::confirm_apps(),
        KeyTrial::Shortcuts => confirm::confirm_shortcuts(),
        KeyTrial::Terminal => confirm::confirm_terminal(),
    };
    if !approved {
        return Err(ProbeError::Cancelled);
    }
    let _guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    preflight()?;
    let apps = (kind == KeyTrial::Apps).then(super::key_apps::Apps::prepare);
    let guide = super::key_guide::Guide::open(kind).map_err(ProbeError::Guide)?;
    // Windows may decline the initial foreground request. Let the user
    // click the guide before acquiring either of the two HID handles.
    let until = Instant::now() + Duration::from_secs(15);
    while !guide.active() {
        if !guide.poll() || guide.finished() || console::interrupted() || Instant::now() >= until {
            return Err(ProbeError::Cancelled);
        }
        guide.show(crate::key_trial::View {
            kind,
            away: true,
            ..Default::default()
        });
        std::thread::sleep(Duration::from_millis(50));
    }
    guide.show(crate::key_trial::View {
        kind,
        ..Default::default()
    });
    // Register the passive observer before any HID mode transition.
    let mut observer = (kind == KeyTrial::Terminal)
        .then(super::key_apps::ForegroundObserver::start)
        .transpose()
        .map_err(ProbeError::ForegroundObserver)?;
    let mut trial = crate::key_trial::Trial::new(kind);
    confirmed_trial(|io, view| {
        let input = open_input(&view.inputs[0])?;
        crate::key_trial::run(
            io,
            || !guide.poll() || !guide.active() || guide.finished() || console::interrupted(),
            || {
                super::key_input::capture(
                    &input,
                    &guide,
                    &mut trial,
                    apps.as_ref(),
                    observer.as_mut(),
                )
            },
        )
        .map_err(ProbeError::Mode)?
        .map_err(ProbeError::Capture)
    })
}

pub fn event_trial() -> Result<crate::events::Summary, ProbeError> {
    trial(confirm::confirm_events(), |io, view| {
        let input = open_input(&view.inputs[0])?;
        let guide = Guide::start().map_err(ProbeError::Guide)?;
        if guide.cancelled() {
            return Err(ProbeError::Cancelled);
        }
        // Preserve capture errors until after SET hardware and its readback.
        mode::with_software_unless_cancelled(
            io,
            || guide.cancelled(),
            |_| {
                let start = guide.begin().ok_or(events::Error::Cancelled)?;
                events::capture(&input, start, || guide.cancelled())
            },
        )
        .map_err(ProbeError::Mode)?
        .map_err(ProbeError::Capture)
    })
}

fn trial<R>(
    approved: bool,
    exercise: impl FnOnce(&mut Command, &Snapshot) -> Result<R, ProbeError>,
) -> Result<R, ProbeError> {
    if !approved {
        return Err(ProbeError::Cancelled);
    }
    let _guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    confirmed_trial(exercise)
}

fn confirmed_trial<R>(
    exercise: impl FnOnce(&mut Command, &Snapshot) -> Result<R, ProbeError>,
) -> Result<R, ProbeError> {
    let (view, mut command) = open_command()?;
    // Repeat all of B on the very same handle. No GUI, logging or user input
    // is allowed to hold the trial open during the mode switch.
    probe::run(&view.collections, &mut command).map_err(ProbeError::Query)?;
    let result = exercise(&mut command, &view);
    drop(command);
    if matches!(&result, Err(ProbeError::Mode(mode::Error::Restore { .. }))) {
        confirm::recovery_warning();
    }
    result
}

pub fn recover() -> Result<mode::Outcome, ProbeError> {
    if !confirm::confirm_recovery() {
        return Err(ProbeError::Cancelled);
    }
    // Recovery requires the same identity, exclusivity and PID checks but
    // cannot depend on optional firmware/layout queries in software mode.
    let (_, mut command) = open_command()?;
    mode::recover(&mut command).map_err(ProbeError::Mode)
}

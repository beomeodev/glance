//! Shared device owner for the resident, brightness and stability runs.
//! Mouse actions, pause and resume remain optional.
use super::{
    LiveMeter, Menu, Power, ProbeError, Sample, Tray, acquire, bolt_probe, confirm, console,
    desk_trial, finish, settings, single_instance,
};
use crate::windows::instance_gate::Owner;
use crate::{
    light_trial::HoldGuide,
    pilot_metrics::{self, Meter, StabilityMeter, StabilitySummary},
    pilot_trial::{
        Actions, SECONDS, Summary,
        record::{self, Record},
    },
    windows::{
        BoltError,
        bolt_probe::{PilotIdentity, PilotListener, PilotReservation, PilotSession},
        desktop::win_down_detected,
        mix::PilotAudio,
        report_write_attempts,
    },
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Results {
    generation: Cell<usize>,
    counts: Cell<Actions>,
    setup_notices: Cell<usize>,
    resources: Cell<pilot_metrics::Summary>,
    settled: Cell<StabilitySummary>,
    armed: Cell<bool>,
    action_error: OnceCell<String>,
    lifecycle: RefCell<Option<String>>,
}

impl Results {
    fn begin_session(&self, generation: usize) {
        // Do not attribute a previous return to a failed reacquisition.
        self.generation.set(generation);
        self.armed.set(false);
        self.lifecycle.take();
    }

    // check() can consume the worker error before finish(). Keep the first
    // action failure even if a device return error takes precedence.
    fn action_failed(&self, error: BoltError) -> ProbeError {
        if let Some(detail) = action_detail(&error) {
            let _ = self.action_error.set(detail);
        }
        ProbeError::Bolt(error)
    }
}

struct Sources<'a> {
    power: Power,
    gauges: Sample,
    meter: LiveMeter,
    resources: RefCell<Option<Meter>>,
    steady: RefCell<Option<StabilityMeter>>,
    audio: PilotAudio,
    actions_enabled: bool,
    resident: bool,
    changes: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    listener: PilotListener<'a>,
    result: &'a Results,
}

impl desk_trial::Sources for Sources<'_> {
    type Error = ProbeError;
    fn initial(&self) -> (Power, Sample) {
        (self.power, self.gauges)
    }

    fn topology_changed(&self) -> bool {
        self.changes
            .as_ref()
            .is_some_and(|flag| flag.swap(false, std::sync::atomic::Ordering::AcqRel))
    }

    fn desktop(&self) -> Option<desk_trial::Desktop> {
        self.resident.then(crate::windows::resident::desktop)
    }

    fn metrics(&self) -> Option<Sample> {
        if let Some(meter) = self.resources.borrow_mut().as_mut() {
            meter.sample();
        }
        self.meter.latest()
    }

    fn arm(&self) {
        if !self.result.armed.replace(true) && self.resident {
            crate::windows::resident::first_frame();
            if !self.result.settled.get().complete() {
                // At most one finished observation. Failure to gather optional
                // statistics cannot interfere with normal mouse operation.
                self.steady.replace(StabilityMeter::start().ok());
            }
        }
        self.resources.borrow_mut().get_or_insert_with(Meter::start);
        if self.actions_enabled {
            self.audio.arm();
        }
    }

    fn suspend(&self) {
        self.audio.suspend();
    }

    fn disarm(&self) {
        self.audio.disarm();
        if let Some(meter) = self.steady.borrow().as_ref() {
            meter.request_stop();
        }
        if self.resident {
            crate::windows::resident::stop_calibration();
        }
        if let Some(meter) = self.resources.take() {
            let mut resources = self.result.resources.get();
            resources.merge(meter.finish());
            self.result.resources.set(resources);
        }
    }

    fn check(&self) -> Result<(), Self::Error> {
        bolt_probe::check_controller().map_err(ProbeError::Bolt)?;
        self.audio
            .check()
            .map_err(|error| self.result.action_failed(error))
    }

    fn finish(self) -> Result<(), Self::Error> {
        // Always release the mouse, even if the audio worker encountered an
        // error or the K100 transaction failed before it could reach disarm.
        self.audio.disarm();
        drop(self.meter);
        let released = self.listener.finish();
        let counts = self
            .audio
            .finish()
            .map_err(|error| self.result.action_failed(error));
        if let Some(meter) = self.steady.take() {
            let sample = meter.finish();
            if sample.observed() >= self.result.settled.get().observed() {
                self.result.settled.set(sample);
            }
        }
        released.map_err(ProbeError::Bolt)?;
        let mut total = self.result.counts.get();
        total.merge(counts?);
        self.result.counts.set(total);
        Ok(())
    }
}

pub fn pilot_trial() -> Result<Summary, ProbeError> {
    let _instance = single_instance().map_err(ProbeError::Guide)?;
    bolt_probe::clear_before_prompt().map_err(ProbeError::Bolt)?;
    if !confirm::confirm_pilot() {
        return Err(ProbeError::Cancelled);
    }
    // Keep the tray mutex across both file replacements. No disk writes
    // while the devices are in use or awaiting cleanup.
    let record = std::env::current_exe().and_then(|exe| Record::begin(&exe))
        .map_err(|error| {
            eprintln!("Cannot update Glance-Pilot.txt. Test stopped before device control. Ignore any previous file.");
            ProbeError::PilotReport(error.kind())
        })?;
    let results = Results::default();
    let result = if win_down_detected() {
        Err(ProbeError::WinKeyDownAtStart)
    } else {
        run(&results, None)
    };
    let win_down = match &result {
        Ok(report) => report.win_down_at_end,
        Err(_) => win_down_detected(),
    };
    if win_down {
        eprintln!(
            "Win key down detected at exit. Release the Win key and check normal typing before another test."
        );
    }
    let outcome = result
        .as_ref()
        .map_err(|error| (results.failure(error), win_down));
    if record.finish(outcome, report_write_attempts()).is_ok() {
        println!("Pilot report saved beside Glance-Recover.cmd in Glance-Pilot.txt");
    } else {
        eprintln!("Glance-Pilot.txt is incomplete. Use the console result.");
    }
    result
}

impl Results {
    pub(super) fn failure(self, error: &ProbeError) -> String {
        // Arming requires a K100 frame ACK. desk_trial propagates a failed
        // hardware return before any Bolt error from that session.
        let hardware_verified = self.armed.get() && matches!(error, ProbeError::Bolt(_));
        let mut reason = record::failure_details(
            stop_reason(error),
            self.action_error.into_inner(),
            self.lifecycle.into_inner(),
            hardware_verified,
        );
        let generation = self.generation.get();
        if generation > 1 {
            reason = format!(
                "session={generation} previous verified pauses={}\n{reason}",
                generation - 1
            );
        }
        reason
    }
}

// Only fixed action stages and numeric result codes are safe to persist.
fn action_detail(error: &BoltError) -> Option<String> {
    match error {
        BoltError::Desktop(stage) => Some(format!("Taskbar Show Desktop | {stage:?}")),
        BoltError::Audio(stage) => Some(format!("Volume | {stage:?}")),
        BoltError::VolumeBar(code) => Some(format!("Volume bar | code={code}")),
        _ => None,
    }
}

// Never log the full ProbeError or BoltError, which can carry device data.
fn stop_reason(error: &ProbeError) -> String {
    use crate::mode;
    match error {
        ProbeError::WinKeyDownAtStart => "Win key down detected before device control",
        ProbeError::Mode(mode::Error::Restore { .. }) => "K100 hardware return unverified",
        ProbeError::Mode(mode::Error::IdleReadback(_)) => "K100 readback failed, hardware returned",
        ProbeError::Mode(_) => "K100 mode",
        // Only the initial, read-only prepare() can surface Partial here.
        // Cleanup failures are contained in the temporary session's outcome.
        ProbeError::Bolt(BoltError::Partial(report, _)) => {
            return crate::pilot_trial::record::mx_setup_failure(
                report.pairing.requests(),
                report.mouse.as_ref(),
            );
        }
        ProbeError::Bolt(BoltError::Controller(blockers)) => {
            return format!("Bolt controller check | {blockers}");
        }
        ProbeError::Bolt(BoltError::Changed) => "Bolt or MX identity check failed",
        ProbeError::Bolt(BoltError::Cancelled) => "MX session cancelled",
        ProbeError::Bolt(BoltError::Deadline) => "MX session deadline",
        ProbeError::Bolt(BoltError::RequestCount) => "MX request count mismatch",
        ProbeError::Bolt(error) => {
            if let Some(open) = error.open_failure() {
                let mut text = open.diagnostic();
                if open.busy() {
                    text.push_str(" | ");
                    text.push_str(&crate::windows::conflict::bolt_busy_context());
                }
                return text;
            }
            return action_detail(error).unwrap_or_else(|| "MX session".into());
        }
        ProbeError::Cancelled => "Cancelled",
        ProbeError::DeviceChanged => "K100 identity changed",
        ProbeError::Settings(_) => "Settings",
        ProbeError::Sampling => "Sampling",
        _ => "Device or tray session",
    }
    .into()
}

pub(super) fn run(
    result: &Results,
    plan: Option<&super::stability::Plan>,
) -> Result<Summary, ProbeError> {
    let _guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    session(result, plan, None)
}

pub(in crate::windows) fn run_resident(
    owner: &Owner,
) -> Result<(Summary, StabilitySummary), (ProbeError, String)> {
    let results = Results::default();
    session(&results, None, Some(owner))
        .map(|summary| (summary, results.settled.get()))
        .map_err(|e| {
            let reason = results.failure(&e);
            (e, reason)
        })
}

fn session(
    result: &Results,
    plan: Option<&super::stability::Plan>,
    owner: Option<&Owner>,
) -> Result<Summary, ProbeError> {
    super::super::preflight()?;
    let resident = owner.is_some();
    let mut reserved = Some(
        if resident {
            PilotReservation::resident()
        } else {
            PilotReservation::reserve()
        }
        .map_err(ProbeError::Bolt)?,
    );
    if console::interrupted() {
        return Err(ProbeError::Cancelled);
    }
    if win_down_detected() {
        return Err(ProbeError::WinKeyDownAtStart);
    }
    if !resident {
        println!("Bolt access | exclusive short + long | no HID reports sent");
    }
    let meter_for_run = if resident {
        LiveMeter::resident
    } else if plan.is_some() {
        LiveMeter::stability
    } else {
        LiveMeter::pilot
    };
    let mut live = Some(meter_for_run().ok_or(ProbeError::Sampling)?);
    let (tray, duration) = if let Some(owner) = owner {
        (
            Tray::open_resident(owner.listen().map_err(ProbeError::Guide)?),
            crate::resident::LIFETIME,
        )
    } else if plan.is_some() {
        (
            Tray::open_stability(),
            Duration::from_secs(crate::stability::LIMIT_SECS),
        )
    } else {
        (Tray::open_pilot(), Duration::from_secs(SECONDS))
    };
    let tray = tray.map_err(ProbeError::Guide)?;
    let end = Instant::now() + duration;
    let (editor, initial) = if resident {
        let (editor, lights) =
            settings::Editor::resident(&tray, end).map_err(ProbeError::Settings)?;
        (Some(editor), lights)
    } else {
        let initial = settings::saved_lights().map_err(ProbeError::Settings)?;
        let editor = if plan.is_some() {
            None
        } else {
            Some(settings::Editor::pilot(&tray, end, initial).map_err(ProbeError::Settings)?)
        };
        (editor, initial)
    };
    let menu = Menu { tray, end, editor };
    let mut keyboard = None;
    let mut identity = PilotIdentity::default();
    let prepare = |generation| {
        result.begin_session(generation);
        if menu.cancelled() {
            return Err(ProbeError::Cancelled);
        }
        let (events, stopped) = menu
            .tray
            .pilot_channel()
            .map_err(|_| ProbeError::Cancelled)?;
        // Drop the previous sampler during pause. Wait for a full fresh
        // sampling interval before opening any handles on resume.
        let (meter, first) = live
            .take()
            .or_else(meter_for_run)
            .ok_or(ProbeError::Sampling)?;
        if menu.cancelled() {
            return Err(ProbeError::Cancelled);
        }
        if win_down_detected() {
            return Err(ProbeError::WinKeyDownAtStart);
        }
        let reservation = match reserved.take() {
            Some(initial) => initial,
            None => PilotReservation::resume(&identity).map_err(ProbeError::Bolt)?,
        };
        let (audio, clicks) = PilotAudio::start(end, stopped.clone()).map_err(ProbeError::Bolt)?;
        // Keep both Bolt handles while checking K100 properties. Do not change
        // mode until diversion is verified and the passive reader is ready.
        bolt_probe::check_controller().map_err(ProbeError::Bolt)?;
        let command = acquire(&menu, &mut keyboard)?;
        if menu.cancelled() {
            return Err(ProbeError::Cancelled);
        }
        let (power, listener) = PilotListener::start(
            reservation,
            end,
            PilotSession {
                identity: &mut identity,
                resident,
                generation,
                stopped,
            },
            events,
            clicks,
            &result.lifecycle,
        )
        .map_err(ProbeError::Bolt)?;
        result
            .setup_notices
            .set(result.setup_notices.get() + listener.setup_notices);
        let gauges = meter.latest().unwrap_or(first);
        Ok((
            command,
            Sources {
                power,
                gauges,
                meter,
                resources: RefCell::default(),
                steady: RefCell::default(),
                audio,
                actions_enabled: plan.is_none(),
                changes: resident.then(|| menu.tray.device_changes()),
                resident,
                listener,
                result,
            },
        ))
    };
    let run = match plan {
        Some(plan) => desk_trial::run(&plan.guide(&menu), initial, prepare),
        None => desk_trial::run(&menu, initial, prepare),
    };
    let desk = finish(menu, run)?;
    if resident && desk.hardware_early() {
        return Err(ProbeError::DeviceChanged);
    }
    Ok(Summary {
        require_brightness: plan.is_none() && !resident,
        desk,
        actions: result.counts.get(),
        setup_notices: result.setup_notices.get(),
        resources: result.resources.get(),
        win_down_at_end: win_down_detected(),
    })
}

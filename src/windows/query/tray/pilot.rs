//! One foreground-independent, time-limited tray run. Neither inactivity
//! nor a particular sequence of user actions is required for completion.
use super::{
    LiveMeter, Menu, Power, ProbeError, Sample, Tray, acquire, bolt_probe, confirm, console,
    desk_trial, finish, settings, single_instance,
};
use crate::{
    light_trial::HoldGuide,
    pilot_metrics::{self, Meter},
    pilot_trial::{SECONDS, Summary, record::Record},
    windows::{
        BoltError, bolt_probe::PilotListener, desktop::win_down_detected, mix::PilotAudio,
        report_write_attempts,
    },
};
use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Results {
    counts: Cell<[usize; 3]>,
    setup_notices: Cell<usize>,
    resources: Cell<pilot_metrics::Summary>,
}

struct Sources<'a> {
    power: Power,
    gauges: Sample,
    meter: LiveMeter,
    resources: RefCell<Option<Meter>>,
    audio: PilotAudio,
    listener: PilotListener,
    result: &'a Results,
}

impl desk_trial::Sources for Sources<'_> {
    type Error = ProbeError;
    fn initial(&self) -> (Power, Sample) {
        (self.power, self.gauges)
    }

    fn metrics(&self) -> Option<Sample> {
        if let Some(meter) = self.resources.borrow_mut().as_mut() {
            meter.sample();
        }
        self.meter.latest()
    }

    fn arm(&self) {
        self.resources.borrow_mut().get_or_insert_with(Meter::start);
        self.audio.arm();
    }

    fn suspend(&self) {
        self.audio.suspend();
    }

    fn disarm(&self) {
        self.audio.disarm();
        if let Some(meter) = self.resources.take() {
            self.result.resources.set(meter.finish());
        }
    }

    fn check(&self) -> Result<(), Self::Error> {
        bolt_probe::check_controller().map_err(ProbeError::Bolt)?;
        self.audio.check().map_err(ProbeError::Bolt)
    }

    fn finish(self) -> Result<(), Self::Error> {
        // Always release the mouse, even if the audio worker encountered an
        // error or the K100 transaction failed before it could reach disarm.
        self.audio.disarm();
        drop(self.meter);
        let released = self.listener.finish();
        let counts = self.audio.finish();
        released.map_err(ProbeError::Bolt)?;
        self.result.counts.set(counts.map_err(ProbeError::Bolt)?);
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
    let result = if win_down_detected() {
        Err(ProbeError::WinKeyDownAtStart)
    } else {
        run()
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
        .map_err(|error| (stop_reason(error), win_down));
    if record.finish(outcome, report_write_attempts()).is_ok() {
        println!("Pilot report saved beside Glance-Recover.cmd in Glance-Pilot.txt");
    } else {
        eprintln!("Glance-Pilot.txt is incomplete. Use the console result.");
    }
    result
}

// Keep the local file independent of the debug representation of device errors.
fn stop_reason(error: &ProbeError) -> String {
    use crate::mode;
    match error {
        ProbeError::WinKeyDownAtStart => "Win key down detected before device control",
        ProbeError::Mode(mode::Error::Restore { .. }) => "K100 hardware return unverified",
        ProbeError::Mode(mode::Error::IdleReadback(_)) => "K100 readback failed, hardware returned",
        ProbeError::Mode(_) => "K100 mode",
        ProbeError::Bolt(BoltError::Desktop(_)) => "Shell desktop toggle",
        ProbeError::Bolt(BoltError::Audio(_) | BoltError::VolumeBar(_)) => "Volume",
        // Only the initial, read-only prepare() can surface Partial here.
        // Cleanup failures are contained in the temporary session's outcome.
        ProbeError::Bolt(BoltError::Partial(report, _)) => {
            return crate::pilot_trial::record::mx_setup_failure(
                report.pairing.requests(),
                report.mouse.as_ref(),
            );
        }
        ProbeError::Bolt(_) => "MX session",
        ProbeError::Cancelled => "Cancelled",
        ProbeError::Settings(_) => "Settings",
        ProbeError::Sampling => "Sampling",
        _ => "Device or tray session",
    }
    .into()
}

fn run() -> Result<Summary, ProbeError> {
    let _guard = console::Guard::install().map_err(ProbeError::ConsoleGuard)?;
    super::super::preflight()?;
    let initial = settings::saved_lights().map_err(ProbeError::Settings)?;
    let mut live = Some(LiveMeter::pilot().ok_or(ProbeError::Sampling)?);
    let tray = Tray::open_pilot().map_err(ProbeError::Guide)?;
    let end = Instant::now() + Duration::from_secs(SECONDS);
    let menu = Menu {
        tray,
        end,
        editor: None,
    };
    let result = Results::default();
    let run = desk_trial::run(&menu, initial, |generation| {
        if generation != 1 || menu.cancelled() {
            return Err(ProbeError::Cancelled);
        }
        let (meter, first) = live.take().ok_or(ProbeError::Sampling)?;
        let (events, stopped) = menu.tray.editor_channel();
        let (audio, clicks) = PilotAudio::start(end, stopped.clone()).map_err(ProbeError::Bolt)?;
        // Validate K100 first. Don't change its mode until the receiver
        // confirms diversion and the passive reader is ready.
        let command = acquire(&menu, &mut None)?;
        if menu.cancelled() {
            return Err(ProbeError::Cancelled);
        }
        let (power, listener) =
            PilotListener::start(end, stopped, events, clicks).map_err(ProbeError::Bolt)?;
        result.setup_notices.set(listener.setup_notices);
        let gauges = meter.latest().unwrap_or(first);
        Ok((
            command,
            Sources {
                power,
                gauges,
                meter,
                resources: RefCell::default(),
                audio,
                listener,
                result: &result,
            },
        ))
    });
    let desk = finish(menu, run)?;
    Ok(Summary {
        desk,
        actions: result.counts.get(),
        setup_notices: result.setup_notices.get(),
        resources: result.resources.get(),
        win_down_at_end: win_down_detected(),
    })
}

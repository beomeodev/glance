//! A second guide for the existing device loop. A timer requests the same
//! return path used by Pause. Only the verified post-return callback permits
//! a new acquisition. There is no synthetic hardware or power notification.
use super::{
    Event, Guide, HoldGuide, Menu, ProbeError, TuneGuide, bolt_probe, confirm, pilot,
    single_instance,
};
use crate::{
    pilot_metrics::StabilityMeter,
    pilot_trial::record::Record,
    settings_cycle::Sample,
    stability::{CYCLES, Report, Schedule, Step},
    startup_check::Error as StartupError,
    windows::{
        desktop::win_down_detected, report_write_attempts, settings_resources, startup_check,
    },
};
use std::{
    cell::{Cell, RefCell},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, ERROR_GEN_FAILURE, ERROR_TIMEOUT},
    System::{
        Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState},
        Threading::CREATE_NO_WINDOW,
    },
};

// Hold only an idle-sleep request on the owner thread. Never request a
// display override, synthesize activity or change the user's power plan.
struct Awake(u32);

impl Awake {
    fn request() -> Result<Self, ProbeError> {
        // SAFETY: no pointers. Keep and restore the prior per-thread state.
        let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        if previous == 0 {
            return Err(ProbeError::Guide(ERROR_GEN_FAILURE));
        }
        Ok(Self(previous))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: the guard never leaves the synchronous owner thread.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | self.0) };
    }
}

#[derive(Default)]
pub(super) struct Plan {
    clock: Cell<Schedule>,
    meter: RefCell<Option<StabilityMeter>>,
    releases: RefCell<Vec<Sample>>,
}

impl Plan {
    pub(super) fn guide<'a>(&'a self, menu: &'a Menu) -> impl TuneGuide + 'a {
        Automatic { plan: self, menu }
    }
}

struct Automatic<'a> {
    plan: &'a Plan,
    menu: &'a Menu,
}

impl HoldGuide for Automatic<'_> {
    fn begin(&self) -> bool {
        self.menu.begin()
    }
    fn cancelled(&self) -> bool {
        self.menu.cancelled()
    }
}

impl TuneGuide for Automatic<'_> {
    fn editing(&self, _: bool) -> Result<(), u32> {
        Err(ERROR_GEN_FAILURE)
    }
}

impl Guide for Automatic<'_> {
    fn remaining_ms(&self) -> u64 {
        self.menu.remaining_ms()
    }

    fn set_active(&self, active: bool) -> Result<(), u32> {
        self.menu.set_active(active)?;
        let mut clock = self.plan.clock.get();
        if active && clock.returned() == CYCLES {
            let meter = StabilityMeter::start().map_err(|_| ERROR_GEN_FAILURE)?;
            *self.plan.meter.borrow_mut() = Some(meter);
        }
        clock
            .acknowledge(active, Instant::now())
            .map_err(|_| ERROR_GEN_FAILURE)?;
        self.plan.clock.set(clock);
        Ok(())
    }

    fn wait(&self, ms: u64) -> Result<Event, u32> {
        let mut clock = self.plan.clock.get();
        let (due, _) = clock.timing().ok_or(ERROR_GEN_FAILURE)?;
        let delay = due.saturating_duration_since(Instant::now());
        let event = self
            .menu
            .wait(ms.min(delay.as_nanos().div_ceil(1_000_000) as u64))?;
        if self.cancelled() || event == Event::Interrupted {
            return Ok(Event::Interrupted);
        }
        // Deliver battery notices before the due time, but don't let a
        // stream of late notices postpone a return or authorize a resume.
        let Some(step) = clock.advance(Instant::now()) else {
            return Ok(event);
        };
        if !matches!(event, Event::Timeout | Event::Power(..)) {
            return Ok(Event::Interrupted);
        }
        self.plan.clock.set(clock);
        let tray = &self.menu.tray;
        match step {
            Step::Pause => {
                tray.cycle_pause()?;
                Ok(Event::Pause)
            }
            Step::Resume => {
                let sample = settings_resources::sample()?;
                self.plan.releases.borrow_mut().push(sample);
                println!("Return {}/{CYCLES} verified | {sample}", clock.returned());
                if clock.returned() == CYCLES {
                    println!("Next interval: 2 min warmup + 10 min measurement. Automatic exit.");
                }
                tray.cycle_resume()?;
                Ok(Event::Resume)
            }
            Step::Finish => Ok(Event::Exit),
        }
    }
}

// The same fixed argument is checked in the isolated startup transaction.
// No registry string is executed and a child cannot start a device session.
pub fn startup_check_request() -> bool {
    matches!(single_instance(), Err(ERROR_ALREADY_EXISTS)) && report_write_attempts() == 0
}

fn duplicate_blocked() -> Result<(), ProbeError> {
    let mut child =
        Command::new(std::env::current_exe().map_err(|_| ProbeError::Guide(ERROR_GEN_FAILURE))?)
            .arg("startup-check-request")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| ProbeError::Guide(ERROR_GEN_FAILURE))?;
    let end = Instant::now() + Duration::from_secs(6);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(ProbeError::Guide(ERROR_GEN_FAILURE)),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                return Err(ProbeError::Guide(ERROR_TIMEOUT));
            }
        }
    }
}

pub fn stability_trial() -> Result<Report, ProbeError> {
    let _instance = single_instance().map_err(ProbeError::Guide)?;
    bolt_probe::clear_before_prompt().map_err(ProbeError::Bolt)?;
    if !confirm::confirm_stability() {
        return Err(ProbeError::Cancelled);
    }
    let record = std::env::current_exe()
        .and_then(|exe| Record::stability(&exe))
        .map_err(|e| ProbeError::PilotReport(e.kind()))?;
    let plan = Plan::default();
    let results = pilot::Results::default();
    let mut stage = "Startup";
    let mut startup = None;
    let result = (|| {
        let check = startup_check::round_trip();
        startup = Some(check);
        println!("Isolated startup transaction | {check:?} | no login change requested");
        if matches!(check, Err(StartupError::Failed(_))) {
            return Err(ProbeError::Guide(ERROR_GEN_FAILURE));
        }
        stage = "Duplicate launch";
        duplicate_blocked()?;
        println!("Startup duplicate | blocked | no device access by helper");
        stage = "Win key check";
        if win_down_detected() {
            return Err(ProbeError::WinKeyDownAtStart);
        }
        stage = "Idle sleep request";
        let awake = Awake::request()?;
        stage = "Device session";
        let trial = pilot::run(&results, Some(&plan))?;
        drop(awake);
        // Do not wait for statistics before returning either device.
        let measurements = plan
            .meter
            .take()
            .map(StabilityMeter::finish)
            .unwrap_or_default();
        Ok(Report {
            pilot: trial,
            startup: check,
            automatic_end: plan.clock.get().finished(),
            measurements,
            releases: plan.releases.take(),
        })
    })();
    let attempts = report_write_attempts();
    let text = match &result {
        Ok(report) => report.text(attempts),
        Err(error) => {
            let reason = results.failure(error);
            let down = win_down_detected();
            format!(
                "Stopped | {stage} | {reason}\nStartup | {startup:?}\nWin key down detected at exit={down}\nGlance HID write attempts={attempts}\nExitCode=1"
            )
        }
    };
    if record.replace(&text).is_ok() {
        println!("Report saved beside Glance-Recover.cmd in Glance-Stability.txt");
    } else {
        eprintln!("Glance-Stability.txt is incomplete. Use the console result.");
    }
    result
}

//! Opt-in, short-lived reporting for three buttons on a verified, native MX.
//! Hold the same exclusive receiver handles through verification and cleanup.
mod pilot;
use super::{
    BoltError, BoltReport, BoltSnapshot, ExclusivePair, Receiver, check_controller,
    clear_before_prompt, confirm, console, enumerate_bolt, io, temp_capture,
};
use crate::{
    mx_probe::{
        self,
        temporary::{self, Cleanup, Command, Snapshot},
    },
    mx_reports::Reports,
    mx_signals::Capture,
};
pub(in crate::windows) use pilot::PilotListener;
use std::{
    sync::mpsc::sync_channel,
    time::{Duration, Instant},
};

const SCAN: usize = 6 + mx_probe::BATCH_REQUESTS;
struct Session {
    receiver: Receiver,
    drained: bool,
    submitted: bool,
    end: Instant,
}

fn snapshot(report: &BoltReport) -> Option<Snapshot> {
    let slot = report.pairing.observed_slot()?;
    Snapshot::from_probe(slot, report.mouse.as_ref()?)
}

fn failure_reason(error: &BoltError) -> String {
    match error {
        BoltError::Recheck(detail) => detail.clone(),
        BoltError::Io(error) => format!("I/O | {error}"),
        BoltError::Temporary("Reader still pending") => "Reader still pending".into(),
        BoltError::Controller(_) => "Controller conflict".into(),
        BoltError::Changed => "Changed".into(),
        BoltError::Deadline => "Deadline".into(),
        BoltError::Cancelled => "Cancelled".into(),
        BoltError::Capture(_) => "Input reader".into(),
        BoltError::Worker => "Worker".into(),
        _ => "Transport".into(),
    }
}

impl temporary::Host for Session {
    type Error = BoltError;
    fn exchange(&mut self, cmd: &Command) -> Result<mx_probe::Packet, Self::Error> {
        let receiver = &self.receiver;
        let before = io::report_write_attempts();
        let result = receiver.exchange_checked(900, |deadline| {
            io::temporary_button(
                &receiver.short,
                &receiver.long,
                cmd,
                deadline,
                receiver.cleanup.as_ref(),
            )
        });
        self.submitted = io::report_write_attempts() != before;
        result
    }

    fn submitted(&self) -> bool {
        self.submitted
    }

    fn observe(&mut self, routes: Reports, signals: &mut Capture) -> Result<(), Self::Error> {
        if Instant::now() >= self.receiver.deadline || self.receiver.cleanup.is_some() {
            return Err(BoltError::Deadline);
        }
        temp_capture::observe(&self.receiver.long, routes, signals, &mut self.drained)
    }

    fn refresh(&mut self, cleanup: Cleanup) -> Result<Option<Snapshot>, Self::Error> {
        if !self.drained {
            return Err(BoltError::Temporary("Reader still pending"));
        }
        let slot = cleanup.slot();
        self.receiver.cleanup = Some(cleanup);
        // Tray and console cancellation stop setup, never the verified release.
        self.receiver.stopped = None;
        self.receiver.deadline = (Instant::now() + Duration::from_secs(12)).min(self.end);
        let before = io::report_write_attempts();
        let result = self
            .receiver
            .run(true, mx_probe::WheelQuery::Temporary, Some(slot));
        let attempts = io::report_write_attempts() - before;
        let filter = self.receiver.cleanup.as_ref().ok_or(BoltError::Changed)?;
        let failure = |report: &BoltReport, reason: &str| {
            BoltError::Recheck(filter.diagnostic(
                report.pairing.requests(),
                report.mouse.as_ref(),
                attempts,
                reason,
            ))
        };
        let report = match result {
            Ok(report) => report,
            Err(BoltError::Partial(report, error)) => {
                return Err(failure(&report, &failure_reason(&error)));
            }
            Err(error) => return Err(error),
        };
        if attempts != report.requests() {
            return Err(failure(&report, "RequestCount"));
        }
        if report.requests() != SCAN {
            return Err(failure(&report, "Incomplete scan"));
        }
        let fresh = snapshot(&report).ok_or_else(|| failure(&report, "Profile unverified"))?;
        Ok(Some(fresh))
    }
}

pub(in crate::windows) struct PilotReservation {
    view: BoltSnapshot,
    opened: ExclusivePair,
}

impl PilotReservation {
    // No reports, tray windows or K100 command handle while asking the user.
    // Each attempt checks controllers and the original endpoint identities.
    pub(in crate::windows) fn reserve() -> Result<Self, BoltError> {
        use crate::{pilot_trial::access, windows::conflict};
        let view = enumerate_bolt()?;
        view.pair()?;
        let opened = access::reserve(
            || {
                if console::interrupted() {
                    return Err(BoltError::Cancelled);
                }
                let opened = view.open_pair(true)?;
                view.verify_pair(&opened)?;
                Ok(opened)
            },
            BoltError::open_failure,
            |failure| {
                if console::interrupted() {
                    return false;
                }
                let context = conflict::bolt_busy_context();
                println!("{} | {context}", failure.diagnostic());
                confirm::retry_bolt_access(failure, &context)
            },
        )?;
        Ok(Self { view, opened })
    }
}

fn prepare(
    view: BoltSnapshot,
    opened: ExclusivePair,
) -> Result<(BoltReport, Receiver, Snapshot), BoltError> {
    let before = io::report_write_attempts();
    let (report, receiver) = view.read_pair(opened, mx_probe::WheelQuery::Temporary, None, None)?;
    let Some(initial) = snapshot(&report) else {
        let reason = if report.requests() < SCAN {
            "Incomplete MX scan; no settings changed"
        } else if report.pairing.requests() == 6
            && report.mouse.as_ref().is_some_and(|mouse| {
                mouse.requests() == mx_probe::BATCH_REQUESTS
                    && mouse
                        .batch_sample()
                        .is_some_and(|sample| sample.observed_settings())
            })
        {
            "Existing MX button and wheel diversion; native profile required; no settings changed"
        } else {
            "Could not verify native B034 profile; no settings changed"
        };
        return Err(BoltError::Partial(
            Box::new(report),
            Box::new(BoltError::Temporary(reason)),
        ));
    };
    if report.requests() != SCAN || io::report_write_attempts() - before != SCAN {
        return Err(BoltError::RequestCount);
    }
    if console::interrupted() {
        return Err(BoltError::Cancelled);
    }
    check_controller()?;
    Ok((report, receiver, initial))
}

pub fn run_mx_temp() -> Result<bool, BoltError> {
    let _instance = super::super::tray::single_instance().map_err(BoltError::Guide)?;
    clear_before_prompt()?;
    if !confirm::confirm_mx_temp() {
        return Err(BoltError::Cancelled);
    }
    let _guard = console::Guard::install().map_err(BoltError::Console)?;
    let before = io::report_write_attempts();
    let view = enumerate_bolt()?;
    let opened = view.open_pair(true)?;
    let (_, mut receiver, initial) = prepare(view, opened)?;
    // Bound the caller even if a driver stalls draining an OVERLAPPED.
    // The worker retains the buffers and handles until the OS releases them.
    let start = Instant::now();
    receiver.deadline = start + Duration::from_secs(8);
    let end = start + Duration::from_secs(35);
    let (tx, rx) = sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let mut session = Session {
                receiver,
                drained: true,
                submitted: false,
                end,
            };
            let outcome = temporary::run(&mut session, initial);
            drop(session);
            let _ = tx.send(outcome);
        })
        .map_err(|_| BoltError::Worker)?;
    let limit = end.saturating_duration_since(Instant::now()) + Duration::from_millis(500);
    let Ok(outcome) = rx.recv_timeout(limit) else {
        confirm::mx_temp_warning();
        return Err(BoltError::Temporary(
            "Worker did not finish; restoration unknown",
        ));
    };
    println!("{outcome}");
    if outcome.needs_recovery() {
        confirm::mx_temp_warning();
        return Err(BoltError::Temporary("Button restoration unverified"));
    }
    if outcome.passed() && io::report_write_attempts() - before != temporary::SUCCESS_ATTEMPTS {
        return Err(BoltError::RequestCount);
    }
    Ok(outcome.passed() && !console::interrupted())
}

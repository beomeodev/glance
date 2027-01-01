//! Opt-in, short-lived reporting for three buttons on a verified, native MX.
//! Hold the same exclusive receiver handles through verification and cleanup.
mod pilot;
use super::{
    BoltError, BoltReport, Receiver, check_controller, clear_before_prompt, confirm, console,
    enumerate_bolt, io, temp_capture,
};
use crate::{
    mx_probe::{
        self,
        temporary::{self, Command, Snapshot},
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
                receiver.cleaning,
            )
        });
        self.submitted = io::report_write_attempts() != before;
        result
    }

    fn submitted(&self) -> bool {
        self.submitted
    }

    fn observe(&mut self, routes: Reports, signals: &mut Capture) -> Result<(), Self::Error> {
        if Instant::now() >= self.receiver.deadline || self.receiver.cleaning {
            return Err(BoltError::Deadline);
        }
        temp_capture::observe(&self.receiver.long, routes, signals, &mut self.drained)
    }

    fn refresh(&mut self, slot: u8) -> Result<Option<Snapshot>, Self::Error> {
        if !self.drained {
            return Err(BoltError::Temporary("Reader still pending"));
        }
        self.receiver.cleaning = true;
        // Tray and console cancellation stop setup, never the verified release.
        self.receiver.stopped = None;
        self.receiver.deadline = (Instant::now() + Duration::from_secs(12)).min(self.end);
        let before = io::report_write_attempts();
        let report = self
            .receiver
            .run(true, mx_probe::WheelQuery::Temporary, Some(slot))?;
        if report.requests() != SCAN || io::report_write_attempts() - before != SCAN {
            return Err(BoltError::RequestCount);
        }
        Ok(snapshot(&report))
    }
}

fn prepare() -> Result<(BoltReport, Receiver, Snapshot), BoltError> {
    let view = enumerate_bolt()?;
    let before = io::report_write_attempts();
    let (report, receiver) =
        view.read_snapshot(true, mx_probe::WheelQuery::Temporary, None, None)?;
    let Some(initial) = snapshot(&report) else {
        let reason = if report.requests() < SCAN {
            "Incomplete MX scan; no settings changed"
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
    let (_, mut receiver, initial) = prepare()?;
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

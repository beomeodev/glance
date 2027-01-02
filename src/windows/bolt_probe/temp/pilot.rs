//! Keep verified MX settings for one dashboard interval, including on resume.
//! Only the worker owns the receiver. No concurrent GET and notification reads.
use super::{
    Binding, BoltError, PilotIdentity, PilotReservation, Session, confirm, console, prepare,
    temporary,
};
use crate::windows::desktop::Foreground;
use crate::{
    mx_probe::PowerFeed,
    mx_reports::Reports,
    pilot_trial::Buttons,
    status_trial::Power,
    tray_trial::Event,
    windows::{events, mix::PilotClicks},
};
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

pub(in crate::windows) struct PilotSession<'a> {
    pub(in crate::windows) identity: &'a mut PilotIdentity,
    pub(in crate::windows) generation: usize,
    pub(in crate::windows) resident: bool,
    pub(in crate::windows) stopped: Arc<AtomicBool>,
}

pub(in crate::windows) struct PilotListener<'a> {
    pub(in crate::windows) setup_notices: usize,
    stop: SyncSender<()>,
    done: Receiver<temporary::Outcome<BoltError>>,
    diagnostic: &'a RefCell<Option<String>>,
    identity: PilotIdentity,
    session: Binding,
}

impl<'a> PilotListener<'a> {
    pub(in crate::windows) fn start(
        reservation: PilotReservation,
        end: Instant,
        session: PilotSession<'_>,
        tx: SyncSender<Event>,
        clicks: PilotClicks,
        diagnostic: &'a RefCell<Option<String>>,
    ) -> Result<(Power, Self), BoltError> {
        let PilotSession {
            identity,
            resident,
            generation,
            stopped,
        } = session;
        if generation != reservation.generation {
            return Err(BoltError::Changed);
        }
        if stopped.load(Ordering::Acquire) || console::interrupted() || Instant::now() >= end {
            return Err(BoltError::Cancelled);
        }
        // read_pair checks the pinned slot immediately after the pairing scan,
        // before the first mouse query, on every resumed session.
        let (report, mut receiver, initial) = prepare(
            &reservation.view,
            reservation.opened,
            reservation.expected_slot,
            Some((end, stopped.clone())),
        )?;
        let slot = report.pairing.observed_slot().ok_or(BoltError::Changed)?;
        let mouse = report.mouse.as_ref().ok_or(BoltError::Changed)?;
        let setup_notices = mouse.skipped_notices();
        let feed = mouse
            .power_feed(slot)
            .ok_or(BoltError::BatteryUnavailable)?;
        let power = mouse.power_sample().ok_or(BoltError::BatteryUnavailable)?;
        drop(report);
        let deadline = (Instant::now() + Duration::from_secs(8)).min(end);
        receiver.deadline = deadline;
        let (stop, shutdown) = sync_channel(1);
        let (signal, ready) = sync_channel(0);
        let (result, done) = sync_channel(1);
        let reader_stop = stopped.clone();
        std::thread::Builder::new()
            .spawn(move || {
                let mut host = Session {
                    receiver,
                    drained: true,
                    submitted: false,
                    end: end + Duration::from_secs(22),
                };
                let observation = Observation {
                    end,
                    resident,
                    generation,
                    stopped: reader_stop,
                    tx,
                    clicks,
                    signal,
                    shutdown,
                    feed,
                };
                let outcome = temporary::session(&mut host, initial, |host, routes| {
                    observation.run(host, routes)
                });
                drop(host);
                let _ = result.send(outcome);
            })
            .map_err(|_| BoltError::Worker)?;
        let listener = Self {
            setup_notices,
            stop,
            done,
            diagnostic,
            identity: identity.clone(),
            session: Binding {
                view: reservation.view,
                slot,
                generation,
            },
        };
        let started = ready.recv_timeout(
            deadline.saturating_duration_since(Instant::now()) + Duration::from_secs(1),
        );
        drop(ready);
        if started.is_err() {
            listener.finish()?;
            return Err(BoltError::Deadline);
        }
        if stopped.load(Ordering::Acquire) || console::interrupted() || Instant::now() >= end {
            listener.finish()?;
            return Err(BoltError::Cancelled);
        }
        Ok((power, listener))
    }

    /// Called only after the keyboard has been returned. Even an unsuccessful
    /// startup goes through the same bounded wait and recovery warning.
    pub(in crate::windows) fn finish(self) -> Result<(), BoltError> {
        let _ = self.stop.try_send(());
        let Ok(outcome) = self.done.recv_timeout(Duration::from_secs(15)) else {
            self.diagnostic.replace(Some(
                "MX lifecycle | worker did not finish | restoration unknown".into(),
            ));
            confirm::mx_temp_warning();
            return Err(BoltError::Temporary(
                "MX worker did not finish; restoration unknown",
            ));
        };
        self.diagnostic
            .replace(Some(outcome.diagnostic(super::failure_reason)));
        println!("{outcome}");
        if outcome.needs_recovery() {
            confirm::mx_temp_warning();
            return Err(BoltError::Temporary("MX restoration unverified"));
        }
        if !outcome.passed() {
            return Err(BoltError::Temporary("MX lifecycle incomplete"));
        }
        self.identity.0.set(Some(self.session));
        Ok(())
    }
}

struct Observation {
    resident: bool,
    end: Instant,
    generation: usize,
    stopped: Arc<AtomicBool>,
    tx: SyncSender<Event>,
    clicks: PilotClicks,
    feed: PowerFeed,
    signal: SyncSender<()>,
    shutdown: Receiver<()>,
}

impl Observation {
    fn run(self, host: &mut Session, routes: Reports) -> Result<(), BoltError> {
        host.receiver.check_live()?;
        let input = host
            .receiver
            .long
            .try_clone()
            .map_err(|_| BoltError::Worker)?;
        let Self {
            end,
            resident,
            generation,
            stopped,
            tx,
            clicks,
            feed,
            signal,
            shutdown,
        } = self;
        let mut buttons = Buttons::new(routes);
        let notify = tx.clone();
        let cancel = clicks.clone();
        let retired = stopped.clone();
        let start = Instant::now();
        let (lifetime, closed) = sync_channel::<()>(0);
        host.drained = false;
        let reader = events::passive_with_stop(
            input,
            end + Duration::from_secs(1),
            true,
            resident,
            move |packet| {
                let _keep_alive = &lifetime;
                if stopped.load(Ordering::Acquire) || console::interrupted() {
                    return Ok(());
                }
                if let Some(power) = feed.observe(packet).map_err(events::Error::PowerNotice)? {
                    tx.try_send(Event::Power(generation, power))
                        .map_err(|_| events::Error::NotificationQueue)?;
                }
                let epoch = clicks.generation();
                let mut focus = None;
                let action = buttons
                    .observe(packet, start.elapsed().as_millis() as u64, epoch, || {
                        focus = Foreground::capture();
                        focus.map_or(0, |f| f.window())
                    })
                    .map_err(events::Error::Buttons)?;
                if let Some(action) = action {
                    let epoch = epoch.ok_or(events::Error::Cancelled)?;
                    if !clicks.send(action, epoch, focus) && !stopped.load(Ordering::Acquire) {
                        return Err(events::Error::NotificationQueue);
                    }
                }
                Ok(())
            },
            move |failed| {
                cancel.cancel();
                if failed && !retired.load(Ordering::Acquire) {
                    let _ = notify.try_send(Event::Interrupted);
                }
            },
        );
        let result = match reader {
            Ok(reader) => {
                // No device polling while the tray is active. The owner
                // disarms input before keyboard cleanup and then signals us.
                let complete = host.receiver.check_live().and_then(|_| {
                    signal.send(()).map_err(|_| BoltError::Cancelled)?;
                    shutdown
                        .recv_timeout(
                            (end + Duration::from_secs(8))
                                .saturating_duration_since(Instant::now()),
                        )
                        .map_err(|_| BoltError::Cancelled)
                });
                let finished = reader.finish();
                host.drained = finished.is_ok();
                finished.map_err(BoltError::Capture).and(complete)
            }
            Err(e) => Err(BoltError::Capture(e)),
        };
        // The passive reader drops its acceptance closure after the handle.
        // A delayed driver must never be raced by the revalidation GETs.
        if !host.drained {
            host.drained = closed.recv_timeout(Duration::from_millis(500))
                == Err(RecvTimeoutError::Disconnected);
        }
        result
    }
}

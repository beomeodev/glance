//! Keep the verified MX settings for exactly one bounded dashboard interval.
//! Only the worker owns the receiver. No concurrent GET and notification reads.
use super::{BoltError, PilotReservation, Session, check_controller, confirm, prepare, temporary};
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
        atomic::AtomicBool,
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

pub(in crate::windows) struct PilotListener<'a> {
    pub(in crate::windows) setup_notices: usize,
    stop: SyncSender<()>,
    done: Receiver<temporary::Outcome<BoltError>>,
    diagnostic: &'a RefCell<Option<String>>,
}

impl<'a> PilotListener<'a> {
    pub(in crate::windows) fn start(
        reservation: PilotReservation,
        end: Instant,
        stopped: Arc<AtomicBool>,
        tx: SyncSender<Event>,
        clicks: PilotClicks,
        diagnostic: &'a RefCell<Option<String>>,
    ) -> Result<(Power, Self), BoltError> {
        let (report, mut receiver, initial) = prepare(reservation.view, reservation.opened)?;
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
        receiver.stopped = Some(stopped);
        let (stop, shutdown) = sync_channel(1);
        let (signal, ready) = sync_channel(0);
        let (result, done) = sync_channel(1);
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
        };
        let started = ready.recv_timeout(
            deadline.saturating_duration_since(Instant::now()) + Duration::from_secs(1),
        );
        drop(ready);
        if started.is_err() {
            listener.finish()?;
            return Err(BoltError::Deadline);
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
        Ok(())
    }
}

struct Observation {
    end: Instant,
    tx: SyncSender<Event>,
    clicks: PilotClicks,
    feed: PowerFeed,
    signal: SyncSender<()>,
    shutdown: Receiver<()>,
}

impl Observation {
    fn run(self, host: &mut Session, routes: Reports) -> Result<(), BoltError> {
        check_controller()?;
        if Instant::now() >= host.receiver.deadline {
            return Err(BoltError::Deadline);
        }
        let input = host
            .receiver
            .long
            .try_clone()
            .map_err(|_| BoltError::Worker)?;
        let Self {
            end,
            tx,
            clicks,
            feed,
            signal,
            shutdown,
        } = self;
        let mut buttons = Buttons::new(routes);
        let notify = tx.clone();
        let cancel = clicks.clone();
        let start = Instant::now();
        let (lifetime, closed) = sync_channel::<()>(0);
        host.drained = false;
        let reader = events::passive_with_stop(
            input,
            end + Duration::from_secs(1),
            true,
            move |packet| {
                let _keep_alive = &lifetime;
                if let Some(power) = feed.observe(packet).map_err(events::Error::PowerNotice)? {
                    tx.try_send(Event::Power(1, power))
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
                    if !clicks.send(action, epoch, focus) {
                        return Err(events::Error::NotificationQueue);
                    }
                }
                Ok(())
            },
            move |failed| {
                cancel.cancel();
                if failed {
                    let _ = notify.try_send(Event::Interrupted);
                }
            },
        );
        let result = match reader {
            Ok(reader) => {
                // No device polling while the tray is active. The owner
                // disarms input before keyboard cleanup and then signals us.
                let complete = signal.send(()).is_ok()
                    && shutdown
                        .recv_timeout(
                            (end + Duration::from_secs(8))
                                .saturating_duration_since(Instant::now()),
                        )
                        .is_ok();
                let finished = reader.finish();
                host.drained = finished.is_ok();
                finished.map_err(BoltError::Capture).and(if complete {
                    Ok(())
                } else {
                    Err(BoltError::Cancelled)
                })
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

//! Passive button observation between verified diversion and restoration.
//! Never let the input reader race a subsequent GET on the same collection.
use super::{
    super::{
        console, events,
        mouse_guide::{MouseGuide, SECONDS},
    },
    BoltError, check_controller,
};
use crate::{
    mx_reports::{Reports, Route},
    mx_signals::Capture,
};
use std::{
    os::windows::io::OwnedHandle,
    sync::mpsc::{Receiver, RecvTimeoutError, sync_channel},
    time::{Duration, Instant},
};

pub(super) fn observe(
    handle: &OwnedHandle,
    routes: Reports,
    signals: &mut Capture,
    drained: &mut bool,
) -> Result<(), BoltError> {
    *drained = true;
    check_controller()?;
    if console::interrupted() {
        return Err(BoltError::Cancelled);
    }
    let input = handle.try_clone().map_err(|_| BoltError::Worker)?;
    let guide = MouseGuide::open_temp().map_err(BoltError::Guide)?;
    let start = Instant::now();
    let deadline = start + Duration::from_secs(SECONDS);
    let (send, incoming) = sync_channel(8);
    // passive_with_stop calls its stop callback *before* closing the handle.
    // Its accept closure lives through the close. On startup or read errors,
    // wait for the closure to be dropped, not just the stop notification.
    let (lifetime, closed) = sync_channel::<()>(0);
    *drained = false;
    let reader = events::passive_with_stop(
        input,
        deadline,
        true,
        false,
        move |packet| {
            let _keep_alive = &lifetime;
            match routes.route(packet) {
                Route::Button => send
                    .try_send(*packet)
                    .map_err(|_| events::Error::NotificationQueue),
                Route::Background | Route::Wheel { .. } => Ok(()),
                Route::Stop => Err(events::Error::Buttons("UnexpectedReport")),
            }
        },
        |_| {},
    );
    let result = match reader {
        Ok(reader) => {
            let captured = collect(&guide, &reader, &incoming, signals, start, deadline);
            let finished = reader.finish();
            *drained = finished.is_ok();
            finished.map_err(BoltError::Capture).and(captured)
        }
        Err(error) => Err(BoltError::Capture(error)),
    };
    if !*drained {
        *drained =
            closed.recv_timeout(Duration::from_millis(500)) == Err(RecvTimeoutError::Disconnected);
    }
    result
}

fn collect(
    guide: &MouseGuide,
    reader: &events::Passive,
    incoming: &Receiver<[u8; 20]>,
    signals: &mut Capture,
    start: Instant,
    deadline: Instant,
) -> Result<(), BoltError> {
    let mut check_at = start + Duration::from_secs(1);
    loop {
        if Instant::now() >= check_at {
            check_controller()?;
            check_at = Instant::now() + Duration::from_secs(1);
        }
        let wait = check_at
            .min(deadline)
            .saturating_duration_since(Instant::now());
        let event = incoming.recv_timeout(wait.min(Duration::from_millis(50)));
        reader.check().map_err(BoltError::Capture)?;
        if console::interrupted()
            || !guide.update(
                start.elapsed().as_millis() as u64,
                signals.completed(),
                None,
            )
        {
            return Err(BoltError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(BoltError::Deadline);
        }
        let packet = match event {
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(BoltError::Worker),
            Ok(packet) => packet,
        };
        if !signals.feed(&packet) {
            return Err(BoltError::Capture(events::Error::Buttons("ButtonSequence")));
        }
        if signals.passed() {
            return check_controller();
        }
    }
}

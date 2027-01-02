//! A single worker owns Core Audio calls and the indicator. The Bolt
//! reader never waits for audio, and K100 cleanup never waits for this thread.
mod taskbar;
use super::{
    bolt_probe::{BoltError, check_controller},
    console, desktop,
    volume::EndpointVolume,
    volume_osd::VolumeOsd,
};
use crate::{
    input::{Direction, volume},
    mix_trial::{Action, AudioResult},
    pilot_trial::{Action as PilotAction, Actions},
    tray_trial::Event,
    volume_feedback::Feedback,
};
use std::{
    cell::Cell,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::WAIT_FAILED,
    System::Threading::{CreateEventW, SetEvent},
    UI::WindowsAndMessaging::*,
};

// Even states wait for the K100 acknowledgement, odd states permit input.
// Each mode checkpoint retires the old generation. CLOSED is irreversible.
use crate::resident::{CLOSED, transition};
const MAX_AGE: Duration = Duration::from_millis(750);
type Click<T> = (T, u64, Instant);

struct Gate {
    end: Instant,
    stopped: Arc<AtomicBool>,
    state: AtomicU64,
    wake: OwnedHandle,
}

impl Gate {
    fn new(end: Instant, stopped: Arc<AtomicBool>) -> Result<Self, BoltError> {
        // SAFETY: unnamed auto-reset event, transferred to a single owner.
        let raw = unsafe { CreateEventW(null(), 0, 0, null()) };
        if raw.is_null() {
            return Err(BoltError::Worker);
        }
        Ok(Self {
            end,
            stopped,
            state: AtomicU64::new(0),
            wake: unsafe { OwnedHandle::from_raw_handle(raw) },
        })
    }

    fn live(&self) -> bool {
        !self.stopped.load(Ordering::Acquire)
            && !console::interrupted()
            && self.state.load(Ordering::Acquire) != CLOSED
            && Instant::now() < self.end
    }

    fn generation(&self) -> Option<u64> {
        if !self.live() {
            return None;
        }
        let state = self.state.load(Ordering::Acquire);
        (state != CLOSED && state % 2 == 1).then_some(state)
    }

    fn enable(&self, active: bool) {
        let _ = self
            .state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
                transition(old, active)
            });
    }

    fn signal(&self) -> bool {
        // SAFETY: the event is alive for the duration of this borrow.
        unsafe { SetEvent(self.wake.as_raw_handle()) != 0 }
    }

    // Service the STA and the popup without a periodic timer. The only
    // timeouts are the current indicator deadline and the session limit.
    fn wait(&self, until: Instant) -> Result<(), BoltError> {
        let ms = until
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(u128::from(u32::MAX - 1)) as u32;
        // SAFETY: one owned auto-reset event. Pump only this thread's queue.
        unsafe {
            if MsgWaitForMultipleObjectsEx(
                1,
                &self.wake.as_raw_handle(),
                ms.max(1),
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            ) == WAIT_FAILED
            {
                return Err(BoltError::Worker);
            }
            let mut msg = MSG::default();
            for _ in 0..32 {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if msg.message == WM_QUIT {
                    return Err(BoltError::Cancelled);
                }
                DispatchMessageW(&msg);
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Queue<T> {
    gate: Arc<Gate>,
    tx: SyncSender<Click<T>>,
}

impl<T> Queue<T> {
    pub(super) fn generation(&self) -> Option<u64> {
        self.gate.generation()
    }

    fn post(&self, action: T, generation: u64, at: Instant, optional: bool) -> bool {
        if self.generation() == Some(generation)
            && self.tx.try_send((action, generation, at)).is_ok()
            && self.gate.signal()
        {
            return true;
        }
        // A pilot release can race Pause, Exit or a mode checkpoint.
        // Retired clicks are consumed without reporting a reader failure.
        // A full queue in the live generation is still a hard failure.
        if optional && self.generation() != Some(generation) {
            return true;
        }
        self.cancel();
        false
    }

    pub(super) fn cancel(&self) {
        self.gate.state.store(CLOSED, Ordering::Release);
        self.gate.signal();
    }
}

type Status<R> = Result<Option<R>, BoltError>;
type Task<T, R> =
    fn(&Arc<Gate>, Receiver<Click<T>>, &SyncSender<Status<R>>) -> Result<R, BoltError>;

pub(super) struct Worker<T, R> {
    clicks: Queue<T>,
    status: Receiver<Status<R>>,
    completed: Cell<Option<R>>,
}

impl<T: Clone + Send + 'static, R: Copy + Send + 'static> Worker<T, R> {
    fn launch(
        end: Instant,
        stopped: Arc<AtomicBool>,
        run: Task<T, R>,
        on_finish: impl FnOnce(&Result<R, BoltError>, &Gate) -> Option<(SyncSender<Event>, Event)>
        + Send
        + 'static,
    ) -> Result<(Self, Queue<T>), BoltError> {
        let gate = Arc::new(Gate::new(end, stopped)?);
        let (tx, rx) = sync_channel(2);
        let clicks = Queue {
            gate: gate.clone(),
            tx,
        };
        let (notify, status) = sync_channel(2);
        let audio = Self {
            clicks: clicks.clone(),
            status,
            completed: Cell::new(None),
        };
        std::thread::Builder::new()
            .spawn(move || {
                let result = run(&gate, rx, &notify);
                let event = on_finish(&result, &gate);
                gate.state.store(CLOSED, Ordering::Release);
                let _ = notify.try_send(result.map(Some));
                if let Some((events, event)) = event
                    && events.try_send(event).is_err()
                {
                    gate.stopped.store(true, Ordering::Release);
                }
            })
            .map_err(|_| BoltError::Worker)?;
        if audio.receive(Duration::from_secs(2))?.is_some() {
            return Err(BoltError::Worker);
        }
        Ok((audio, clicks))
    }

    fn receive(&self, wait: Duration) -> Status<R> {
        self.status
            .recv_timeout(wait)
            .map_err(|_| BoltError::Worker)?
    }

    pub(super) fn arm(&self) {
        self.clicks.gate.enable(true);
    }

    pub(super) fn suspend(&self) {
        self.clicks.gate.enable(false);
    }

    pub(super) fn disarm(&self) {
        self.clicks.cancel();
    }

    pub(super) fn check(&self) -> Result<(), BoltError> {
        if self.completed.get().is_some() {
            return Ok(());
        }
        match self.status.try_recv() {
            Ok(Ok(Some(done))) => self.completed.set(Some(done)),
            Ok(Err(error)) => return Err(error),
            Err(TryRecvError::Empty) => {}
            _ => return Err(BoltError::Worker),
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<R, BoltError> {
        self.disarm();
        if let Some(done) = self.completed.get() {
            return Ok(done);
        }
        self.receive(Duration::from_millis(500))?
            .ok_or(BoltError::Worker)
    }
}

impl<T, R> Drop for Worker<T, R> {
    fn drop(&mut self) {
        self.clicks.cancel();
    }
}

pub(super) type Clicks = Queue<Action>;
pub(super) type Audio = Worker<Action, AudioResult>;

impl Clicks {
    pub(super) fn send(&self, action: Action, generation: u64) -> bool {
        self.post(action, generation, Instant::now(), false)
    }
}

impl Audio {
    pub(super) fn start(
        end: Instant,
        stopped: Arc<AtomicBool>,
        events: SyncSender<Event>,
    ) -> Result<(Self, Clicks), BoltError> {
        Self::launch(end, stopped, run, move |result, gate| match result {
            Ok(audio) if audio.displayed == 2 && gate.live() => Some((events, Event::MixDone)),
            Err(_) => Some((events, Event::Interrupted)),
            _ => None,
        })
    }
}

fn run(
    gate: &Arc<Gate>,
    rx: Receiver<Click<Action>>,
    notify: &SyncSender<Status<AudioResult>>,
) -> Result<AudioResult, BoltError> {
    let endpoint = EndpointVolume::open().map_err(BoltError::Audio)?;
    let initial = endpoint.read().map_err(BoltError::Audio)?;
    if initial == 0 {
        return Err(BoltError::Mix("Start with a nonzero volume"));
    }
    let bar = Feedback::new(VolumeOsd::new().map_err(BoltError::VolumeBar)?);
    let start = Instant::now();
    let now = || start.elapsed().as_millis() as u64;
    let mut audio = AudioResult {
        levels: [Some(initial), None, None],
        displayed: 0,
    };
    notify.try_send(Ok(None)).map_err(|_| BoltError::Worker)?;
    while gate.live() {
        bar.update(now());
        if audio.displayed == 2 && bar.deadline_ms().is_none() {
            break;
        }
        let Ok((action, generation, at)) = rx.try_recv() else {
            let hide = bar
                .deadline_ms()
                .map(|ms| start + Duration::from_millis(ms));
            gate.wait(hide.unwrap_or(gate.end).min(gate.end))?;
            continue;
        };
        // EndpointVolume first verifies the pinned endpoint, scalar and mute.
        // Recheck the controller and freshness after any slow COM lookup.
        let mut conflict = None;
        let guard = || {
            conflict = check_controller().err();
            conflict.is_none() && gate.generation() == Some(generation) && at.elapsed() <= MAX_AGE
        };
        let reading = match (audio.displayed, action) {
            (0, Action::Lower) => endpoint.set(volume(initial, Direction::Down), guard),
            (1, Action::Restore) => endpoint.restore(guard),
            _ => return Err(BoltError::Mix("Unexpected volume action")),
        }
        .map_err(|e| conflict.unwrap_or(BoltError::Audio(e)))?;
        audio.levels[audio.displayed + 1] = Some(reading);
        if !gate.live() {
            break;
        }
        bar.confirmed(now(), reading, endpoint.muted())
            .map_err(BoltError::VolumeBar)?;
        audio.displayed += 1;
    }
    Ok(audio)
}

// Only completed short clicks enter this queue. There is no periodic timer
// or automatic restore/second desktop request in the integrated tray run.
#[derive(Clone, Copy)]
pub(super) enum Request {
    Volume(Direction),
    Desktop(desktop::Foreground),
}

pub(super) type PilotClicks = Queue<Request>;
pub(super) type PilotAudio = Worker<Request, Actions>;

impl PilotClicks {
    pub(super) fn send(
        &self,
        action: PilotAction,
        generation: u64,
        foreground: Option<desktop::Foreground>,
    ) -> bool {
        let request = match action {
            PilotAction::Down => Request::Volume(Direction::Down),
            PilotAction::Up => Request::Volume(Direction::Up),
            PilotAction::Desktop => match foreground {
                Some(target) => Request::Desktop(target),
                None => return false,
            },
        };
        self.post(request, generation, Instant::now(), true)
    }
}

impl PilotAudio {
    pub(super) fn start(
        end: Instant,
        stopped: Arc<AtomicBool>,
    ) -> Result<(Self, PilotClicks), BoltError> {
        Self::launch(end, stopped, pilot, |_, _| None)
    }
}

fn pilot(
    gate: &Arc<Gate>,
    rx: Receiver<Click<Request>>,
    notify: &SyncSender<Status<Actions>>,
) -> Result<Actions, BoltError> {
    let desktop = taskbar::ButtonThread::start(gate.clone())?;
    let bar = Feedback::new(VolumeOsd::new().map_err(BoltError::VolumeBar)?);
    let start = Instant::now();
    let now = || start.elapsed().as_millis() as u64;
    let mut sent = Actions::default();
    notify.try_send(Ok(None)).map_err(|_| BoltError::Worker)?;
    while gate.live() {
        bar.update(now());
        let Ok((request, generation, at)) = rx.try_recv() else {
            let hide = bar
                .deadline_ms()
                .map(|ms| start + Duration::from_millis(ms));
            gate.wait(hide.unwrap_or(gate.end).min(gate.end))?;
            continue;
        };
        match request {
            Request::Desktop(target) => {
                bar.dismiss();
                desktop.dispatch(gate, (target, generation, at), &mut sent)?;
            }
            Request::Volume(direction) => {
                let current = || gate.generation() == Some(generation) && at.elapsed() < MAX_AGE;
                if !current() {
                    continue;
                }
                let mut conflict = None;
                // Check after potentially slow endpoint discovery and again
                // after the controller scan, immediately before the write.
                let reading = EndpointVolume::step(direction, || {
                    conflict = check_controller().err();
                    conflict.is_none() && current()
                });
                if let Some(error) = conflict {
                    return Err(error);
                }
                let (level, muted) = match reading {
                    Ok(value) => value,
                    Err(super::volume::Error::GuardRejected) => continue,
                    Err(e) => return Err(BoltError::Audio(e)),
                };
                sent.volume[usize::from(direction == Direction::Up)] += 1;
                if gate.live() {
                    bar.confirmed(now(), level, muted)
                        .map_err(BoltError::VolumeBar)?;
                }
            }
        }
    }
    Ok(sent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(end: Instant) -> (Clicks, Receiver<Click<Action>>) {
        let gate = Arc::new(Gate::new(end, Arc::new(AtomicBool::new(false))).unwrap());
        let (tx, rx) = sync_channel(2);
        (Clicks { gate, tx }, rx)
    }

    #[test]
    fn checkpoints_invalidate_old_clicks_and_cancellation_is_permanent() {
        let (clicks, rx) = channel(Instant::now() + Duration::from_secs(5));
        let gate = &clicks.gate;
        assert_eq!(clicks.generation(), None);
        gate.enable(true);
        let down = clicks.generation().unwrap();
        assert!(clicks.send(Action::Lower, down));
        gate.enable(false);
        assert_eq!(clicks.generation(), None);
        gate.enable(true);
        assert_ne!(Some(rx.try_recv().unwrap().1), gate.generation());
        assert!(!clicks.send(Action::Restore, down));
        gate.enable(true);
        assert_eq!(gate.generation(), None);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn expiry_and_tray_interrupt_block_submission() {
        let (expired, _) = channel(Instant::now());
        expired.gate.enable(true);
        assert_eq!(expired.generation(), None);
        let (clicks, rx) = channel(Instant::now() + Duration::from_secs(5));
        clicks.gate.enable(true);
        let down = clicks.generation().unwrap();
        clicks.gate.stopped.store(true, Ordering::Release);
        assert!(!clicks.send(Action::Lower, down));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn pilot_rejects_unknown_desktop_and_drops_retired_generation() {
        let gate = Arc::new(
            Gate::new(
                Instant::now() + Duration::from_secs(5),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap(),
        );
        let (tx, rx) = sync_channel(2);
        let clicks = PilotClicks { gate, tx };
        clicks.gate.enable(true);
        let old = clicks.generation().unwrap();
        assert!(!clicks.send(PilotAction::Desktop, old, None));
        assert!(rx.try_recv().is_err());
        assert!(clicks.send(PilotAction::Up, old, None));
        let (Request::Volume(Direction::Up), generation, _) = rx.try_recv().unwrap() else {
            panic!("expected one up click")
        };
        assert_eq!(generation, old);
        clicks.gate.enable(false);
        clicks.gate.enable(true);
        assert_ne!(clicks.generation(), Some(generation));
        assert!(clicks.send(PilotAction::Down, old, None));
        assert!(rx.try_recv().is_err());
        let current = clicks.generation().unwrap();
        clicks.gate.stopped.store(true, Ordering::Release);
        assert!(clicks.send(PilotAction::Up, current, None));
        assert!(rx.try_recv().is_err());
        clicks.gate.enable(true);
        assert_eq!(clicks.generation(), None);
    }

    #[test]
    fn pilot_live_queue_overflow_still_stops_input() {
        let gate = Arc::new(
            Gate::new(
                Instant::now() + Duration::from_secs(5),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap(),
        );
        let (tx, _rx) = sync_channel(1);
        let clicks = PilotClicks { gate, tx };
        clicks.gate.enable(true);
        let generation = clicks.generation().unwrap();
        assert!(clicks.send(PilotAction::Up, generation, None));
        assert!(!clicks.send(PilotAction::Up, generation, None));
        assert_eq!(clicks.generation(), None);
    }
}

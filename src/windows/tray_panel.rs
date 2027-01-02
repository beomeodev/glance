//! Pure menu policy shared by the native tray and device-free tests.
use crate::{stability::CYCLES, tray_trial::Event};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
    mpsc::{SyncSender, TrySendError},
};
use std::time::{Duration, Instant};

pub(super) enum Change {
    Active(bool),
    Editing(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tune {
    Starting,
    Editing,
    Active,
    Pausing,
    Paused,
    Resuming,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pilot {
    Starting,
    Active,
    OpeningEditor,
    Editing,
    Pausing,
    Paused,
    Resuming,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Signal {
    Lock,
    Unlock,
    Suspend,
    InteractiveWake,
    Released,
    Timer,
}

// Only a pause initiated by a system notification has permission to resume
// automatically. Waiting for a device and pausing by hand never grant it.
#[derive(Clone, Copy, Default)]
pub(super) struct Wake {
    locked: bool,
    suspended: bool,
    automatic: bool,
    deadline: Option<Instant>,
}

impl Wake {
    pub(super) fn manual(self) -> bool {
        !self.locked && !self.suspended && !self.automatic
    }

    pub(super) fn deadline(self) -> Option<Instant> {
        self.deadline
    }

    pub(super) fn signal(&mut self, panel: Panel, signal: Signal, now: Instant) -> Option<Event> {
        match signal {
            Signal::Lock => self.locked = true,
            Signal::Unlock => {
                // Unlocking this session also signals a user return even if
                // a separate lock or interactive power event was missed.
                self.suspended = false;
                self.locked = false;
            }
            Signal::Suspend => self.suspended = true,
            Signal::InteractiveWake => self.suspended = false,
            Signal::Released | Signal::Timer => {}
        }
        if panel == Panel::Closing {
            self.deadline = None;
            return None;
        }
        if self.locked || self.suspended {
            self.deadline = None;
            return match panel {
                Panel::Pilot(Pilot::Active) => {
                    self.automatic = true;
                    Some(Event::Pause)
                }
                Panel::Pilot(Pilot::Pausing | Pilot::Paused) => None,
                // Setup and editor transitions cannot accept a normal Pause.
                _ => Some(Event::Interrupted),
            };
        }
        if self.automatic && panel == Panel::Pilot(Pilot::Paused) {
            let due = self.deadline.get_or_insert(now + Duration::from_secs(3));
            // A stale timer queued before another lock cannot shorten the
            // delay after the most recent unlock.
            if matches!(signal, Signal::Timer) && now >= *due {
                self.deadline = None;
                self.automatic = false;
                return Some(Event::Resume);
            }
        }
        None
    }
}

// Count a reacquisition only when its first frame has been acknowledged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stability {
    Starting,
    Active(usize),
    Pausing(usize),
    Paused(usize),
    Resuming(usize),
}

impl Stability {
    pub(super) fn label(self) -> String {
        let (completed, status) = match self {
            Self::Starting => (0, "장치 준비 중"),
            Self::Active(CYCLES) => (CYCLES, "준비 2분 · 측정 10분"),
            Self::Active(n) => (n, "장치 제어 중"),
            Self::Pausing(n) => (n, "제어 반환 중"),
            Self::Paused(n) => (n, "제어 반환 확인"),
            Self::Resuming(n) => (n, "장치 재확인 중"),
        };
        format!("자동 재개 {completed}/{CYCLES}회 완료 · {status}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cycle {
    Frame,
    Pause,
    Released,
    Resume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Panel {
    // Hold back the hardware menu until the owner acknowledges the transition.
    Hardware(Option<bool>),
    Settings { editing: bool },
    Tuning(Tune),
    Mix,
    Pilot(Pilot),
    Stability,
    Closing,
}

impl Panel {
    // The settings queue has capacity one. A launch while editing means
    // present the same form. A queued request already covers this launch.
    pub(super) fn request_settings(self, tx: &SyncSender<Event>) -> Result<Self, ()> {
        if !matches!(self, Self::Settings { .. }) {
            return Ok(self);
        }
        match tx.try_send(Event::Settings) {
            Ok(()) | Err(TrySendError::Full(_)) => Ok(Self::Settings { editing: true }),
            Err(TrySendError::Disconnected(_)) => Err(()),
        }
    }

    pub(super) fn action(self) -> Option<Event> {
        match self {
            Self::Hardware(Some(true)) | Self::Pilot(Pilot::Active) => Some(Event::Pause),
            Self::Hardware(Some(false))
            | Self::Tuning(Tune::Paused)
            | Self::Pilot(Pilot::Paused) => Some(Event::Resume),
            Self::Settings { editing: false } | Self::Tuning(Tune::Active) => Some(Event::Settings),
            _ => None,
        }
    }

    // Apply only the acknowledgement expected for the transition in flight.
    // A delayed editor message cannot enable commands on a paused keyboard.
    pub(super) fn acknowledged(self, change: Change) -> Option<Self> {
        match (self, change) {
            (Self::Hardware(_), Change::Active(active)) => Some(Self::Hardware(Some(active))),
            (Self::Pilot(Pilot::Starting | Pilot::Resuming), Change::Active(true)) => {
                Some(Self::Pilot(Pilot::Active))
            }
            (Self::Pilot(Pilot::Pausing), Change::Active(false)) => {
                Some(Self::Pilot(Pilot::Paused))
            }
            // Reserve the menu immediately, but ignore a stale close until
            // the owner has accepted this particular open request.
            (Self::Pilot(Pilot::OpeningEditor), Change::Editing(true)) => {
                Some(Self::Pilot(Pilot::Editing))
            }
            (Self::Pilot(Pilot::Editing), Change::Editing(false)) => {
                Some(Self::Pilot(Pilot::Active))
            }
            (Self::Settings { .. }, Change::Editing(editing)) => Some(Self::Settings { editing }),
            (Self::Tuning(Tune::Starting), Change::Editing(true)) => {
                Some(Self::Tuning(Tune::Editing))
            }
            (Self::Tuning(Tune::Editing), Change::Editing(false))
            | (Self::Tuning(Tune::Resuming), Change::Active(true)) => {
                Some(Self::Tuning(Tune::Active))
            }
            (Self::Tuning(Tune::Pausing), Change::Active(false)) => {
                Some(Self::Tuning(Tune::Paused))
            }
            _ => None,
        }
    }

    pub(super) fn reserve(self, event: Event) -> Self {
        match (self, event) {
            (_, Event::Exit) => Self::Closing,
            (Self::Pilot(Pilot::Active), Event::Settings) => Self::Pilot(Pilot::OpeningEditor),
            (Self::Pilot(Pilot::Active), Event::Pause) => Self::Pilot(Pilot::Pausing),
            (Self::Pilot(Pilot::Paused), Event::Resume) => Self::Pilot(Pilot::Resuming),
            (Self::Pilot(_) | Self::Stability, _) => self,
            (Self::Tuning(_), Event::Settings) => Self::Tuning(Tune::Editing),
            (Self::Tuning(_), Event::Pause) => Self::Tuning(Tune::Pausing),
            (Self::Tuning(_), Event::Resume) => Self::Tuning(Tune::Resuming),
            (_, Event::Settings) => Self::Settings { editing: true },
            _ => Self::Hardware(None),
        }
    }

    // The modal menu can dispatch a state change. Discard stale actions,
    // but let Exit reach the editor even while the main thread is busy.
    pub(super) fn select(self, opened: Self, command: i32) -> Result<Option<Event>, ()> {
        match command {
            _ if self == Self::Closing => Ok(None),
            0 => Ok(None),
            1 | 3 | 4 if self == Self::Stability => Ok(None),
            1 | 3 | 4 if self != opened => Ok(None),
            1 => Ok(self.action()),
            2 if matches!(
                self,
                Self::Mix
                    | Self::Stability
                    | Self::Pilot(
                        Pilot::Starting | Pilot::OpeningEditor | Pilot::Editing | Pilot::Resuming
                    )
                    | Self::Settings { editing: true }
                    | Self::Tuning(Tune::Starting | Tune::Editing | Tune::Pausing | Tune::Resuming)
            ) =>
            {
                Ok(Some(Event::Interrupted))
            }
            2 => Ok(Some(Event::Exit)),
            3 if self == Self::Tuning(Tune::Active) => Ok(Some(Event::Pause)),
            4 if self == Self::Pilot(Pilot::Active) => Ok(Some(Event::Settings)),
            4 if matches!(self, Self::Pilot(_)) => Ok(None),
            _ => Err(()),
        }
    }
}

// The owner can bind once at startup and once per accepted Resume.
// Serialize binding with the icon thread's close so an Exit racing startup
// either rejects the bind or revokes its flag. No I/O while holding the lock.
#[derive(Clone)]
pub(super) struct PilotSessions(Arc<Mutex<Session>>);

struct Session {
    binding: Binding,
    progress: Option<Stability>,
}

enum Binding {
    Ready,
    Bound(Arc<AtomicBool>),
    Paused,
    Closed,
}

impl PilotSessions {
    pub(super) fn new(initial: Panel) -> Self {
        Self(Arc::new(Mutex::new(Session {
            binding: match initial {
                Panel::Pilot(Pilot::Starting) | Panel::Stability => Binding::Ready,
                Panel::Pilot(Pilot::Paused) => Binding::Paused,
                _ => Binding::Closed,
            },
            progress: (initial == Panel::Stability).then_some(Stability::Starting),
        })))
    }

    fn session(&self) -> MutexGuard<'_, Session> {
        self.0.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub(super) fn bind(&self) -> Result<Arc<AtomicBool>, ()> {
        let mut session = self.session();
        if !matches!(session.binding, Binding::Ready) {
            return Err(());
        }
        let stop = Arc::new(AtomicBool::new(false));
        session.binding = Binding::Bound(stop.clone());
        Ok(stop)
    }

    pub(super) fn progress(&self) -> Option<Stability> {
        self.session().progress
    }

    // The driver returns its own Pause/Resume. Advance the binding and
    // passive menu atomically with respect to Exit, without sending events.
    pub(super) fn advance(&self, step: Cycle) -> Result<(), ()> {
        use Stability::*;
        let mut session = self.session();
        let bound = matches!(session.binding, Binding::Bound(_));
        let next = match (session.progress.ok_or(())?, step) {
            (Starting, Cycle::Frame) if bound => Active(0),
            (Active(n), Cycle::Pause) if n < CYCLES => {
                session.transition(Event::Pause)?;
                Pausing(n)
            }
            (Pausing(n), Cycle::Released) if matches!(session.binding, Binding::Paused) => {
                Paused(n)
            }
            (Paused(n), Cycle::Resume) => {
                session.transition(Event::Resume)?;
                Resuming(n)
            }
            (Resuming(n), Cycle::Frame) if bound => Active(n + 1),
            _ => return Err(()),
        };
        session.progress = Some(next);
        Ok(())
    }

    pub(super) fn transition(&self, event: Event) -> Result<(), ()> {
        let mut session = self.session();
        if session.progress.is_some() && !matches!(event, Event::Interrupted | Event::Exit) {
            return Err(());
        }
        session.transition(event)
    }
}

impl Session {
    fn transition(&mut self, event: Event) -> Result<(), ()> {
        let next = match (&self.binding, event) {
            (_, Event::Interrupted | Event::Exit) => Binding::Closed,
            // Editing belongs to the current active interval. Keep its input
            // flag and reader alive without permitting a second binding.
            (Binding::Bound(_), Event::Settings) => return Ok(()),
            (Binding::Bound(_), Event::Pause) => Binding::Paused,
            (Binding::Paused, Event::Resume) => Binding::Ready,
            _ => return Err(()),
        };
        if let Binding::Bound(stop) = &self.binding {
            stop.store(true, Ordering::Release);
        }
        self.binding = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resident_wake_waits_for_owner_both_notifications_and_full_delay() {
        use Panel::Pilot as P;
        use Pilot::*;
        use Signal::*;
        // A wake or unlock can arrive before the owner acknowledges return.
        for (first, second, release_at) in
            [(Lock, Suspend, 0), (Lock, Suspend, 1), (Suspend, Lock, 2)]
        {
            let mut wake = Wake::default();
            let mut now = Instant::now();
            let owner = PilotSessions::new(P(Starting));
            let input = owner.bind().unwrap();
            assert!(wake.manual());
            let event = wake.signal(P(Active), first, now).unwrap();
            assert_eq!(event, Event::Pause);
            owner.transition(event).unwrap();
            assert!(input.load(Ordering::Acquire));
            let mut panel = P(Pausing);
            assert_eq!(wake.signal(panel, second, now), None);
            let mut signals = vec![InteractiveWake, Unlock];
            signals.insert(release_at, Released);
            for signal in signals {
                now += Duration::from_secs(5);
                assert_eq!(wake.deadline(), None);
                assert!(!wake.manual());
                assert!(owner.bind().is_err());
                assert_eq!(wake.signal(panel, Timer, now), None);
                if matches!(signal, Released) {
                    panel = panel.acknowledged(Change::Active(false)).unwrap();
                }
                assert_eq!(wake.signal(panel, signal, now), None);
            }
            let due = now + Duration::from_secs(3);
            assert_eq!(wake.deadline(), Some(due));
            assert_eq!(
                wake.signal(panel, Timer, due - Duration::from_millis(1)),
                None
            );
            assert!(!wake.manual());
            let resume = wake.signal(panel, Timer, due).unwrap();
            assert_eq!(resume, Event::Resume);
            owner.transition(resume).unwrap();
            assert!(input.load(Ordering::Acquire));
            assert!(!owner.bind().unwrap().load(Ordering::Acquire));
            assert_eq!(wake.signal(panel, Timer, due), None);
            assert!(wake.manual());
        }
    }

    #[test]
    fn resident_user_unlock_after_sleep_can_replace_missing_interactive_wake() {
        use Signal::*;
        let now = Instant::now();
        let paused = Panel::Pilot(Pilot::Paused);
        for evidence in [Lock, Timer] {
            let mut wake = Wake::default();
            assert_eq!(
                wake.signal(Panel::Pilot(Pilot::Active), Suspend, now),
                Some(Event::Pause)
            );
            assert_eq!(wake.signal(paused, Released, now), None);
            assert_eq!(wake.signal(paused, evidence, now), None);
            assert_eq!(wake.deadline(), None);
            assert_eq!(wake.signal(paused, Unlock, now), None);
            assert_eq!(
                wake.signal(paused, Timer, now + Duration::from_secs(3)),
                Some(Event::Resume)
            );
        }
    }

    #[test]
    fn resident_lock_cancels_pending_resume_and_late_timer_cannot_rearm_after_exit() {
        use Signal::*;
        let mut wake = Wake::default();
        let now = Instant::now();
        let paused = Panel::Pilot(Pilot::Paused);
        assert_eq!(
            wake.signal(Panel::Pilot(Pilot::Active), Lock, now),
            Some(Event::Pause)
        );
        assert_eq!(wake.signal(paused, Released, now), None);
        assert_eq!(wake.signal(paused, Unlock, now), None);
        let stale = wake.deadline().unwrap();
        assert_eq!(wake.signal(paused, Suspend, now), None);
        assert_eq!(wake.deadline(), None);
        assert_eq!(wake.signal(paused, InteractiveWake, stale), None);
        assert_eq!(wake.signal(paused, Timer, stale), None);
        assert_eq!(
            wake.signal(Panel::Closing, Timer, stale + Duration::from_secs(4)),
            None
        );
        assert_eq!(wake.deadline(), None);
    }

    #[test]
    fn resident_never_auto_resumes_a_manual_pause_or_waiting_icon() {
        use Signal::*;
        let now = Instant::now();
        let paused = Panel::Pilot(Pilot::Paused);
        let sessions = PilotSessions::new(paused);
        for phase in [Pilot::Pausing, Pilot::Paused] {
            let mut wake = Wake::default();
            for signal in [Lock, Suspend, InteractiveWake, Unlock, Released, Timer] {
                assert_eq!(wake.signal(Panel::Pilot(phase), signal, now), None);
                assert_eq!(wake.deadline(), None);
                assert!(sessions.bind().is_err());
            }
            assert!(wake.manual());
        }
        let resume = paused.select(paused, 1).unwrap().unwrap();
        assert_eq!(resume, Event::Resume);
        sessions.transition(resume).unwrap();
        assert!(sessions.transition(resume).is_err());
    }

    #[test]
    fn resident_suspending_during_setup_or_editing_interrupts_instead_of_resuming() {
        use Pilot::*;
        for phase in [Starting, Resuming, OpeningEditor, Editing] {
            for signal in [Signal::Suspend, Signal::Lock] {
                let mut wake = Wake::default();
                assert_eq!(
                    wake.signal(Panel::Pilot(phase), signal, Instant::now()),
                    Some(Event::Interrupted),
                );
                assert_eq!(wake.deadline(), None);
                assert!(!wake.manual());
            }
        }
    }

    #[test]
    fn instance_154bf03_routes_two_completed_launches_to_one_editor() {
        use crate::instance_trial::{Exchange, Status};
        use std::time::Instant;

        // Exercise both possible notification orders. The Windows log reports
        // totals, not the order of each child's exit relative to delivery.
        let recorded = include_str!("../../tests/fixtures/instance-154bf03.txt");
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let mut panel = Panel::Settings { editing: false };
        let (mut requests, mut opened, mut reused) = (0, 0, 0);
        let now = Instant::now();
        for exit_first in [false, true] {
            let mut launch = Exchange::new(now);
            let previous = panel;
            panel = panel.request_settings(&tx).unwrap();
            assert_eq!(rx.try_recv(), Ok(Event::Settings));
            assert!(rx.try_recv().is_err());
            assert_eq!(
                launch.update(now, false, !exit_first, exit_first.then_some(true)),
                Status::Pending
            );
            assert_eq!(
                launch.update(now, false, exit_first, (!exit_first).then_some(true)),
                Status::Received
            );
            requests += 1;
            assert_eq!(panel, Panel::Settings { editing: true });
            if previous == panel {
                reused += 1;
            } else {
                opened += 1;
            }
        }
        // Window visibility and the named-object release are Windows observations.
        let (counts, outcome) = recorded.split_once(" released=").unwrap();
        assert_eq!(
            counts,
            format!(
                "Instance | helpers=2 requests={requests} settingsOpened={opened} reused={reused}"
            )
        );
        assert_eq!(
            outcome.lines().collect::<Vec<_>>(),
            [
                "true result=MATCH",
                "Glance HID write attempts=0",
                "ExitCode=0"
            ]
        );
    }

    #[test]
    fn duplicate_launch_opens_or_reuses_without_queueing_another_form() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let idle = Panel::Settings { editing: false };
        let editing = Panel::Settings { editing: true };
        let opened = idle.request_settings(&tx).unwrap();
        assert_eq!(opened, editing);
        assert_eq!(opened.request_settings(&tx), Ok(editing));
        assert_eq!(rx.try_recv(), Ok(Event::Settings));
        assert!(rx.try_recv().is_err());
        assert_eq!(editing.request_settings(&tx), Ok(editing));
        assert_eq!(rx.try_recv(), Ok(Event::Settings));
        drop(rx);
        assert!(editing.request_settings(&tx).is_err());
    }

    #[test]
    fn launch_request_never_reopens_a_closing_or_device_trial() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        for panel in [
            Panel::Closing,
            Panel::Hardware(Some(true)),
            Panel::Pilot(Pilot::Active),
            Panel::Mix,
            Panel::Tuning(Tune::Active),
        ] {
            assert_eq!(panel.request_settings(&tx), Ok(panel));
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn stability_only_allows_immediate_exit_and_ignores_manual_or_stale_commands() {
        let panel = Panel::Stability;
        let sessions = PilotSessions::new(panel);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        assert_eq!(panel.action(), None);
        assert_eq!(panel.request_settings(&tx), Ok(panel));
        assert!(rx.try_recv().is_err());
        for opened in [panel, Panel::Pilot(Pilot::Active)] {
            for command in [0, 1, 3, 4] {
                assert_eq!(panel.select(opened, command), Ok(None));
            }
            assert_eq!(panel.select(opened, 2), Ok(Some(Event::Interrupted)));
        }
        for active in [true, false] {
            assert_eq!(panel.acknowledged(Change::Active(active)), None);
            assert_eq!(panel.acknowledged(Change::Editing(active)), None);
        }
        let flag = sessions.bind().unwrap();
        sessions.advance(Cycle::Frame).unwrap();
        for event in [Event::Settings, Event::Pause, Event::Resume] {
            assert_eq!(panel.reserve(event), panel);
            assert!(sessions.transition(event).is_err());
        }
        assert!(!flag.load(Ordering::Acquire));
        let pilot = PilotSessions::new(Panel::Pilot(Pilot::Starting));
        let bound = pilot.bind().unwrap();
        for step in [Cycle::Frame, Cycle::Pause, Cycle::Released, Cycle::Resume] {
            assert!(pilot.advance(step).is_err());
        }
        assert!(!bound.load(Ordering::Acquire));
    }

    #[test]
    fn stability_requires_each_frame_and_verified_release_before_one_fresh_binding() {
        use Stability::*;
        let sessions = PilotSessions::new(Panel::Stability);
        let check = |phase, allowed| {
            for step in [Cycle::Frame, Cycle::Pause, Cycle::Released, Cycle::Resume] {
                if Some(step) != allowed {
                    assert!(
                        sessions.advance(step).is_err(),
                        "{phase:?} accepted {step:?}"
                    );
                }
            }
            assert_eq!(sessions.progress(), Some(phase));
        };
        check(Starting, None);
        let mut flag = sessions.bind().unwrap();
        check(Starting, Some(Cycle::Frame));
        sessions.advance(Cycle::Frame).unwrap();
        for n in 0..CYCLES {
            check(Active(n), Some(Cycle::Pause));
            assert!(!flag.load(Ordering::Acquire));
            sessions.advance(Cycle::Pause).unwrap();
            assert!(flag.load(Ordering::Acquire));
            check(Pausing(n), Some(Cycle::Released));
            assert!(sessions.bind().is_err());
            sessions.advance(Cycle::Released).unwrap();
            check(Paused(n), Some(Cycle::Resume));
            assert!(sessions.bind().is_err());
            sessions.advance(Cycle::Resume).unwrap();
            check(Resuming(n), None);
            let next = sessions.bind().unwrap();
            assert!(sessions.bind().is_err());
            assert!(!Arc::ptr_eq(&flag, &next));
            assert!(flag.load(Ordering::Acquire));
            flag = next;
            check(Resuming(n), Some(Cycle::Frame));
            sessions.advance(Cycle::Frame).unwrap();
        }
        check(Active(CYCLES), None);
        assert!(!flag.load(Ordering::Acquire));
        assert_eq!(
            sessions.progress().unwrap().label(),
            "자동 재개 10/10회 완료 · 준비 2분 · 측정 10분"
        );
        sessions.transition(Event::Interrupted).unwrap();
        assert!(flag.load(Ordering::Acquire));
    }

    #[test]
    fn stability_stop_closes_every_gap_between_binding_release_and_resume() {
        // None is a binding attempt before the first frame of each session.
        let actions = [
            None,
            Some(Cycle::Frame),
            Some(Cycle::Pause),
            Some(Cycle::Released),
            Some(Cycle::Resume),
            None,
            Some(Cycle::Frame),
        ];
        for end in [Event::Interrupted, Event::Exit] {
            for stop_after in 0..=actions.len() {
                let sessions = PilotSessions::new(Panel::Stability);
                let ui = sessions.clone();
                let mut flags = Vec::new();
                for &action in &actions[..stop_after] {
                    match action {
                        None => flags.push(sessions.bind().unwrap()),
                        Some(step) => sessions.advance(step).unwrap(),
                    }
                }
                ui.transition(end).unwrap();
                assert!(flags.iter().all(|flag| flag.load(Ordering::Acquire)));
                for step in [Cycle::Frame, Cycle::Pause, Cycle::Released, Cycle::Resume] {
                    assert!(sessions.advance(step).is_err());
                }
                assert!(sessions.bind().is_err());
            }
        }
    }

    #[test]
    fn pilot_allows_pause_and_resume_only_after_device_acknowledgement() {
        use Pilot::*;
        let pilot = Panel::Pilot;
        for state in [Starting, Resuming] {
            let pending = pilot(state);
            assert_eq!(pending.acknowledged(Change::Active(false)), None);
            assert_eq!(
                pending.acknowledged(Change::Active(true)),
                Some(pilot(Active))
            );
        }
        let active = pilot(Active);
        assert_eq!(active.select(active, 1), Ok(Some(Event::Pause)));
        let pausing = active.reserve(Event::Pause);
        assert_eq!(pausing, pilot(Pausing));
        assert_eq!(pausing.acknowledged(Change::Active(true)), None);
        let paused = pausing.acknowledged(Change::Active(false)).unwrap();
        assert_eq!(paused, pilot(Paused));
        assert_eq!(paused.select(paused, 1), Ok(Some(Event::Resume)));
        assert_eq!(paused.reserve(Event::Resume), pilot(Resuming));
        assert_eq!(active.select(paused, 1), Ok(None));
        assert_eq!(paused.select(active, 1), Ok(None));
        for p in [Starting, Pausing, Resuming].map(pilot) {
            assert!(p.action().is_none());
            assert_eq!(p.select(active, 1), Ok(None));
            assert_eq!(active.select(p, 1), Ok(None));
        }
        for p in [Starting, Active, Pausing, Paused, Resuming].map(pilot) {
            let exit = if matches!(p, Panel::Pilot(Starting | Resuming)) {
                Event::Interrupted
            } else {
                assert_eq!(p.reserve(Event::Exit), Panel::Closing);
                Event::Exit
            };
            assert_eq!(p.select(p, 2), Ok(Some(exit)));
            assert_eq!(p.select(active, 2), Ok(Some(exit)));
            assert_eq!(p.acknowledged(Change::Editing(true)), None);
            assert!(p.select(p, 3).is_err());
            assert_eq!(Panel::Closing.select(p, 2), Ok(None));
        }
        for active in [true, false] {
            assert_eq!(Panel::Closing.acknowledged(Change::Active(active)), None);
        }
    }

    #[test]
    fn pilot_only_accepts_brightness_from_an_active_menu() {
        use Pilot::*;
        let pilot = Panel::Pilot;
        let active = pilot(Active);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        for state in [
            Starting,
            Active,
            OpeningEditor,
            Editing,
            Pausing,
            Paused,
            Resuming,
        ] {
            let panel = pilot(state);
            assert_eq!(panel.request_settings(&tx), Ok(panel));
            if panel == active {
                assert_eq!(panel.select(panel, 4), Ok(Some(Event::Settings)));
            } else {
                assert_eq!(panel.select(panel, 4), Ok(None));
                assert_eq!(panel.select(active, 4), Ok(None));
                assert_eq!(active.select(panel, 4), Ok(None));
            }
            if state != OpeningEditor {
                assert_eq!(panel.acknowledged(Change::Editing(true)), None);
            }
            if state != Editing {
                assert_eq!(panel.acknowledged(Change::Editing(false)), None);
            }
        }
        assert!(rx.try_recv().is_err());
        for panel in [
            Panel::Mix,
            Panel::Hardware(Some(true)),
            Panel::Tuning(Tune::Active),
            Panel::Settings { editing: false },
        ] {
            assert_eq!(panel.select(panel, 4), Err(()));
        }
        assert_eq!(Panel::Closing.select(active, 4), Ok(None));
    }

    #[test]
    fn pilot_reserves_one_editor_until_both_acknowledgements_arrive_in_order() {
        use Pilot::*;
        let pilot = Panel::Pilot;
        let active = pilot(Active);
        let mut current = active;
        for _ in 0..3 {
            let command = current.select(active, 4).unwrap().unwrap();
            let pending = current.reserve(command);
            assert_eq!(pending, pilot(OpeningEditor));
            assert_eq!(pending.acknowledged(Change::Editing(false)), None);
            let editing = pending.acknowledged(Change::Editing(true)).unwrap();
            assert_eq!(editing, pilot(Editing));
            for locked in [pending, editing] {
                assert_eq!(locked.action(), None);
                assert_eq!(locked.select(locked, 1), Ok(None));
                assert_eq!(locked.select(active, 1), Ok(None));
                assert_eq!(active.select(locked, 1), Ok(None));
                assert_eq!(locked.select(locked, 2), Ok(Some(Event::Interrupted)));
                assert_eq!(locked.select(active, 2), Ok(Some(Event::Interrupted)));
                assert_eq!(locked.acknowledged(Change::Active(false)), None);
                assert_eq!(locked.acknowledged(Change::Active(true)), None);
            }
            current = editing.acknowledged(Change::Editing(false)).unwrap();
            assert_eq!(current, active);
            assert_eq!(current.select(active, 1), Ok(Some(Event::Pause)));
        }
    }

    #[test]
    fn pilot_brightness_keeps_the_current_input_binding_until_pause_or_exit() {
        for end in [Event::Pause, Event::Interrupted, Event::Exit] {
            let sessions = PilotSessions::new(Panel::Pilot(Pilot::Starting));
            assert!(sessions.transition(Event::Settings).is_err());
            let flag = sessions.bind().unwrap();
            for _ in 0..3 {
                sessions.transition(Event::Settings).unwrap();
                assert!(!flag.load(Ordering::Acquire));
                assert!(sessions.bind().is_err());
            }
            sessions.transition(end).unwrap();
            assert!(flag.load(Ordering::Acquire));
            assert!(sessions.transition(Event::Settings).is_err());
            assert!(sessions.bind().is_err());
        }
    }

    #[test]
    fn pilot_never_rearms_a_held_flag_or_binds_twice() {
        let owner = PilotSessions::new(Panel::Pilot(Pilot::Starting));
        let ui = owner.clone();
        let first = owner.bind().unwrap();
        assert!(owner.bind().is_err());
        assert!(!first.load(Ordering::Acquire));
        ui.transition(Event::Pause).unwrap();
        assert!(first.load(Ordering::Acquire));
        assert!(owner.bind().is_err());
        ui.transition(Event::Resume).unwrap();
        let second = owner.bind().unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(first.load(Ordering::Acquire));
        assert!(!second.load(Ordering::Acquire));
        ui.transition(Event::Exit).unwrap();
        assert!(second.load(Ordering::Acquire));
        assert!(ui.transition(Event::Resume).is_err());
        assert!(owner.bind().is_err());
    }

    #[test]
    fn pilot_exit_and_interruption_prevent_future_bindings_even_between_sessions() {
        for command in [Event::Exit, Event::Interrupted] {
            for steps in 0..=3 {
                let sessions = PilotSessions::new(Panel::Pilot(Pilot::Starting));
                let flag = (steps > 0).then(|| sessions.bind().unwrap());
                if steps > 1 {
                    sessions.transition(Event::Pause).unwrap();
                }
                if steps > 2 {
                    sessions.transition(Event::Resume).unwrap();
                }
                sessions.transition(command).unwrap();
                assert!(flag.is_none_or(|value| value.load(Ordering::Acquire)));
                assert!(sessions.bind().is_err());
                assert!(sessions.transition(Event::Resume).is_err());
            }
        }
    }

    #[test]
    fn mixed_trial_offers_only_exit_and_sets_the_stop_flag_immediately() {
        let mix = Panel::Mix;
        assert_eq!(mix.action(), None);
        assert_eq!(mix.acknowledged(Change::Active(true)), None);
        assert_eq!(mix.select(mix, 1), Ok(None));
        // Interruption closes the audio gate before the owner reads its queue.
        assert_eq!(mix.select(mix, 2), Ok(Some(Event::Interrupted)));
        assert_eq!(mix.select(mix, 3), Err(()));
    }

    #[test]
    fn tuning_menu_serializes_edits_pause_and_resume_across_multiple_cycles() {
        use Panel::Tuning;
        use Tune::*;
        let starting = Tuning(Starting);
        let editing = starting.acknowledged(Change::Editing(true)).unwrap();
        assert_eq!(editing, Tuning(Editing));
        let mut active = editing.acknowledged(Change::Editing(false)).unwrap();
        for _ in 0..3 {
            assert_eq!(active, Tuning(Active));
            assert_eq!(active.select(active, 1), Ok(Some(Event::Settings)));
            assert_eq!(active.reserve(Event::Settings), editing);
            assert_eq!(editing.acknowledged(Change::Editing(false)), Some(active));
            assert_eq!(active.select(active, 3), Ok(Some(Event::Pause)));
            let pausing = active.reserve(Event::Pause);
            assert_eq!(pausing, Tuning(Pausing));
            let paused = pausing.acknowledged(Change::Active(false)).unwrap();
            assert_eq!(paused, Tuning(Paused));
            assert_eq!(paused.select(paused, 1), Ok(Some(Event::Resume)));
            assert!(paused.select(paused, 3).is_err());
            assert_eq!(paused.acknowledged(Change::Editing(false)), None);
            assert_eq!(paused.select(paused, 2), Ok(Some(Event::Exit)));
            let resuming = paused.reserve(Event::Resume);
            assert_eq!(resuming, Tuning(Resuming));
            active = resuming.acknowledged(Change::Active(true)).unwrap();
        }
        assert_eq!(active.select(active, 2), Ok(Some(Event::Exit)));
        assert_eq!(active.reserve(Event::Exit), Panel::Closing);
    }

    #[test]
    fn tuning_transition_blocks_stale_actions_but_never_blocks_exit() {
        use Panel::Tuning;
        use Tune::*;
        let active = Tuning(Active);
        for state in [Starting, Editing, Pausing, Resuming].map(Tuning) {
            assert!(state.action().is_none());
            assert_eq!(state.select(state, 1), Ok(None));
            assert_eq!(state.select(state, 2), Ok(Some(Event::Interrupted)));
            assert_eq!(state.select(active, 1), Ok(None));
            assert_eq!(state.select(active, 3), Ok(None));
            assert_eq!(active.select(state, 1), Ok(None));
        }
        assert_eq!(Tuning(Starting).acknowledged(Change::Active(true)), None);
        assert_eq!(Tuning(Editing).acknowledged(Change::Active(false)), None);
        assert_eq!(Tuning(Pausing).acknowledged(Change::Active(true)), None);
        assert_eq!(Tuning(Resuming).acknowledged(Change::Active(false)), None);
        assert_eq!(Panel::Closing.acknowledged(Change::Editing(false)), None);
    }

    #[test]
    fn editing_disables_only_open_and_keeps_device_commands_separate() {
        let idle = Panel::Settings { editing: false };
        let editing = Panel::Settings { editing: true };
        assert_eq!(idle.select(idle, 1), Ok(Some(Event::Settings)));
        assert_eq!(editing.select(editing, 1), Ok(None));
        for panel in [idle, editing] {
            assert_eq!(panel.select(panel, 0), Ok(None));
            assert_eq!(idle.select(panel, 2), Ok(Some(Event::Exit)));
            assert_eq!(editing.select(panel, 2), Ok(Some(Event::Interrupted)));
            assert!(panel.select(panel, 3).is_err());
        }
        assert_eq!(idle.select(editing, 1), Ok(None));
        assert_eq!(editing.select(idle, 1), Ok(None));
        let active = Panel::Hardware(Some(true));
        let paused = Panel::Hardware(Some(false));
        assert_eq!(active.select(active, 1), Ok(Some(Event::Pause)));
        assert_eq!(paused.select(paused, 1), Ok(Some(Event::Resume)));
    }
}

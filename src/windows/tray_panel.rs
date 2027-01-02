//! Pure menu policy shared by the native tray and device-free tests.
use crate::tray_trial::Event;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
    mpsc::{SyncSender, TrySendError},
};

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
    Pausing,
    Paused,
    Resuming,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Panel {
    // Hold back the hardware menu until the owner acknowledges the transition.
    Hardware(Option<bool>),
    Settings { editing: bool },
    Tuning(Tune),
    Mix,
    Pilot(Pilot),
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
            (Self::Pilot(Pilot::Active), Event::Pause) => Self::Pilot(Pilot::Pausing),
            (Self::Pilot(Pilot::Paused), Event::Resume) => Self::Pilot(Pilot::Resuming),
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
            1 | 3 if self != opened => Ok(None),
            1 => Ok(self.action()),
            2 if matches!(
                self,
                Self::Mix
                    | Self::Pilot(Pilot::Starting | Pilot::Resuming)
                    | Self::Settings { editing: true }
                    | Self::Tuning(Tune::Starting | Tune::Editing | Tune::Pausing | Tune::Resuming)
            ) =>
            {
                Ok(Some(Event::Interrupted))
            }
            2 => Ok(Some(Event::Exit)),
            3 if self == Self::Tuning(Tune::Active) => Ok(Some(Event::Pause)),
            _ => Err(()),
        }
    }
}

// The owner can bind once at startup and once per accepted Resume.
// Serialize binding with the icon thread's close so an Exit racing startup
// either rejects the bind or revokes its flag. No I/O while holding the lock.
#[derive(Clone)]
pub(super) struct PilotSessions(Arc<Mutex<Binding>>);

enum Binding {
    Ready,
    Bound(Arc<AtomicBool>),
    Paused,
    Closed,
}

impl PilotSessions {
    pub(super) fn new(initial: Panel) -> Self {
        Self(Arc::new(Mutex::new(
            if initial == Panel::Pilot(Pilot::Starting) {
                Binding::Ready
            } else {
                Binding::Closed
            },
        )))
    }

    fn binding(&self) -> MutexGuard<'_, Binding> {
        self.0.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub(super) fn bind(&self) -> Result<Arc<AtomicBool>, ()> {
        let mut binding = self.binding();
        if !matches!(*binding, Binding::Ready) {
            return Err(());
        }
        let stop = Arc::new(AtomicBool::new(false));
        *binding = Binding::Bound(stop.clone());
        Ok(stop)
    }

    pub(super) fn transition(&self, event: Event) -> Result<(), ()> {
        let mut binding = self.binding();
        let next = match (&*binding, event) {
            (_, Event::Interrupted | Event::Exit) => Binding::Closed,
            (Binding::Bound(_), Event::Pause) => Binding::Paused,
            (Binding::Paused, Event::Resume) => Binding::Ready,
            _ => return Err(()),
        };
        if let Binding::Bound(stop) = &*binding {
            stop.store(true, Ordering::Release);
        }
        *binding = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

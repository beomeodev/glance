//! Pure menu policy shared by the native tray and device-free tests.
use crate::tray_trial::Event;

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
pub(super) enum Panel {
    // Hold back the hardware menu until the owner acknowledges the transition.
    Hardware(Option<bool>),
    Settings { editing: bool },
    Tuning(Tune),
    Mix,
    Pilot,
    Closing,
}

impl Panel {
    pub(super) fn action(self) -> Option<Event> {
        match self {
            Self::Hardware(Some(true)) => Some(Event::Pause),
            Self::Hardware(Some(false)) | Self::Tuning(Tune::Paused) => Some(Event::Resume),
            Self::Settings { editing: false } | Self::Tuning(Tune::Active) => Some(Event::Settings),
            _ => None,
        }
    }

    // Apply only the acknowledgement expected for the transition in flight.
    // A delayed editor message cannot enable commands on a paused keyboard.
    pub(super) fn acknowledged(self, change: Change) -> Option<Self> {
        match (self, change) {
            (Self::Hardware(_), Change::Active(active)) => Some(Self::Hardware(Some(active))),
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
            0 => Ok(None),
            1 | 3 if self != opened => Ok(None),
            1 => Ok(self.action()),
            2 if matches!(
                self,
                Self::Mix
                    | Self::Pilot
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pilot_requires_no_clicks_or_editor_and_closes_the_gate_on_exit() {
        let panel = Panel::Pilot;
        assert_eq!(panel.action(), None);
        assert_eq!(panel.select(panel, 2), Ok(Some(Event::Interrupted)));
        assert!(panel.acknowledged(Change::Active(true)).is_none());
        assert!(panel.select(panel, 3).is_err());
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

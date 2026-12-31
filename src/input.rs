//! Pure input policy. Only selected controls enter this layer. A caller must
//! disconnect on lock, suspend, input loss or device removal, and connect with
//! a fresh baseline after recovery. No effect performs I/O.

use crate::{
    config::{self, Actions, Config, NormalAction},
    session::{CopyRequest, Shell},
};

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Normal(NormalAction),
    Copy(CopyRequest),
    PlayPause,
    /// Positive lines scroll up, negative lines down.
    Scroll(i16),
    Desktop,
    Volume(Direction),
}

// Each device owns its own generation and previous button snapshot.
#[derive(Default)]
struct Reports<T> {
    generation: u64,
    connected: bool,
    previous: Option<T>,
}

impl<T> Reports<T> {
    fn connect(&mut self) -> u64 {
        self.generation += 1;
        self.connected = true;
        self.previous = None;
        self.generation
    }

    fn current(&self, generation: u64) -> bool {
        self.connected && self.generation == generation
    }

    fn update(&mut self, generation: u64, snapshot: T) -> Option<T> {
        if !self.current(generation) {
            return None;
        }
        self.previous.replace(snapshot)
    }
}

/// The generation identifies the foreground window and its current focus.
/// Replacing either must rotate it, including away-and-back transitions.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Foreground {
    Unknown,
    Normal(u64),
    Terminal(u64, Option<Shell>),
}

#[derive(Default, Clone, Copy)]
pub struct Keys {
    pub g: [bool; 6],
    pub dial: bool,
}

enum Button {
    G(usize, Option<CopyRequest>),
    Dial,
}

/// Consumed by resolve after the caller rechecks foreground and session.
pub struct Press {
    generation: u64,
    foreground: Foreground,
    button: Button,
}

#[derive(Default)]
pub struct Keyboard {
    reports: Reports<Keys>,
}

impl Keyboard {
    pub fn connect(&mut self) -> u64 {
        self.reports.connect()
    }

    pub fn disconnect(&mut self) {
        self.reports.connected = false;
    }

    pub fn keys(
        &mut self,
        generation: u64,
        keys: Keys,
        foreground: Foreground,
        ssh: &config::Ssh,
    ) -> Vec<Press> {
        let Some(old) = self.reports.update(generation, keys) else {
            return Vec::new();
        };
        let mut pressed = Vec::new();
        let edge = |button| Press {
            generation,
            foreground,
            button,
        };
        for (i, down) in keys.g.into_iter().enumerate() {
            if down && !old.g[i] {
                let request = match foreground {
                    Foreground::Terminal(_, Some(shell))
                        if !keys.dial && keys.g.iter().filter(|&&key| key).count() == 1 =>
                    {
                        CopyRequest::new(i as u8 + 1, shell, ssh)
                    }
                    _ => None,
                };
                pressed.push(edge(Button::G(i, request)));
            }
        }
        if keys.dial && !old.dial {
            pressed.push(edge(Button::Dial));
        }
        pressed
    }

    pub fn resolve(&self, press: Press, current: Foreground, cfg: &Config) -> Option<Action> {
        if !self.reports.current(press.generation)
            || current != press.foreground
            || current == Foreground::Unknown
        {
            return None;
        }
        let Button::G(i, request) = press.button else {
            return Some(Action::PlayPause);
        };
        match current {
            Foreground::Normal(_) => {
                let action = cfg.actions.normal[i];
                (action != NormalAction::None).then_some(Action::Normal(action))
            }
            Foreground::Terminal(_, Some(_)) => {
                request.filter(|r| r.authorized(&cfg.ssh)).map(Action::Copy)
            }
            _ => None,
        }
    }

    /// Only deltas from the left dial. Coalesce multiple notches into a single effect.
    pub fn turn(&self, generation: u64, clockwise_steps: i8, actions: &Actions) -> Option<Action> {
        if !self.reports.current(generation) || clockwise_steps == 0 {
            return None;
        }
        Some(Action::Scroll(
            -i16::from(clockwise_steps) * i16::from(actions.dial_scroll_lines),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// Percent points on the Windows endpoint scalar. Mute is independent.
pub fn volume(current: u8, direction: Direction) -> u8 {
    let p = current.min(100);
    match direction {
        Direction::Up if p < 10 => p + 1,
        Direction::Up => (p + 2).min(100),
        Direction::Down if p <= 10 => p.saturating_sub(1),
        Direction::Down => (p - 2).max(10),
    }
}

#[derive(Default, Clone, Copy)]
pub struct MouseButtons {
    pub front: bool,
    pub back: bool,
    pub thumb: bool,
}

/// Bound damage from a lost release even when no disconnect is reported.
pub const MAX_HOLD_MS: u64 = 10_000;

struct Repeat {
    direction: Direction,
    next_ms: u64,
    stop_ms: u64,
    interval_ms: u64,
}

#[derive(Default)]
pub struct Mouse {
    reports: Reports<MouseButtons>,
    repeat: Option<Repeat>,
}

impl Mouse {
    pub fn connect(&mut self) -> u64 {
        self.cancel_repeat();
        self.reports.connect()
    }

    pub fn disconnect(&mut self) {
        self.cancel_repeat();
        self.reports.connected = false;
    }

    /// Also call on default endpoint change or audio error. Both side buttons
    /// must be released before another repeat can start.
    pub fn cancel_repeat(&mut self) {
        self.repeat = None;
    }

    pub fn buttons(
        &mut self,
        generation: u64,
        keys: MouseButtons,
        now_ms: u64,
        settings: &config::Mouse,
    ) -> Vec<Action> {
        let Some(old) = self.reports.update(generation, keys) else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        if keys.thumb && !old.thumb {
            effects.push(Action::Desktop);
        }
        if keys.front == old.front && keys.back == old.back {
            return effects;
        }

        self.cancel_repeat();
        if !old.front && !old.back && keys.front != keys.back {
            let direction = if keys.front {
                Direction::Up
            } else {
                Direction::Down
            };
            effects.push(Action::Volume(direction));
            self.repeat = Some(Repeat {
                direction,
                next_ms: now_ms.saturating_add(settings.hold_delay_ms),
                stop_ms: now_ms.saturating_add(MAX_HOLD_MS),
                interval_ms: settings.repeat_ms,
            });
        }
        effects
    }

    pub fn deadline_ms(&self) -> Option<u64> {
        self.repeat.as_ref().map(|r| r.next_ms.min(r.stop_ms))
    }

    /// Called only at timer deadlines. A late callback never replays a backlog.
    pub fn tick(&mut self, generation: u64, now_ms: u64) -> Option<Action> {
        if !self.reports.current(generation) {
            return None;
        }
        let repeat = self.repeat.as_mut()?;
        if now_ms >= repeat.stop_ms {
            self.cancel_repeat();
            return None;
        }
        if now_ms < repeat.next_ms {
            return None;
        }
        repeat.next_ms = now_ms.saturating_add(repeat.interval_ms);
        Some(Action::Volume(repeat.direction))
    }
}

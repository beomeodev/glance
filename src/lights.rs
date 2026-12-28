//! Logical colors only. No physical LED offsets are trusted yet.
use crate::{
    config::{Colors, Lights, Rgb},
    reachability::Status,
};

pub const OFF: Rgb = [0; 3];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Korean,
    English,
    #[default]
    Unknown,
}

impl Language {
    /// Letters and space, then top-row digits and punctuation.
    pub(crate) fn zone_colors(self, blue: Rgb, orange: Rgb, unknown: Rgb) -> [Rgb; 2] {
        match self {
            Self::Korean => [blue; 2],
            Self::English => [orange, OFF],
            Self::Unknown => [unknown; 2],
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct Focus {
    pub language: Language,
    /// Editor overwrite mode, never inferred from an Insert keystroke.
    pub overwrite: Option<bool>,
}

#[derive(Default, Clone, Copy)]
pub struct Locks {
    pub caps: Option<bool>,
    pub num: Option<bool>,
    pub scroll: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Gauge {
    #[default]
    Unknown,
    Bars(usize),
}

impl Gauge {
    fn sample(value: Option<f64>) -> Self {
        match value {
            Some(v) if (0.0..=100.0).contains(&v) => Self::Bars(
                1 + usize::from(v >= 25.) + usize::from(v >= 50.) + usize::from(v >= 75.),
            ),
            _ => Self::Unknown,
        }
    }

    fn row(self, c: &Colors) -> [Rgb; 4] {
        let Self::Bars(count) = self else {
            return [c.unknown; 4];
        };
        let mut row = [OFF; 4];
        row[..count].fill(match count {
            1 | 2 => c.green,
            3 => c.yellow,
            _ => c.red,
        });
        row
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Unified,
    BatteryStatus,
    Bluetooth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charge {
    Charging,
    Full,
    Discharging,
    Unknown,
}

#[derive(Clone, Copy)]
pub enum Reading {
    /// Only a verified percentage belongs here. Coarse levels use None.
    Report {
        source: Source,
        percent: Option<u8>,
        charge: Charge,
    },
    Sleeping,
    Failed,
}

#[derive(Default)]
struct Battery {
    last: Option<(u8, Source, u64)>,
    charging_since: Option<u64>,
}

impl Battery {
    fn update(&mut self, reading: Reading, at: u64) {
        if let Reading::Report {
            source,
            percent,
            charge,
        } = reading
        {
            if let Some(p @ 0..=100) = percent {
                self.last = Some((p, source, at));
            }
            if charge == Charge::Charging {
                self.charging_since.get_or_insert(at);
                return;
            }
        }
        // Preserve the last known percentage, never assume continued charging.
        self.charging_since = None;
    }

    fn digits(&self, lights: &Lights, now: u64) -> [Rgb; 10] {
        let c = lights.colors;
        if let Some(start) = self.charging_since {
            let half = now.saturating_sub(start) / lights.charge_half_period_ms;
            return [if half.is_multiple_of(2) { c.green } else { OFF }; 10];
        }
        let mut digits = [OFF; 10];
        if let Some((p, _, _)) = self.last {
            let i = usize::from((p / 10).min(9));
            digits[i] = match i {
                0 => c.red,
                1..=3 => c.orange,
                4..=6 => c.yellow,
                _ => c.blue,
            };
        }
        digits
    }
}

/// One owner per logical key. Characters are physical US key labels, not typed text.
pub enum Key {
    Character(char),
    F(u8),
    G(u8),
    Numpad(u8),
    Caps,
    Num,
    Scroll,
    Insert,
    Other,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    letters_space: Rgb,
    numbers_symbols: Rgb,
    locks: [Rgb; 4],
    function: [[Rgb; 4]; 3],
    g: Rgb,
    digits: [Rgb; 10],
    other: Rgb,
}

impl Frame {
    pub fn color(&self, key: Key) -> Rgb {
        match key {
            Key::Character('A'..='Z' | ' ') => self.letters_space,
            Key::Character(
                '0'..='9' | '`' | '-' | '=' | '[' | ']' | '\\' | ';' | '\'' | ',' | '.' | '/',
            ) => self.numbers_symbols,
            Key::F(i @ 1..=12) => self.function[usize::from((i - 1) / 4)][usize::from((i - 1) % 4)],
            Key::G(1..=6) => self.g,
            Key::Numpad(i @ 0..=9) => self.digits[usize::from(i)],
            Key::Caps => self.locks[0],
            Key::Num => self.locks[1],
            Key::Scroll => self.locks[2],
            Key::Insert => self.locks[3],
            _ => self.other,
        }
    }
}

/// Ordered observations within a replaceable source (focus or device).
#[derive(Default)]
struct Stream<T> {
    generation: u64,
    last_ms: Option<u64>,
    value: T,
}

impl<T: Default> Stream<T> {
    fn reset(&mut self) -> u64 {
        self.generation += 1;
        self.last_ms = None;
        self.value = T::default();
        self.generation
    }

    fn accept(&mut self, generation: u64, at: u64) -> Option<&mut T> {
        if generation == 0
            || generation != self.generation
            || self.last_ms.is_some_and(|last| last > at)
        {
            return None;
        }
        self.last_ms = Some(at);
        Some(&mut self.value)
    }
}

/// All times are monotonic milliseconds. Call frame only on changes or deadlines.
#[derive(Default)]
pub struct Dashboard {
    last_activity: u64,
    focus: Stream<Focus>,
    battery: Stream<Battery>,
    gauges: [Gauge; 3],
    pub locks: Locks,
    pub ssh: Status,
}

impl Dashboard {
    pub fn activity(&mut self, at: u64) {
        self.last_activity = self.last_activity.max(at);
    }

    pub fn focus_changed(&mut self) -> u64 {
        self.focus.reset()
    }

    pub fn ime(&mut self, generation: u64, at: u64, focus: Focus) {
        if let Some(state) = self.focus.accept(generation, at) {
            *state = focus;
        }
    }

    /// Invalidate on detach, replacement or new connection. Sleep is a Reading.
    pub fn mouse_changed(&mut self) -> u64 {
        self.battery.reset()
    }

    pub fn battery(&mut self, generation: u64, at: u64, reading: Reading) {
        if let Some(battery) = self.battery.accept(generation, at) {
            battery.update(reading, at);
        }
    }

    pub fn last_percent(&self) -> Option<(u8, Source, u64)> {
        self.battery.value.last
    }

    /// CPU, physical RAM, GPU. Return true only if the visible gauge state changed.
    pub fn metrics(&mut self, values: [Option<f64>; 3]) -> bool {
        let new = values.map(Gauge::sample);
        let changed = new != self.gauges;
        self.gauges = new;
        changed
    }

    fn idle(&self, l: &Lights, now: u64) -> (u8, Option<u64>) {
        if !l.idle_enabled {
            return (100, None);
        }
        let dim = self
            .last_activity
            .saturating_add(l.dim_after_seconds * 1000);
        let off = self
            .last_activity
            .saturating_add(l.off_after_seconds * 1000);
        if now < dim {
            (100, Some(dim))
        } else if now < off {
            (l.dim_factor_pct, Some(off))
        } else {
            (0, None)
        }
    }

    pub fn wake_ms(&self, l: &Lights, now: u64) -> Option<u64> {
        let (factor, boundary) = self.idle(l, now);
        if l.brightness_pct == 0 || factor == 0 {
            return None;
        }
        let blink = self.battery.value.charging_since.and_then(|start| {
            let half = l.charge_half_period_ms;
            now.checked_add(half - now.saturating_sub(start) % half)
        });
        boundary.into_iter().chain(blink).min()
    }

    pub fn frame(&self, l: &Lights, now: u64) -> Frame {
        let power = u32::from(l.brightness_pct) * u32::from(self.idle(l, now).0);
        if power == 0 {
            return Frame::default();
        }
        // Round once after combining global brightness, idle and relative intensity.
        let scale = |rgb: Rgb, relative: u8| {
            rgb.map(|x| ((u32::from(x) * power * u32::from(relative) + 500_000) / 1_000_000) as u8)
        };
        let lit = |rgb| scale(rgb, 100);
        let c = l.colors;
        let focus = self.focus.value;
        let [letters_space, numbers_symbols] = focus
            .language
            .zone_colors(c.blue, c.orange, c.unknown)
            .map(lit);
        Frame {
            letters_space,
            numbers_symbols,
            locks: [
                self.locks.caps,
                self.locks.num,
                self.locks.scroll,
                focus.overwrite,
            ]
            .map(|state| {
                lit(match state {
                    Some(true) => c.red,
                    Some(false) => c.green,
                    None => c.unknown,
                })
            }),
            function: self.gauges.map(|g| g.row(&c).map(lit)),
            g: lit(match self.ssh {
                Status::Up => c.green,
                Status::Down => c.red,
                Status::Unknown => c.unknown,
            }),
            digits: self.battery.value.digits(l, now).map(lit),
            other: scale([255; 3], l.unassigned_white_pct),
        }
    }
}

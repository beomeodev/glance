//! Route only live, same-slot HID++ notifications. The receiver thread can
//! discard verified background events before they compete with a release.
//! Keep counts and a sanitized first rejection, never report bodies.
use std::{
    fmt,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Button,
    Background,
    Wheel { rotation: i16, active: bool },
    Stop,
}

#[derive(Debug)]
enum Rejection {
    Format,
    Slot,
    InvalidMap,
    Reserved(u8),
    Reply(u8, u8),
    Unknown(u8, u8),
    InvalidEvent(u8, u8),
}

#[derive(Default)]
struct Count(AtomicUsize);

impl Count {
    fn increment(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn skip(&self) -> Route {
        self.increment();
        Route::Background
    }

    fn get(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

pub(crate) struct Reports {
    slot: u8,
    buttons: u8,
    battery: Option<u8>,
    wheel: Option<u8>,
    batteries: Count,
    wheels: Count,
    auxiliary: Count,
    blocked: OnceLock<Rejection>,
}

impl Reports {
    pub(crate) fn new(slot: u8, buttons: u8, battery: Option<u8>, wheel: Option<u8>) -> Self {
        Self {
            slot,
            buttons,
            battery,
            wheel,
            batteries: Count::default(),
            wheels: Count::default(),
            auxiliary: Count::default(),
            blocked: OnceLock::new(),
        }
    }

    pub(super) fn buttons(&self) -> (u8, u8) {
        (self.slot, self.buttons)
    }

    pub(crate) fn background(&self, bytes: &[u8; 20]) -> bool {
        matches!(self.route(bytes), Route::Background | Route::Wheel { .. })
    }

    pub(super) fn route(&self, bytes: &[u8]) -> Route {
        let reject = |reason| {
            let _ = self.blocked.set(reason);
            Route::Stop
        };
        let [0x11, slot, index, command, rest @ ..] = bytes else {
            return reject(Rejection::Format);
        };
        if rest.len() != 16 {
            return reject(Rejection::Format);
        }
        if *slot != self.slot || !(1..=6).contains(slot) {
            return reject(Rejection::Slot);
        }
        let (index, command) = (*index, *command);
        if !(1..0x40).contains(&index) {
            return reject(Rejection::Reserved(index));
        }
        if self.battery == Some(self.buttons)
            || self.wheel == Some(self.buttons)
            || (self.wheel.is_some() && self.wheel == self.battery)
            || !(1..0x40).contains(&self.buttons)
        {
            return reject(Rejection::InvalidMap);
        }
        if command & 0x0f != 0 {
            return reject(Rejection::Reply(index, command));
        }
        if index == self.buttons {
            return match command {
                0 => Route::Button, // Includes an empty CID list: a release.
                0x10 | 0x20 => self.auxiliary.skip(),
                _ => reject(Rejection::InvalidEvent(index, command)),
            };
        }
        if Some(index) == self.battery {
            // Unified Battery v3 status notification. Reject errors,
            // unknown states and invalid percentages/level flags.
            if command == 0
                && rest[0] <= 100
                && matches!(rest[1], 1 | 2 | 4 | 8)
                && rest[2] <= 3
                && rest[3] <= 1
            {
                return self.batteries.skip();
            }
            return reject(Rejection::InvalidEvent(index, command));
        }
        if Some(index) == self.wheel {
            // Decode rotation only after verifying the 2150 v0 event.
            // Never interpret tap, proximity or touch as rotation.
            if command == 0 && rest[4] <= 3 && rest[5] & !0x0e == 0 {
                self.wheels.increment();
                return Route::Wheel {
                    rotation: i16::from_be_bytes([rest[0], rest[1]]),
                    active: rest[4] != 0,
                };
            }
            return reject(Rejection::InvalidEvent(index, command));
        }
        reject(Rejection::Unknown(index, command))
    }
}

impl fmt::Display for Reports {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Background events: battery={} thumbWheel={} buttonAux={}",
            self.batteries.get(),
            self.wheels.get(),
            self.auxiliary.get()
        )?;
        match self.blocked.get() {
            Some(Rejection::Format) => write!(f, " | blocked=Format"),
            Some(Rejection::Slot) => write!(f, " | blocked=SlotMismatch"),
            Some(Rejection::InvalidMap) => write!(f, " | blocked=InvalidMap"),
            Some(Rejection::Reserved(index)) => write!(f, " | blocked=Reserved index={index}"),
            Some(Rejection::Reply(index, byte)) => {
                write!(f, " | blocked=Reply index={index} code=0x{byte:02X}")
            }
            Some(Rejection::Unknown(index, byte)) => write!(
                f,
                " | blocked=UnknownFeature index={index} code=0x{byte:02X}"
            ),
            Some(Rejection::InvalidEvent(index, byte)) => {
                write!(f, " | blocked=InvalidEvent index={index} code=0x{byte:02X}")
            }
            None => Ok(()),
        }
    }
}

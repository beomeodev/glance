//! A bounded, read-only HID++ 2.x trial on the one mouse from a fresh Bolt scan.
//! The transport gets an opaque request and cannot supply a slot or feature index.
mod battery;

use crate::bolt;
use battery::Battery;
use std::fmt;

const UNIFIED: u16 = 0x1004;
const LEGACY: u16 = 0x1000;
const CONTROLS: u16 = 0x1b04;
const THUMB_WHEEL: u16 = 0x2150;
const TARGETS: [u16; 3] = [0x0053, 0x0056, 0x00c3];
const MAX_CONTROLS: usize = 12;
// Ping, two possible battery lookups, capabilities, status, controls lookup,
// count, per-control descriptors and at most three current reporting flags.
// The additional wheel lookup requires exactly eight controls, so the
// worst-case twelve-control budget is unchanged.
pub(crate) const MAX_REQUESTS: usize = 7 + MAX_CONTROLS + TARGETS.len();

pub(crate) enum Packet {
    Short([u8; 7]),
    Long([u8; 20]),
}

impl Packet {
    pub(crate) fn bytes(&self) -> &[u8] {
        match self {
            Self::Short(bytes) => bytes,
            Self::Long(bytes) => bytes,
        }
    }
}

pub(crate) struct Request(Packet);

impl Request {
    pub(crate) fn packet(&self) -> &Packet {
        &self.0
    }

    fn decode<'a>(&self, packet: &'a Packet) -> Result<&'a [u8], Stop> {
        let sent = self.packet().bytes();
        let bytes = packet.bytes();
        if bytes[1] != sent[1] {
            return Err(Stop::Unexpected);
        }
        match bytes {
            [0x10, _, 0x8f, idx, command, code, 0] if [*idx, *command] == sent[2..4] => {
                Err(Stop::Receiver(*code))
            }
            [0x11, _, 0xff, idx, command, code, ..] if [*idx, *command] == sent[2..4] => {
                Err(Stop::Device(*code))
            }
            [0x10, ..] if bytes.len() == 7 && bytes[2..4] == sent[2..4] => Ok(&bytes[4..]),
            [0x11, ..] if bytes.len() == 20 && bytes[2..4] == sent[2..4] => Ok(&bytes[4..]),
            _ => Err(Stop::Unexpected),
        }
    }
}

pub(crate) trait Transport {
    type Error;
    fn get(&mut self, request: &Request) -> Result<Packet, Self::Error>;
}

// No set, diversion, notification enable, or user-supplied payload.
#[derive(Clone, Copy)]
enum Read {
    Ping(u8),
    Feature(u16),
    BatteryCaps(Feature),
    BatteryStatus(Feature),
    Count(u8),
    Info(u8, u8),
    Reporting(u8, u16),
}

impl Read {
    fn request(self, slot: u8, sequence: usize) -> Request {
        // Distinct consecutive software IDs, excluding unsolicited reports
        // and IDs associated with G HUB, Solaar, OpenRGB and LGSTrayEx.
        let id = [8, 9, 12, 14][sequence % 4];
        let (index, function, params) = match self {
            Self::Ping(nonce) => {
                return Request(Packet::Short([0x10, slot, 0, 0x10 | id, 0, 0, nonce]));
            }
            Self::Feature(feature) => (0, 0, feature),
            Self::BatteryCaps(f) => (f.index, u8::from(f.id == LEGACY), 0),
            Self::BatteryStatus(f) => (f.index, u8::from(f.id == UNIFIED), 0),
            Self::Count(index) => (index, 0, 0),
            Self::Info(index, ordinal) => (index, 1, u16::from(ordinal) << 8),
            Self::Reporting(index, cid) => (index, 2, cid),
        };
        let mut bytes = [0u8; 20];
        bytes[..4].copy_from_slice(&[0x11, slot, index, function << 4 | id]);
        bytes[4..6].copy_from_slice(&params.to_be_bytes());
        Request(Packet::Long(bytes))
    }
}

#[derive(Debug, Clone, Copy)]
struct Feature {
    id: u16,
    index: u8,
    version: u8,
}

#[derive(Debug, Default, Clone, Copy)]
struct Button {
    flags: Option<u16>,
    reporting: Option<(u16, u16)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Unexpected,
    Receiver(u8),
    Device(u8),
    BadPing,
    BadFeature,
    BadCount,
    BadControl,
    Transport,
    Limit,
}

#[derive(Debug, Default)]
pub struct Summary {
    requests: usize,
    step: &'static str,
    protocol: Option<(u8, u8)>,
    features: [Option<Feature>; 4],
    battery: Option<Battery>,
    count: Option<u8>,
    buttons: [Button; 3],
    stop: Option<Stop>,
}

impl Summary {
    pub fn requests(&self) -> usize {
        self.requests
    }

    /// Passive input requires a verified live 1B04 v5 response for all three
    /// physical buttons. A battery percentage is independent of button reports.
    /// Never enable diversion to make a missing signal appear.
    pub(crate) fn passive_index(&self) -> Option<u8> {
        let controls = self.features[2]?;
        if self.stop.is_some()
            || self.protocol.is_none()
            || controls.id != CONTROLS
            || controls.version != 5
            || !(1..0x80).contains(&controls.index)
        {
            return None;
        }
        for (button, cid) in self.buttons.iter().zip(TARGETS) {
            let (reporting, mapped) = button.reporting?;
            // Require mouse + divertable, reject virtual buttons. Allow only
            // existing temporary diversion plus raw XY and analytics flags.
            if button.flags? & 0xa1 != 0x21
                || reporting & !0x0110 != 1
                || !(mapped == 0 || mapped == cid)
            {
                return None;
            }
        }
        Some(controls.index)
    }

    /// Only the exact button configuration that passed the e029ca3 trial.
    /// Resolve the feature index again each time. Do not pin a battery level.
    pub(crate) fn action_index(&self) -> Option<u8> {
        let index = self.passive_index()?;
        if self.protocol != Some((4, 5)) || self.count != Some(8) {
            return None;
        }
        for ((button, cid), flags) in self
            .buttons
            .iter()
            .zip(TARGETS)
            .zip([0x0101, 0x0101, 0x0111])
        {
            if button.flags != Some(0x0531) || button.reporting != Some((flags, cid)) {
                return None;
            }
        }
        Some(index)
    }

    /// Only a completed wheel scan has a wheel lookup record. Index zero
    /// means absent. Never use an absent or unfamiliar feature to skip input.
    pub(crate) fn input_indices(&self) -> Option<(u8, Option<u8>, Option<u8>)> {
        let controls = self.action_index()?;
        let battery = self.features[0]?;
        let wheel = self.features[3]?;
        Some((
            controls,
            (battery.index != 0 && battery.version == 3).then_some(battery.index),
            (wheel.index != 0 && wheel.version == 0).then_some(wheel.index),
        ))
    }

    pub fn complete(&self) -> bool {
        self.stop.is_none()
            && self.protocol.is_some()
            && self.battery.as_ref().is_some_and(Battery::precise)
            && self.buttons.iter().all(|b| b.reporting.is_some())
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MX requests={} | ", self.requests)?;
        if let Some((major, minor)) = self.protocol {
            write!(f, "Ping OK | HID++ {major}.{minor}")?;
        } else {
            write!(f, "Ping unverified")?;
        }
        for feature in self.features.iter().flatten() {
            write!(
                f,
                "\n  Feature {:04X} index={} version={}",
                feature.id, feature.index, feature.version
            )?;
        }
        if let Some(battery) = &self.battery {
            write!(f, "\n{battery}")?;
        } else {
            write!(f, "\nBattery unverified")?;
        }
        if let Some(count) = self.count {
            write!(f, "\nControls count={count}")?;
            for (cid, button) in TARGETS.iter().zip(self.buttons) {
                write!(f, "\n  CID={cid:04X}")?;
                if let Some(flags) = button.flags {
                    write!(f, " flags={flags:04X} divertable={}", flags & 0x20 != 0)?;
                } else {
                    write!(f, " unverified")?;
                }
                if let Some((reporting, mapped)) = button.reporting {
                    write!(f, " reporting={reporting:04X} mapped={mapped:04X}")?;
                }
            }
        }
        if let Some(stop) = self.stop {
            write!(f, "\nMX stopped at {}: {stop:?}", self.step)?;
        }
        Ok(())
    }
}

struct Probe<'a, T: Transport> {
    io: &'a mut T,
    slot: u8,
    with_wheel: bool,
    result: Summary,
    transport_error: Option<T::Error>,
}

impl<T: Transport> Probe<'_, T> {
    fn read(&mut self, step: &'static str, op: Read) -> Result<Packet, Stop> {
        self.result.step = step;
        if self.result.requests >= MAX_REQUESTS {
            return Err(Stop::Limit);
        }
        let request = op.request(self.slot, self.result.requests);
        self.result.requests += 1;
        let packet = self.io.get(&request).map_err(|err| {
            self.transport_error = Some(err);
            Stop::Transport
        })?;
        request.decode(&packet)?;
        Ok(packet)
    }

    fn feature(&mut self, id: u16) -> Result<Option<Feature>, Stop> {
        let (position, step) = match id {
            UNIFIED => (0, "lookup 1004"),
            LEGACY => (1, "lookup 1000"),
            CONTROLS => (2, "lookup 1B04"),
            THUMB_WHEEL => (3, "lookup 2150"),
            _ => return Err(Stop::BadFeature),
        };
        let reply = self.read(step, Read::Feature(id))?;
        let data = &reply.bytes()[4..];
        let index = data[0];
        // Keep receiver notifications out of the button input namespace.
        let limit = if self.with_wheel { 0x40 } else { 0x80 };
        if index >= limit
            || (index != 0 && data[1] & 0xc0 != 0)
            || (index != 0
                && self
                    .result
                    .features
                    .iter()
                    .flatten()
                    .any(|f| f.index == index))
        {
            return Err(Stop::BadFeature);
        }
        let feature = Feature {
            id,
            index,
            version: data[2],
        };
        self.result.features[position] = Some(feature);
        Ok((index != 0).then_some(feature))
    }

    fn run(&mut self, nonce: u8) -> Result<(), Stop> {
        let reply = self.read("ping", Read::Ping(nonce))?;
        let ping = &reply.bytes()[4..];
        if !matches!(ping[0], 2 | 4) || ping[2] != nonce {
            return Err(Stop::BadPing);
        }
        self.result.protocol = Some((ping[0], ping[1]));
        let battery = match self.feature(UNIFIED)? {
            Some(feature) => Some(feature),
            None => self.feature(LEGACY)?,
        };
        if let Some(feature) = battery {
            let caps = self.read("battery capabilities", Read::BatteryCaps(feature))?;
            let status = self.read("battery status", Read::BatteryStatus(feature))?;
            self.result.battery =
                battery::parse(feature.id, &caps.bytes()[4..], &status.bytes()[4..]);
            if self.result.battery.is_none() {
                return Err(Stop::Unexpected);
            }
        }
        let Some(feature) = self.feature(CONTROLS)? else {
            return Ok(());
        };
        let index = feature.index;
        let count = self.read("control count", Read::Count(index))?.bytes()[4];
        self.result.count = Some(count);
        if usize::from(count) > MAX_CONTROLS {
            return Err(Stop::BadCount);
        }
        let mut seen = [0; MAX_CONTROLS];
        for ordinal in 0..count {
            let info = self.read("control info", Read::Info(index, ordinal))?;
            let data = &info.bytes()[4..];
            let cid = u16::from_be_bytes([data[0], data[1]]);
            if data.len() < 9 || seen.contains(&cid) || cid == u16::MAX {
                return Err(Stop::BadControl);
            }
            seen[usize::from(ordinal)] = cid;
            if let Some(pos) = TARGETS.iter().position(|&target| target == cid) {
                self.result.buttons[pos].flags = Some(u16::from_le_bytes([data[4], data[8]]));
            }
        }
        for (pos, cid) in TARGETS.into_iter().enumerate() {
            if self.result.buttons[pos].flags.is_none() {
                continue;
            }
            let report = self.read("button reporting", Read::Reporting(index, cid))?;
            let data = &report.bytes()[4..];
            if data.len() < 6 || data[..2] != cid.to_be_bytes() {
                return Err(Stop::BadControl);
            }
            self.result.buttons[pos].reporting = Some((
                u16::from_le_bytes([data[2], data[5]]),
                u16::from_be_bytes([data[3], data[4]]),
            ));
        }
        if self.with_wheel && self.result.action_index().is_some() {
            self.feature(THUMB_WHEEL)?;
        }
        Ok(())
    }
}

/// Do not even ping if another pairing or an unresolved slot is present.
pub(crate) fn inspect<T: Transport>(
    io: &mut T,
    table: &bolt::Summary,
    nonce: u8,
    with_wheel: bool,
) -> Result<Option<Summary>, (Summary, T::Error)> {
    let Some(slot) = table.observed_slot() else {
        return Ok(None);
    };
    let mut probe = Probe {
        io,
        slot,
        with_wheel,
        result: Summary::default(),
        transport_error: None,
    };
    probe.result.stop = probe.run(nonce).err();
    if let Some(error) = probe.transport_error {
        Err((probe.result, error))
    } else {
        Ok(Some(probe.result))
    }
}

#[cfg(test)]
mod tests;

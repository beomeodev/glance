//! A bounded, read-only HID++ 2.x trial on the one mouse from a fresh Bolt scan.
//! The transport gets an opaque request and cannot supply a slot or feature index.
mod battery;
pub(crate) mod temporary;

use crate::{bolt, mx_reports::Reports, status_trial::Power};
use battery::Battery;
use std::fmt;

const UNIFIED: u16 = 0x1004;
const LEGACY: u16 = 0x1000;
const CONTROLS: u16 = 0x1b04;
const THUMB_WHEEL: u16 = 0x2150;
const TARGETS: [u16; 3] = [0x0053, 0x0056, 0x00c3];
const MAX_CONTROLS: usize = 12;
// Temporary reporting and default CID mapping seen on the user's B034.
const REPORTING: [u16; 3] = [0x0101, 0x0101, 0x0111];
// Ping, two possible battery lookups, capabilities, status, controls lookup,
// count, per-control descriptors and at most three current reporting flags.
// The wheel lookup and up to two wheel GETs require exactly eight controls,
// so the worst-case twelve-control budget is unchanged.
pub(crate) const MAX_REQUESTS: usize = 7 + MAX_CONTROLS + TARGETS.len();

// Ping, 1004 lookup, capabilities, status.
pub(crate) const POWER_REQUESTS: usize = 4;
// The grouped trial accepts only 1004 and exactly eight controls.
pub(crate) const BATCH_REQUESTS: usize = 6 + 8 + TARGETS.len() + 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WheelQuery {
    None,
    Index,
    Details,
    /// Read-only comparison, including changes to current button reporting.
    Batch,
    /// The same GETs, with early feature discovery for setup and cleanup.
    Temporary,
    /// Stop before any button or wheel query.
    BatteryOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WheelMode {
    Native,
    Diverted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WheelInfo {
    pub(crate) native: u16,
    pub(crate) diverted: u16,
    pub(crate) positive_right: bool,
    pub(crate) inverted: bool,
    pub(crate) mode: WheelMode,
}

impl WheelInfo {
    /// Mode, scale and orientation actually observed in a053e41.
    pub(crate) fn observed(&self) -> bool {
        self.mode == WheelMode::Diverted
            && self.native == 18
            && self.diverted == 120
            && !self.inverted
            && !self.positive_right
    }
}

/// Only fields needed across cable or power states. A sample cannot authorize actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BatchSample {
    pub(crate) percent: Option<u8>,
    pub(crate) status: u8,
    pub(crate) external: Option<u8>,
    pub(crate) level_mask: u8,
    /// (descriptor flags, reporting flags, mapped CID) in TARGETS order.
    pub(crate) buttons: [(u16, u16, u16); 3],
    pub(crate) wheel: WheelInfo,
}

impl BatchSample {
    pub(crate) fn observed_settings(&self) -> bool {
        self.buttons
            .iter()
            .zip(TARGETS)
            .zip(REPORTING)
            .all(|((&button, cid), flags)| button == (0x0531, flags, cid))
            && self.wheel.observed()
    }
}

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

// A single GET may be interleaved with notifications on the long collection.
// Limit the number of extra reads as well as the transport's absolute deadline.
const MAX_NOTICES: usize = 8;

pub(crate) struct Request {
    packet: Packet,
    reports: Option<Reports>,
    skipped: usize,
}

impl Request {
    pub(crate) fn packet(&self) -> &Packet {
        &self.packet
    }

    /// Read only. The caller owns the one submission and its original deadline.
    pub(crate) fn receive<E>(
        &mut self,
        mut read: impl FnMut() -> Result<Packet, E>,
    ) -> Result<Packet, E> {
        loop {
            let packet = read()?;
            if self.skipped < MAX_NOTICES && self.background(&packet) {
                self.skipped += 1;
                continue;
            }
            return Ok(packet);
        }
    }

    fn background(&self, packet: &Packet) -> bool {
        // Restrict this to event 0 of the verified battery and wheel. Button
        // presses, releases and auxiliary movement must never be swallowed.
        matches!((&self.reports, packet), (Some(map), Packet::Long(bytes))
            if bytes[3] == 0 && map.background(bytes))
    }

    fn decode<'a>(&self, packet: &'a Packet) -> Result<&'a [u8], Stop> {
        let sent = self.packet().bytes();
        let bytes = packet.bytes();
        if !matches!((bytes[0], bytes.len()), (0x10, 7) | (0x11, 20)) {
            return Err(Stop::Unexpected(Mismatch::Format));
        }
        if bytes[1] != sent[1] {
            return Err(Stop::Unexpected(Mismatch::Slot));
        }
        match bytes {
            [0x10, _, 0x8f, idx, command, code, 0] if [*idx, *command] == sent[2..4] => {
                Err(Stop::Receiver(*code))
            }
            [0x11, _, 0xff, idx, command, code, ..] if [*idx, *command] == sent[2..4] => {
                Err(Stop::Device(*code))
            }
            _ if bytes[2..4] == sent[2..4] => Ok(&bytes[4..]),
            _ => {
                let reason = if self.skipped == MAX_NOTICES && self.background(packet) {
                    Mismatch::NoticeLimit
                } else if matches!(bytes[2], 0x8f | 0xff) {
                    Mismatch::ErrorHeader
                } else if bytes[3] & 0x0f == 0 {
                    Mismatch::Notification {
                        index: bytes[2],
                        command: bytes[3],
                    }
                } else if bytes[2] != sent[2] {
                    Mismatch::Feature
                } else if bytes[3] >> 4 != sent[3] >> 4 {
                    Mismatch::Function
                } else {
                    Mismatch::SoftwareId
                };
                Err(Stop::Unexpected(reason))
            }
        }
    }
}

pub(crate) trait Transport {
    type Error;
    fn get(&mut self, request: &mut Request) -> Result<Packet, Self::Error>;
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
    WheelInfo(u8),
    WheelStatus(u8),
}

impl Read {
    fn packet(self, slot: u8, sequence: usize) -> Packet {
        // Distinct consecutive software IDs, excluding unsolicited reports
        // and IDs associated with G HUB, Solaar, OpenRGB and LGSTrayEx.
        let id = [8, 9, 12, 14][sequence % 4];
        let (index, function, params) = match self {
            Self::Ping(nonce) => {
                return Packet::Short([0x10, slot, 0, 0x10 | id, 0, 0, nonce]);
            }
            Self::Feature(feature) => (0, 0, feature),
            Self::BatteryCaps(f) => (f.index, u8::from(f.id == LEGACY), 0),
            Self::BatteryStatus(f) => (f.index, u8::from(f.id == UNIFIED), 0),
            Self::Count(index) => (index, 0, 0),
            Self::Info(index, ordinal) => (index, 1, u16::from(ordinal) << 8),
            Self::Reporting(index, cid) => (index, 2, cid),
            Self::WheelInfo(index) => (index, 0, 0),
            Self::WheelStatus(index) => (index, 1, 0),
        };
        let mut bytes = [0u8; 20];
        bytes[..4].copy_from_slice(&[0x11, slot, index, function << 4 | id]);
        bytes[4..6].copy_from_slice(&params.to_be_bytes());
        Packet::Long(bytes)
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

// Only protocol header categories and public feature/event codes reach logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mismatch {
    Format,
    Slot,
    ErrorHeader,
    Notification { index: u8, command: u8 },
    NoticeLimit,
    Feature,
    Function,
    SoftwareId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Unexpected(Mismatch),
    BadBattery,
    Receiver(u8),
    Device(u8),
    BadPing,
    BadFeature,
    BadCount,
    BadControl,
    BadWheel,
    Transport,
    Limit,
}

#[derive(Debug, Default)]
pub struct Summary {
    slot: u8,
    requests: usize,
    step: &'static str,
    control_ordinal: Option<u8>,
    skipped: usize,
    protocol: Option<(u8, u8)>,
    features: [Option<Feature>; 4],
    battery: Option<Battery>,
    count: Option<u8>,
    buttons: [Button; 3],
    wheel: Option<WheelInfo>,
    stop: Option<Stop>,
}

/// Valid only for the receiver and slot used by this probe. No HID reads,
/// feature requests or writes are performed by the notification decoder.
pub(crate) struct PowerFeed {
    slot: u8,
    index: u8,
}

#[derive(Debug, Clone, Copy)]
pub enum NoticeError {
    Format,
    Slot,
    Feature,
    Reply,
    BatteryStatus,
}

impl PowerFeed {
    pub(crate) fn observe(&self, bytes: &[u8; 20]) -> Result<Option<Power>, NoticeError> {
        let [
            0x11,
            slot,
            index,
            command,
            percent,
            level,
            status,
            external,
            ..,
        ] = *bytes
        else {
            return Err(NoticeError::Format);
        };
        if slot != self.slot {
            return Err(NoticeError::Slot);
        }
        if !(1..0x40).contains(&index) {
            return Err(NoticeError::Feature);
        }
        if command & 0x0f != 0 {
            return Err(NoticeError::Reply);
        }
        // Other notifications on the same mouse have no bearing on charge.
        if index != self.index {
            return Ok(None);
        }
        if command != 0 || !battery::valid_status(percent, level, status, external) {
            return Err(NoticeError::BatteryStatus);
        }
        Ok(Some(Power {
            percent: Some(percent),
            status,
            external: Some(external),
        }))
    }
}

impl Summary {
    pub fn requests(&self) -> usize {
        self.requests
    }

    pub(crate) fn skipped_notices(&self) -> usize {
        self.skipped
    }

    fn scan_step(&self) -> String {
        match self.control_ordinal {
            Some(n) => format!("{} #{}", self.step, n + 1),
            None => self.step.to_owned(),
        }
    }

    pub(crate) fn scan_diagnostic(&self) -> String {
        self.scan_diagnostic_with_notices(self.skipped)
    }

    fn scan_diagnostic_with_notices(&self, notices: usize) -> String {
        let detail = match self.stop {
            Some(stop) => format!("{} | {stop:?}", self.scan_step()),
            None => "profile check".to_owned(),
        };
        format!(
            "MX requests={} | {detail} | skipped notices={}",
            self.requests, notices
        )
    }

    // Only the temporary scan learns this map before the descriptors.
    // Rebuild it from the current pairing and feature replies every time.
    fn notification_map(&self) -> Option<Reports> {
        let battery = self.power_feed(self.slot)?;
        let controls = self.features[2]?;
        let wheel = self.features[3]?;
        if controls.version != 5 || wheel.version != 0 || wheel.index == 0 {
            return None;
        }
        Some(Reports::new(
            self.slot,
            controls.index,
            Some(battery.index),
            Some(wheel.index),
        ))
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
        for ((button, cid), flags) in self.buttons.iter().zip(TARGETS).zip(REPORTING) {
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

    pub(crate) fn wheel_info(&self) -> Option<WheelInfo> {
        let (_, _, Some(_)) = self.input_indices()? else {
            return None;
        };
        self.wheel
    }

    pub(crate) fn power_feed(&self, slot: u8) -> Option<PowerFeed> {
        self.power_sample()?;
        let index = self.features[0]?.index;
        (slot == self.slot
            && (1..=6).contains(&slot)
            && (1..0x40).contains(&index)
            && self.battery.as_ref()?.observed_unified())
        .then_some(PowerFeed { slot, index })
    }

    pub(crate) fn power_sample(&self) -> Option<Power> {
        let feature = self.features[0]?;
        if self.stop.is_some()
            || self.protocol != Some((4, 5))
            || feature.index == 0
            || feature.id != UNIFIED
            || feature.version != 3
        {
            return None;
        }
        let b = self.battery.as_ref()?;
        Some(Power {
            percent: b.percent,
            status: b.status,
            external: b.external,
        })
    }

    pub(crate) fn batch_sample(&self) -> Option<BatchSample> {
        if self.stop.is_some()
            || self.protocol != Some((4, 5))
            || self.count != Some(8)
            || self.features[0]?.index == 0
            || self.features[0]?.version != 3
            || self.features[2]?.version != 5
            || self.features[3]?.version != 0
        {
            return None;
        }
        let battery = self.battery.as_ref()?;
        let mut buttons = [(0, 0, 0); 3];
        for (target, button) in buttons.iter_mut().zip(self.buttons) {
            let (reporting, mapped) = button.reporting?;
            *target = (button.flags.filter(|&f| f == 0x0531)?, reporting, mapped);
        }
        Some(BatchSample {
            percent: battery.percent,
            status: battery.status,
            external: battery.external,
            level_mask: battery.level_or_next,
            buttons,
            wheel: self.wheel?,
        })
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
        if let Some(wheel) = self.wheel_info() {
            write!(
                f,
                "\nWheel 2150 mode={:?} nativeResolution={} divertedResolution={} positiveRight={} inverted={}",
                wheel.mode, wheel.native, wheel.diverted, wheel.positive_right, wheel.inverted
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
            write!(f, "\nMX stopped at {}: {stop:?}", self.scan_step())?;
        }
        if self.skipped > 0 {
            write!(f, "\nMX skipped notices={}", self.skipped)?;
        }
        Ok(())
    }
}

struct Probe<'a, T: Transport> {
    io: &'a mut T,
    slot: u8,
    wheel_query: WheelQuery,
    result: Summary,
    transport_error: Option<T::Error>,
}

impl<T: Transport> Probe<'_, T> {
    fn read(&mut self, step: &'static str, op: Read) -> Result<Packet, Stop> {
        self.result.step = step;
        self.result.control_ordinal = match op {
            Read::Info(_, ordinal) => Some(ordinal),
            _ => None,
        };
        let limit = match self.wheel_query {
            WheelQuery::BatteryOnly => POWER_REQUESTS,
            WheelQuery::Batch | WheelQuery::Temporary => BATCH_REQUESTS,
            _ => MAX_REQUESTS,
        };
        if self.result.requests >= limit {
            return Err(Stop::Limit);
        }
        let mut request = Request {
            packet: op.packet(self.slot, self.result.requests),
            reports: if self.wheel_query == WheelQuery::Temporary {
                self.result.notification_map()
            } else {
                None
            },
            skipped: 0,
        };
        self.result.requests += 1;
        let reply = self.io.get(&mut request);
        self.result.skipped += request.skipped;
        let packet = reply.map_err(|err| {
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
        let limit = if self.wheel_query == WheelQuery::None {
            0x80
        } else {
            0x40
        };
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

    fn wheel_details(&mut self, index: u8) -> Result<WheelInfo, Stop> {
        // 2150 v0 info requires the long reply. Both resolutions are counts
        // per revolution. Never guess a ratio when either one is missing.
        let Packet::Long(info) = self.read("wheel info", Read::WheelInfo(index))? else {
            return Err(Stop::BadWheel);
        };
        let native = u16::from_be_bytes([info[4], info[5]]);
        let diverted = u16::from_be_bytes([info[6], info[7]]);
        if native == 0 || diverted == 0 {
            return Err(Stop::BadWheel);
        }
        let status = self.read("wheel status", Read::WheelStatus(index))?;
        let mode = match status.bytes()[4] {
            0 => WheelMode::Native,
            1 => WheelMode::Diverted,
            _ => return Err(Stop::BadWheel),
        };
        Ok(WheelInfo {
            native,
            diverted,
            positive_right: info[8] & 1 != 0,
            // Current touch and proximity flags are independent of inversion.
            inverted: status.bytes()[5] & 1 != 0,
            mode,
        })
    }

    fn run(&mut self, nonce: u8) -> Result<(), Stop> {
        let batch = matches!(self.wheel_query, WheelQuery::Batch | WheelQuery::Temporary);
        let power_only = self.wheel_query == WheelQuery::BatteryOnly;
        let observed = batch || power_only;
        let reply = self.read("ping", Read::Ping(nonce))?;
        let ping = &reply.bytes()[4..];
        if !matches!(ping[0], 2 | 4) || ping[2] != nonce || (observed && ping[..2] != [4, 5]) {
            return Err(Stop::BadPing);
        }
        self.result.protocol = Some((ping[0], ping[1]));
        let unified = self.feature(UNIFIED)?;
        if observed && unified.is_none_or(|feature| feature.version != 3) {
            return Err(Stop::BadFeature);
        }
        let battery = match unified {
            Some(feature) => Some(feature),
            None => self.feature(LEGACY)?,
        };
        if let Some(feature) = battery {
            let caps = self.read("battery capabilities", Read::BatteryCaps(feature))?;
            let status = self.read("battery status", Read::BatteryStatus(feature))?;
            self.result.battery =
                battery::parse(feature.id, &caps.bytes()[4..], &status.bytes()[4..]);
            if self.result.battery.is_none() {
                return Err(Stop::BadBattery);
            }
        }
        if power_only {
            return Ok(());
        }
        let Some(feature) = self.feature(CONTROLS)? else {
            return if batch { Err(Stop::BadFeature) } else { Ok(()) };
        };
        if batch && feature.version != 5 {
            return Err(Stop::BadFeature);
        }
        let index = feature.index;
        let count = self.read("control count", Read::Count(index))?.bytes()[4];
        self.result.count = Some(count);
        if usize::from(count) > MAX_CONTROLS || (batch && count != 8) {
            return Err(Stop::BadCount);
        }
        // Discover 2150 before the descriptor loop. Keep the two wheel
        // detail GETs behind full control validation and never guess an index.
        if self.wheel_query == WheelQuery::Temporary {
            self.feature(THUMB_WHEEL)?
                .filter(|f| f.version == 0)
                .ok_or(Stop::BadFeature)?;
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
        if batch && self.result.buttons.iter().any(|b| b.flags != Some(0x0531)) {
            return Err(Stop::BadControl);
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
        if batch || (self.wheel_query != WheelQuery::None && self.result.action_index().is_some()) {
            let wheel = if self.wheel_query == WheelQuery::Temporary {
                self.result.features[3]
            } else {
                self.feature(THUMB_WHEEL)?
            };
            if batch || self.wheel_query == WheelQuery::Details {
                let wheel = wheel.filter(|f| f.version == 0).ok_or(Stop::BadFeature)?;
                self.result.wheel = Some(self.wheel_details(wheel.index)?);
            }
        }
        Ok(())
    }
}

/// Do not even ping if another pairing or an unresolved slot is present.
pub(crate) fn inspect<T: Transport>(
    io: &mut T,
    table: &bolt::Summary,
    nonce: u8,
    wheel_query: WheelQuery,
) -> Result<Option<Summary>, (Summary, T::Error)> {
    let Some(slot) = table.observed_slot() else {
        return Ok(None);
    };
    let mut probe = Probe {
        io,
        slot,
        wheel_query,
        result: Summary {
            slot,
            ..Summary::default()
        },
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

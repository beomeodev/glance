//! The shared, temporary MX reporting transaction. The GET-only probe does not construct or
//! accept these commands. No destination, persistence or raw XY changes.
use super::{Packet, Summary, TARGETS, WheelMode};
use crate::{mx_reports::Reports, mx_signals::Capture};
use std::fmt;

const N: usize = TARGETS.len();
const BASE: (u16, u16) = (0, 0);
const ENABLE: u8 = 0x03; // divert + dvalid
const RELEASE: u8 = 0x02; // dvalid only
pub(crate) const SUCCESS_ATTEMPTS: usize = 2 * (6 + super::BATCH_REQUESTS + N * 3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Device {
    slot: u8,
    controls: u8,
    battery: u8,
    wheel: u8,
}

#[derive(Clone, Copy)]
pub(crate) struct Snapshot {
    device: Device,
    settings: [(u16, u16); N],
}

impl Snapshot {
    /// Use the strict Batch path even when all three buttons are native.
    /// The ordinary action gate accepts only the earlier Options+ profile.
    pub(crate) fn from_probe(slot: u8, mouse: &Summary) -> Option<Self> {
        let s = mouse.batch_sample()?;
        let device = Device {
            slot,
            controls: mouse.features[2]?.index,
            battery: mouse.features[0]?.index,
            wheel: mouse.features[3]?.index,
        };
        let indices = [device.controls, device.battery, device.wheel];
        if slot != mouse.slot
            || !(1..=6).contains(&slot)
            || mouse.requests != super::BATCH_REQUESTS
            || indices
                .iter()
                .enumerate()
                .any(|(i, v)| !(1..0x40).contains(v) || indices[..i].contains(v))
            || s.wheel.mode != WheelMode::Native
            || s.wheel.native != 18
            || s.wheel.diverted != 120
            || s.wheel.inverted
            || s.wheel.positive_right
        {
            return None;
        }
        Some(Self {
            device,
            settings: s.buttons.map(|(_, flags, cid)| (flags, cid)),
        })
    }
}

// The only constructor is scoped to the three fixed buttons on this device.
// 1B04 function 2 reads a CID, function 3 changes the two low bits only.
pub(crate) struct Command([u8; 20]);

impl Command {
    fn new(device: Device, pos: usize, action: Option<bool>, id: u8) -> Self {
        let mut packet = [0u8; 20];
        let function = if action.is_some() { 0x30 } else { 0x20 };
        packet[..4].copy_from_slice(&[0x11, device.slot, device.controls, function | id]);
        packet[4..6].copy_from_slice(&TARGETS[pos].to_be_bytes());
        packet[6] = match action {
            None => 0,
            Some(true) => ENABLE,
            Some(false) => RELEASE,
        };
        Self(packet)
    }

    // Check the final packet at the transport boundary. In particular the
    // cleanup path cannot carry an enable or change a destination.
    pub(crate) fn checked_bytes(&self, cleaning: bool) -> Option<[u8; 20]> {
        let packet = self.0;
        let [
            0x11,
            1..=6,
            1..=0x3f,
            op,
            0,
            0x53 | 0x56 | 0xc3,
            flags,
            ref tail @ ..,
        ] = packet
        else {
            return None;
        };
        if tail.iter().any(|&b| b != 0)
            || !matches!(
                (op, flags, cleaning),
                (0x28 | 0x2c, 0, false)
                    | (0x2e | 0x29, 0, true)
                    | (0x39, 0x03, false)
                    | (0x38, 0x02, true)
            )
        {
            return None;
        }
        Some(packet)
    }

    fn response(&self, reply: Packet) -> Option<(u16, u16)> {
        let Packet::Long(data) = reply else {
            return None;
        };
        if data[..6] != self.0[..6] {
            return None;
        }
        Some((
            u16::from_le_bytes([data[6], data[9]]),
            u16::from_be_bytes([data[7], data[8]]),
        ))
    }
}

pub(crate) trait Host {
    type Error;
    fn exchange(&mut self, cmd: &Command) -> Result<Packet, Self::Error>;
    /// Was a write actually submitted, even if no echo came back?
    fn submitted(&self) -> bool;
    fn observe(&mut self, routes: Reports, signals: &mut Capture) -> Result<(), Self::Error>;
    /// Drain any reader before using the same exclusive handles for cleanup.
    /// Revalidate pairing, device and feature indices before any release.
    fn refresh(&mut self, slot: u8) -> Result<Option<Snapshot>, Self::Error>;
}

#[derive(Debug)]
enum Stop<E> {
    Baseline,
    Transport(E),
    Changed,
    UnexpectedReply,
    Readback,
}

pub(crate) struct Outcome<E> {
    signals: Option<Capture>,
    attempted: usize,
    enabled: usize,
    restored: usize,
    before: [(u16, u16); N],
    on: [Option<(u16, u16)>; N],
    off: [Option<(u16, u16)>; N],
    stop: Option<Stop<E>>,
    cleanup: Option<Stop<E>>,
}

impl<E> Outcome<E> {
    pub(crate) fn needs_recovery(&self) -> bool {
        self.restored != self.attempted
    }
    pub(crate) fn passed(&self) -> bool {
        self.stop.is_none()
            && self.cleanup.is_none()
            && self.enabled == N
            && self.signals.as_ref().is_none_or(Capture::passed)
            && self.restored == N
    }
}

impl<E: fmt::Debug> fmt::Display for Outcome<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "MX {} | enabled={}/3 | restored={}/{} | result={}",
            if self.signals.is_some() {
                "temp"
            } else {
                "lifecycle"
            },
            self.enabled,
            self.restored,
            self.attempted,
            if self.passed() { "MATCH" } else { "CHECK" }
        )?;
        if let Some(signals) = &self.signals {
            writeln!(f, "{signals}")?;
        }
        for (i, name) in ["Back", "Forward", "Thumb"].into_iter().enumerate() {
            if i > 0 {
                write!(f, " | ")?;
            }
            let (flags, mapped) = self.before[i];
            write!(f, "{name} before={flags:04X}/{mapped:04X}")?;
            for (phase, value) in [("on", self.on[i]), ("return", self.off[i])] {
                if let Some((flags, mapped)) = value {
                    write!(f, " {phase}={flags:04X}/{mapped:04X}")?;
                } else {
                    write!(f, " {phase}=?")?;
                }
            }
        }
        if let Some(stop) = &self.stop {
            write!(f, "\nStopped: {stop:?}")?;
        }
        if let Some(stop) = &self.cleanup {
            write!(f, "\nCleanup: {stop:?}")?;
        }
        Ok(())
    }
}

fn send<H: Host>(host: &mut H, cmd: Command) -> Result<(u16, u16), Stop<H::Error>> {
    let packet = host.exchange(&cmd).map_err(Stop::Transport)?;
    cmd.response(packet).ok_or(Stop::UnexpectedReply)
}

fn ours(pos: usize, value: (u16, u16)) -> bool {
    // HID++ permits zero to represent a self mapping. No other flags may
    // have changed. In particular, never clear an existing app's diversion.
    value.0 == 1 && (value.1 == 0 || value.1 == TARGETS[pos])
}

fn start<H: Host>(
    host: &mut H,
    initial: Snapshot,
    report: &mut Outcome<H::Error>,
) -> Result<(), Stop<H::Error>> {
    if initial.settings != [BASE; N] {
        return Err(Stop::Baseline);
    }
    let d = initial.device;
    for i in 0..N {
        if send(host, Command::new(d, i, None, 8))? != BASE {
            return Err(Stop::Changed);
        }
        // Include an ambiguous last write in cleanup even if its echo is lost.
        let echo = send(host, Command::new(d, i, Some(true), 9));
        if !host.submitted() {
            return Err(echo.err().unwrap_or(Stop::UnexpectedReply));
        }
        report.attempted += 1;
        let echo = echo?;
        let found = send(host, Command::new(d, i, None, 12))?;
        report.on[i] = Some(found);
        if echo != (u16::from(ENABLE), 0) {
            return Err(Stop::UnexpectedReply);
        }
        if !ours(i, found) {
            return Err(Stop::Readback);
        }
        report.enabled += 1;
    }
    Ok(())
}

fn release<H: Host>(
    host: &mut H,
    fresh: Snapshot,
    i: usize,
    report: &mut Outcome<H::Error>,
) -> Result<(), Stop<H::Error>> {
    let d = fresh.device;
    let previous = fresh.settings[i];
    let now = send(host, Command::new(d, i, None, 14))?;
    report.off[i] = Some(now);
    if now == BASE {
        report.restored += 1;
        return if report.on[i].is_some() {
            Err(Stop::Changed)
        } else {
            Ok(())
        };
    }
    if now != previous || !ours(i, now) || report.on[i].is_some_and(|on| now != on) {
        return Err(Stop::Changed);
    }
    report.off[i] = None;
    // Check the final state even when the release reply was lost. No retry
    // of the SET. An uncertain echo never yields a successful trial.
    let echo = send(host, Command::new(d, i, Some(false), 8));
    let final_state = send(host, Command::new(d, i, None, 9))?;
    report.off[i] = Some(final_state);
    if final_state != BASE {
        return Err(Stop::Readback);
    }
    report.restored += 1;
    if echo? != (u16::from(RELEASE), 0) {
        return Err(Stop::UnexpectedReply);
    }
    Ok(())
}

pub(crate) fn run<H: Host>(host: &mut H, initial: Snapshot) -> Outcome<H::Error> {
    let d = initial.device;
    let mut signals = Capture::new(d.slot, d.controls);
    let mut report = transaction(host, initial, false, |host, routes| {
        host.observe(routes, &mut signals)
    });
    report.signals = Some(signals);
    report
}

/// For daily-use actions require precisely the diverted readbacks recorded
/// on ccba5e5. The guided diagnostic accepts either form of self-mapping.
pub(crate) fn session<H: Host>(
    host: &mut H,
    initial: Snapshot,
    body: impl FnOnce(&mut H, Reports) -> Result<(), H::Error>,
) -> Outcome<H::Error> {
    transaction(host, initial, true, body)
}

fn transaction<H: Host>(
    host: &mut H,
    initial: Snapshot,
    strict: bool,
    body: impl FnOnce(&mut H, Reports) -> Result<(), H::Error>,
) -> Outcome<H::Error> {
    let d = initial.device;
    let mut report = Outcome {
        signals: None,
        attempted: 0,
        enabled: 0,
        restored: 0,
        before: initial.settings,
        on: [None; N],
        off: [None; N],
        stop: None,
        cleanup: None,
    };
    report.stop = start(host, initial, &mut report)
        .and_then(|()| {
            if strict && report.on != [Some((1, 0)); N] {
                return Err(Stop::Readback);
            }
            body(
                host,
                Reports::new(d.slot, d.controls, Some(d.battery), Some(d.wheel)),
            )
            .map_err(Stop::Transport)
        })
        .err();
    if report.attempted != 0 {
        match host.refresh(d.slot) {
            Ok(Some(fresh)) if fresh.device == d => {
                for i in (0..report.attempted).rev() {
                    if let Err(error) = release(host, fresh, i, &mut report) {
                        report.cleanup.get_or_insert(error);
                    }
                }
            }
            Ok(_) => report.cleanup = Some(Stop::Changed),
            Err(error) => report.cleanup = Some(Stop::Transport(error)),
        }
    }
    report
}

#[cfg(test)]
mod tests;

//! Run the P2 B policy with exactly one synchronous request outstanding.
//! Never publish partial or uncorrelated results as a device identification.
use crate::{
    bragi::{self, DecodeError, REPORT_LEN, Value},
    devices::Collection,
    properties::{Check, Clearance, Event, Failure, Property, Reply},
};

#[derive(Debug, PartialEq, Eq)]
pub struct Info {
    pub pid: u16,
    pub firmware: u32,
    pub layout: u32,
}

#[derive(Debug)]
pub enum Error<E> {
    Policy(Failure),
    Conflict(Clearance),
    Transport(Property, E),
    Response(Property, DecodeError),
    Ambiguous(Property),
}

pub trait Transport {
    type Error;
    fn elapsed_ms(&self) -> u64;
    fn clearance(&self) -> Clearance;
    fn exchange(&mut self, request: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], Self::Error>;
}

pub const BUDGET_MS: u64 = 3000;

pub fn run<T: Transport>(snapshot: &[Collection], io: &mut T) -> Result<Info, Error<T::Error>> {
    let mut check = Check::default();
    let mut event = check.start(snapshot, io.clearance(), io.elapsed_ms(), BUDGET_MS);
    let mut pid = None;
    let mut firmware = None;
    let mut layout = None;
    loop {
        let ticket = match event {
            Event::Request(t) => t,
            Event::Stopped(reason) => return Err(Error::Policy(reason)),
            Event::Complete => break,
            Event::Ignored => return Err(Error::Policy(Failure::UnexpectedReply)),
        };
        let clearance = io.clearance();
        if clearance != Clearance::Clear {
            return Err(Error::Conflict(clearance));
        }
        if let Event::Stopped(reason) = check.tick(io.elapsed_ms()) {
            return Err(Error::Policy(reason));
        }
        let property = ticket.property();
        let bytes = io
            .exchange(&bragi::request(property))
            .map_err(|e| Error::Transport(property, e))?;
        let reply =
            match bragi::decode(property, &bytes).map_err(|e| Error::Response(property, e))? {
                Value::ProductId(v) => {
                    pid = Some(v);
                    Reply::ProductId(v)
                }
                Value::Firmware(v) => {
                    // The wire format cannot distinguish repeated GET replies
                    // from genuinely identical values. Fail closed on either.
                    if pid.map(u32::from) == Some(v) {
                        return Err(Error::Ambiguous(property));
                    }
                    firmware = Some(v);
                    Reply::Firmware
                }
                Value::Layout(v) => {
                    if pid.map(u32::from) == Some(v) || firmware == Some(v) {
                        return Err(Error::Ambiguous(property));
                    }
                    layout = Some(v);
                    Reply::Layout
                }
            };
        event = check.reply(ticket, reply, io.elapsed_ms());
    }
    let clearance = io.clearance();
    if clearance != Clearance::Clear {
        return Err(Error::Conflict(clearance));
    }
    match (pid, firmware, layout) {
        (Some(pid), Some(firmware), Some(layout)) => Ok(Info {
            pid,
            firmware,
            layout,
        }),
        _ => Err(Error::Policy(Failure::Incomplete)),
    }
}

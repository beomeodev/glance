//! P2 B simulation. Only accepts synthetic outcomes; there is no HID transport,
//! real property decoder or software-mode transition here.
use crate::devices::{Collection, K100_OPX, Status, inspect};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clearance {
    Unknown,
    Conflict,
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Property {
    ProductId,
    Firmware,
    Layout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    generation: u64,
    property: Property,
}

impl Ticket {
    pub fn property(self) -> Property {
        self.property
    }
}

/// Firmware and Layout stand for successful, complete decodes. Their on-device
/// formats and values are deliberately unspecified until hardware verification.
pub enum Reply {
    ProductId(u16),
    Firmware,
    Layout,
    Partial,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Descriptor,
    NotClear,
    Timeout,
    WrongProduct,
    Incomplete,
    UnexpectedReply,
    DeviceError,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Request(Ticket),
    Ignored,
    Stopped(Failure),
    /// All three synthetic observations arrived. Does not authorize device I/O.
    Complete,
}

/// Keep one owner across retries and reconnects. A single absolute deadline
/// covers all three replies, so duplicates and partial progress cannot extend it.
#[derive(Default)]
pub struct Check {
    generation: u64,
    pending: Option<Ticket>,
    deadline_ms: u64,
}

impl Check {
    pub fn start(
        &mut self,
        snapshot: &[Collection],
        clearance: Clearance,
        now_ms: u64,
        deadline_ms: u64,
    ) -> Event {
        self.cancel();
        let reports = inspect(snapshot);
        if reports.len() != 1 || reports[0].status != Status::UnverifiedPair {
            return Event::Stopped(Failure::Descriptor);
        }
        if clearance != Clearance::Clear {
            return Event::Stopped(Failure::NotClear);
        }
        if now_ms >= deadline_ms {
            return Event::Stopped(Failure::Timeout);
        }
        self.generation += 1;
        self.deadline_ms = deadline_ms;
        self.request(Property::ProductId)
    }

    fn request(&mut self, property: Property) -> Event {
        let ticket = Ticket {
            generation: self.generation,
            property,
        };
        self.pending = Some(ticket);
        Event::Request(ticket)
    }

    /// Cancel immediately on device removal, suspension or a new conflict.
    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn deadline_ms(&self) -> Option<u64> {
        self.pending.map(|_| self.deadline_ms)
    }

    pub fn tick(&mut self, now_ms: u64) -> Event {
        if self.pending.is_some() && now_ms >= self.deadline_ms {
            self.cancel();
            return Event::Stopped(Failure::Timeout);
        }
        Event::Ignored
    }

    pub fn reply(&mut self, ticket: Ticket, reply: Reply, now_ms: u64) -> Event {
        if self.pending != Some(ticket) {
            return Event::Ignored;
        }
        self.pending = None;
        if now_ms >= self.deadline_ms {
            return Event::Stopped(Failure::Timeout);
        }
        match (ticket.property, reply) {
            (Property::ProductId, Reply::ProductId(K100_OPX)) => self.request(Property::Firmware),
            (Property::ProductId, Reply::ProductId(_)) => Event::Stopped(Failure::WrongProduct),
            (Property::Firmware, Reply::Firmware) => self.request(Property::Layout),
            (Property::Layout, Reply::Layout) => Event::Complete,
            (_, Reply::Partial) => Event::Stopped(Failure::Incomplete),
            (_, Reply::Error) => Event::Stopped(Failure::DeviceError),
            _ => Event::Stopped(Failure::UnexpectedReply),
        }
    }
}

//! Descriptor-only K100 diagnostics. No transport or control handle crosses this boundary.

use std::{collections::BTreeMap, fmt};

pub const CORSAIR: u16 = 0x1b1c;
pub const K100_OPX: u16 = 0x1b7c;
const VENDOR_PAGE: u16 = 0xff42;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interface {
    /// MI and Col are optional annotations, never role selectors.
    pub mi: Option<u8>,
    pub col: Option<u8>,
    pub page: u16,
    pub usage: u16,
    /// Windows HIDP_CAPS lengths include a report ID slot, even for an unnumbered
    /// report. Zero means that direction has no reports.
    pub input_bytes: u16,
    pub output_bytes: u16,
}

#[derive(Clone, Copy)]
pub struct Collection {
    pub vid: u16,
    pub pid: u16,
    /// Opaque, per-snapshot ordinal. Never a device path or the system GUID.
    pub container: usize,
    pub interface: Interface,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    OtherProduct,
    MissingContainer,
    MissingRole,
    DuplicateRole,
    UnexpectedUsage,
    UnexpectedLengths,
    MultipleDevices,
    /// Consistent with the provisional fixture only. Never authorizes control.
    UnverifiedPair,
}

#[derive(Debug)]
pub struct Report {
    pub pid: u16,
    pub status: Status,
    pub interfaces: Vec<Interface>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{CORSAIR:04X}:{:04X} {:?}", self.pid, self.status)?;
        for i in &self.interfaces {
            write!(f, "\n  ")?;
            if let Some(mi) = i.mi {
                write!(f, "MI_{mi:02X} ")?;
            }
            if let Some(col) = i.col {
                write!(f, "COL{col:02X} ")?;
            }
            write!(
                f,
                "usage={:04X}:{:04X} in={} out={} (incl. ID)",
                i.page, i.usage, i.input_bytes, i.output_bytes
            )?;
        }
        Ok(())
    }
}

fn compare(interfaces: &[Interface]) -> Status {
    let mut command = None;
    let mut input = None;
    for interface in interfaces.iter().filter(|i| i.page == VENDOR_PAGE) {
        let slot = match interface.usage {
            1 => &mut command,
            2 => &mut input,
            _ => return Status::UnexpectedUsage,
        };
        if slot.replace(interface).is_some() {
            return Status::DuplicateRole;
        }
    }
    let (Some(command), Some(input)) = (command, input) else {
        return Status::MissingRole;
    };

    // Conservative hypotheses for P2 A, not measured 1B7C lengths. Upstream
    // payload buffers (1024 and 64) do not establish actual HIDP_CAPS sizes.
    if (command.input_bytes, command.output_bytes) != (1025, 1025)
        || (input.input_bytes, input.output_bytes) != (65, 0)
    {
        return Status::UnexpectedLengths;
    }
    Status::UnverifiedPair
}

/// Inspect a single complete snapshot. Never pair across containers or PIDs,
/// select between keyboards, or reuse a previous snapshot after disconnection.
pub fn inspect(snapshot: &[Collection]) -> Vec<Report> {
    let mut groups = BTreeMap::new();
    for c in snapshot.iter().filter(|c| c.vid == CORSAIR) {
        groups
            .entry((c.pid, c.container))
            .or_insert_with(Vec::new)
            .push(c.interface);
    }
    let multiple = groups.keys().filter(|(pid, _)| *pid == K100_OPX).count() > 1;
    groups
        .into_iter()
        .map(|((pid, container), interfaces)| {
            let status = if pid != K100_OPX {
                Status::OtherProduct
            } else if container == 0 {
                Status::MissingContainer
            } else {
                match compare(&interfaces) {
                    Status::UnverifiedPair if multiple => Status::MultipleDevices,
                    status => status,
                }
            };
            Report {
                pid,
                status,
                interfaces,
            }
        })
        .collect()
}

pub struct MockBus {
    pub collections: Vec<Collection>,
    sent: usize,
}

impl MockBus {
    pub fn inspect(&self) -> Vec<Report> {
        inspect(&self.collections)
    }

    /// Record one simulated report without retaining any payload.
    pub fn record_send(&mut self) {
        self.sent += 1;
    }

    pub fn sent_reports(&self) -> usize {
        self.sent
    }
}

pub fn mock_k100() -> MockBus {
    let collections = [
        // MI, Col, page, usage, input and output lengths. Synthetic only.
        (0, Some(1), 1, 6, 9, 2),  // keyboard
        (0, Some(2), 12, 1, 3, 0), // consumer
        (0, Some(3), 1, 2, 6, 0),  // mouse collection on K100, not an MX
        (1, None, VENDOR_PAGE, 1, 1025, 1025),
        (2, None, VENDOR_PAGE, 2, 65, 0),
    ]
    .into_iter()
    .map(
        |(mi, col, page, usage, input_bytes, output_bytes)| Collection {
            vid: CORSAIR,
            pid: K100_OPX,
            container: 1,
            interface: Interface {
                mi: Some(mi),
                col,
                page,
                usage,
                input_bytes,
                output_bytes,
            },
        },
    )
    .collect();
    MockBus {
        collections,
        sent: 0,
    }
}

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
    UnexpectedInputs,
    SharedVendorInterface,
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

    // One Windows 1B7C enumeration matched these HIDP_CAPS lengths.
    // They do not prove that either interface accepts protocol requests.
    if (command.input_bytes, command.output_bytes) != (1025, 1025)
        || (input.input_bytes, input.output_bytes) != (65, 0)
    {
        return Status::UnexpectedLengths;
    }
    // Check the observed composite shape independently of vendor role selection.
    // Never open a control session on the strength of two vendor usages alone.
    for usage in [(1, 6), (12, 1), (1, 2)] {
        let mut inputs = interfaces.iter().filter(|i| (i.page, i.usage) == usage);
        if !inputs.next().is_some_and(|i| i.input_bytes > 0) || inputs.next().is_some() {
            return Status::UnexpectedInputs;
        }
    }
    if command.mi.is_some() && command.mi == input.mi {
        return Status::SharedVendorInterface;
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
        // MI, Col, page, usage, in/out bytes from the reported P2 A snapshot.
        (0, Some(1), 1, 6, 16, 2), // keyboard
        (0, Some(2), 12, 1, 3, 0), // consumer
        (0, Some(3), 1, 2, 9, 0),  // mouse collection on K100, not an MX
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

/// ContainerId in little-endian Windows GUID storage. Neither the null GUID
/// nor the shared system container can establish physical device identity.
#[cfg(any(windows, test))]
pub(crate) fn device_container(guid: u128) -> bool {
    guid != 0 && guid != (u128::MAX << 64)
}

#[test]
fn shared_system_and_null_container_ids_are_not_device_ids() {
    let mut system = [0u8; 16];
    system[8..].fill(0xff);
    assert!(!device_container(0));
    assert!(!device_container(u128::from_le_bytes(system)));
    assert!(device_container(1));
}

/// Match the documented HIDClass hardware ID list (never a device path).
/// Optional MI/Col tags describe the topology only.
#[cfg(any(windows, test))]
pub(crate) fn k100_tags(ids: &[u16]) -> Option<(Option<u8>, Option<u8>)> {
    hardware_tags(ids, r"HID\VID_1B1C", "PID_1B7C")
}

#[cfg(any(windows, test))]
pub(crate) fn hardware_tags(
    ids: &[u16],
    vendor: &str,
    product: &str,
) -> Option<(Option<u8>, Option<u8>)> {
    for id in ids.split(|c| *c == 0).take_while(|s| !s.is_empty()) {
        let text = String::from_utf16_lossy(id).to_ascii_uppercase();
        let mut parts = text.split('&');
        if parts.next() != Some(vendor) || parts.next() != Some(product) {
            continue;
        }
        let tag = |name| {
            let value = parts.clone().find_map(|field| field.strip_prefix(name))?;
            if value.len() == 2 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
                u8::from_str_radix(value, 16).ok()
            } else {
                None
            }
        };
        return Some((tag("MI_"), tag("COL")));
    }
    None
}

#[test]
fn hidclass_filter_ignores_other_products_and_paths() {
    let tags = |text: &str| k100_tags(&text.encode_utf16().collect::<Vec<_>>());
    assert_eq!(
        tags("HID_DEVICE\0HID\\Vid_1b1c&Pid_1b7c&Rev_0000&Mi_00&Col03\0\0"),
        Some((Some(0), Some(3)))
    );
    assert_eq!(tags(r"HID\VID_1B1C&PID_1B7C&MI_0A"), Some((Some(10), None)));
    assert_eq!(
        tags(r"HID\VID_1B1C&PID_1B7C&MI_+1&COL+2"),
        Some((None, None))
    );
    assert_eq!(tags(r"HID\VID_1B1C&PID_1B7C"), Some((None, None)));
    assert_eq!(tags(r"HID\VID_1B1C&PID_1BC5&MI_01"), None);
    assert_eq!(tags(r"HID\VID_1B1C&PID_1B7CA"), None);
    assert_eq!(tags(r"\\?\HID#VID_1B1C&PID_1B7C"), None);
    assert_eq!(tags("HID_DEVICE\0\0HID\\VID_1B1C&PID_1B7C"), None);
}

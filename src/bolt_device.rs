//! Validate the two C548 vendor collections as a pair in one complete snapshot.
use crate::{
    bolt::{PID, VID},
    devices::{Collection, Interface, hardware_tags},
};
use std::fmt;

pub(crate) fn tags(ids: &[u16]) -> Option<(Option<u8>, Option<u8>)> {
    hardware_tags(ids, r"HID\VID_046D", "PID_C548")
}

#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    NotFound,
    WrongProduct,
    AmbiguousReceiver,
    MissingMouse,
    MissingRole,
    DuplicateRole,
    UnexpectedLengths,
    DifferentInterfaces,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Short,
    Long,
}

impl Role {
    pub fn of(i: Interface) -> Option<Self> {
        match (i.page, i.usage) {
            (0xff00, 1) => Some(Self::Short),
            (0xff00, 2) => Some(Self::Long),
            _ => None,
        }
    }

    pub fn matches(self, i: Interface) -> bool {
        let len = match self {
            Self::Short => 7,
            Self::Long => 20,
        };
        Self::of(i) == Some(self) && (i.input_bytes, i.output_bytes) == (len, len)
    }
}

fn check(rows: &[Collection]) -> Status {
    let Some(first) = rows.first() else {
        return Status::NotFound;
    };
    if rows.iter().any(|r| (r.vid, r.pid) != (VID, PID)) {
        return Status::WrongProduct;
    }
    if first.container == 0 || rows.iter().any(|r| r.container != first.container) {
        return Status::AmbiguousReceiver;
    }
    let mut short = None;
    let mut long = None;
    let mut mouse = false;
    for i in rows.iter().map(|c| c.interface) {
        mouse |= (i.page, i.usage) == (1, 2) && i.input_bytes > 0;
        let target = match Role::of(i) {
            Some(Role::Short) => &mut short,
            Some(Role::Long) => &mut long,
            None => continue,
        };
        if target.replace(i).is_some() {
            return Status::DuplicateRole;
        }
    }
    let (Some(short), Some(long)) = (short, long) else {
        return Status::MissingRole;
    };
    if !Role::Short.matches(short) || !Role::Long.matches(long) {
        return Status::UnexpectedLengths;
    }
    if short.mi.zip(long.mi).is_some_and(|(a, b)| a != b) {
        return Status::DifferentInterfaces;
    }
    if !mouse {
        return Status::MissingMouse;
    }
    Status::Ready
}

pub struct Report {
    pub status: Status,
    interfaces: Vec<Interface>,
}

pub(crate) fn inspect(rows: &[Collection]) -> Report {
    Report {
        status: check(rows),
        interfaces: rows.iter().map(|r| r.interface).collect(),
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Bolt {VID:04X}:{PID:04X} | collections={} | {:?}",
            self.interfaces.len(),
            self.status
        )?;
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
                "usage={:04X}:{:04X} in={} out={}",
                i.page, i.usage, i.input_bytes, i.output_bytes
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> [Collection; 3] {
        [(1, 2, 8, 0), (0xff00, 2, 20, 20), (0xff00, 1, 7, 7)].map(
            |(page, usage, input_bytes, output_bytes)| Collection {
                vid: VID,
                pid: PID,
                container: 43210,
                interface: Interface {
                    mi: Some(2),
                    col: None,
                    page,
                    usage,
                    input_bytes,
                    output_bytes,
                },
            },
        )
    }

    #[test]
    fn exact_receiver_hardware_ids_only() {
        let parse = |id: &str| tags(&id.encode_utf16().collect::<Vec<_>>());
        assert_eq!(
            parse("HID_DEVICE\0hid\\vid_046d&pid_c548&mi_02&Col01\0\0"),
            Some((Some(2), Some(1)))
        );
        for id in [
            r"HID\VID_046D&PID_C548F",
            r"HID\VID_046D&PID_C52B",
            r"HID\VID_046D&PID_B034",
            r"HID\VID_0000&PID_C548",
            r"\\?\HID#VID_046D&PID_C548",
            "X\0\0HID\\VID_046D&PID_C548",
        ] {
            assert_eq!(parse(id), None);
        }
    }

    #[test]
    fn windows_c548_snapshot_identifies_only_the_two_vendor_collections() {
        // Windows 11, 16db145. Ready refers to metadata only, before any GET.
        let rows = [
            // MI, Col, page, usage, in/out bytes including the report ID.
            (1, Some(1), 1, 2, 9, 0),
            (1, Some(2), 0x0c, 1, 5, 0),
            (1, Some(3), 1, 0x80, 2, 0),
            (1, Some(4), 1, 0x13, 3, 0),
            (3, None, 0x0d, 5, 29, 0),
            (0, None, 1, 6, 9, 2),
            (2, Some(1), 0xff00, 1, 7, 7),
            (2, Some(2), 0xff00, 2, 20, 20),
        ]
        .map(
            |(mi, col, page, usage, input_bytes, output_bytes)| Collection {
                vid: 0x046d,
                pid: 0xc548,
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
        );
        assert_eq!(inspect(&rows).status, Status::Ready);
        assert!(rows[..6].iter().all(|r| Role::of(r.interface).is_none()));
        assert_eq!(check(&rows[1..]), Status::MissingMouse);
        assert_eq!(check(&rows[..7]), Status::MissingRole);

        let mut untagged = rows;
        untagged.reverse();
        for row in &mut untagged {
            row.interface.mi = None;
            row.interface.col = None;
        }
        assert_eq!(check(&untagged), Status::Ready);
        assert_eq!(Role::of(untagged[0].interface), Some(Role::Long));
        assert_eq!(Role::of(untagged[1].interface), Some(Role::Short));

        let mut changed = rows;
        changed[6].interface.usage = 2;
        assert_eq!(check(&changed), Status::DuplicateRole);
        changed = rows;
        changed[7].container = 2;
        assert_eq!(check(&changed), Status::AmbiguousReceiver);
    }

    #[test]
    fn only_unique_matching_receiver_with_both_reports_is_ready() {
        let rows = sample();
        let report = inspect(&rows);
        assert_eq!(report.status, Status::Ready);
        assert!(!report.to_string().contains("43210"));
        assert!(report.to_string().contains("FF00:0002 in=20 out=20"));
        assert_eq!(check(&[]), Status::NotFound);
        assert_eq!(check(&rows[1..]), Status::MissingMouse);
        assert_eq!(check(&rows[..2]), Status::MissingRole);
        for i in 1..=2 {
            let mut v = rows.to_vec();
            v.push(rows[i]);
            assert_eq!(check(&v), Status::DuplicateRole);
            let mut v = rows;
            v[i].container = 1;
            assert_eq!(check(&v), Status::AmbiguousReceiver);
            v[i].container = rows[0].container;
            v[i].pid = 0xc547;
            assert_eq!(check(&v), Status::WrongProduct);
        }
        assert_eq!(
            check(&rows.map(|mut r| {
                r.container = 0;
                r
            })),
            Status::AmbiguousReceiver
        );
    }

    #[test]
    fn roles_depend_on_usage_and_exact_lengths() {
        for index in 1..=2 {
            let mut rows = sample();
            rows[index].interface.input_bytes -= 1;
            assert_eq!(check(&rows), Status::UnexpectedLengths);
            rows = sample();
            rows[index].interface.output_bytes += 1;
            assert_eq!(check(&rows), Status::UnexpectedLengths);
            rows = sample();
            rows[index].interface.mi = Some(3);
            assert_eq!(check(&rows), Status::DifferentInterfaces);
            rows[index].interface.mi = None;
            assert_eq!(check(&rows), Status::Ready);
            rows[index].interface.page = 0xff43;
            assert_eq!(check(&rows), Status::MissingRole);
        }
    }
}

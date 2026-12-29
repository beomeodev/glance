//! One read-only MX Master 3S BLE snapshot. No report transport or device
//! identifiers in the result. A descriptor match never authorizes control.
use std::fmt;
mod discovery;
#[cfg(test)]
mod discovery_tests;
pub(crate) use discovery::{Discovery, Hints};

pub(crate) const LOGITECH: u16 = 0x046d;
pub(crate) const MX_3S_BLE: u16 = 0xb034;
const LONG: (u16, u16) = (0xff43, 0x0202);
const LONG_BYTES: u16 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Identity {
    HidService,
    NeedsBleParent,
}

impl Identity {
    pub(crate) fn ble(self, ble_parent: bool) -> bool {
        self == Self::HidService || ble_parent
    }
}

/// Match complete hardware ID fields only. Do not use a path, a device name,
/// a receiver PID or a collection number as evidence of a BLE connection.
pub(crate) fn identity(ids: &[u16]) -> Option<Identity> {
    const SERVICE: &str = r"HID\{00001812-0000-1000-8000-00805F9B34FB}_DEV_VID&02046D_PID&B034";
    const GENERIC: &str = r"HID\VID_046D&PID_B034";
    let mut candidate = None;
    for id in ids.split(|c| *c == 0).take_while(|s| !s.is_empty()) {
        let text = String::from_utf16_lossy(id).to_ascii_uppercase();
        if let Some(suffix) = text.strip_prefix(SERVICE)
            && (suffix.is_empty() || suffix.starts_with("&COL") || suffix.starts_with("_REV&"))
        {
            return Some(Identity::HidService);
        }
        if let Some(suffix) = text.strip_prefix(GENERIC)
            && (suffix.is_empty() || suffix.starts_with('&'))
        {
            candidate = Some(Identity::NeedsBleParent);
        }
    }
    candidate
}

pub(crate) fn is_model(name: &[u16]) -> bool {
    let name = String::from_utf16_lossy(name);
    [
        "MX Master 3S",
        "Logitech MX Master 3S",
        "MX Master 3S for Mac",
    ]
    .iter()
    .any(|known| name.trim().eq_ignore_ascii_case(known))
}

#[derive(Clone, Copy, Default)]
pub(crate) enum Cache {
    #[default]
    Missing,
    Level(u8),
    Conflict,
}

impl Cache {
    /// A conflict must survive aggregation across both parents and collections.
    pub(crate) fn merge(self, other: Self) -> Self {
        use Cache::*;
        match (self, other) {
            (Level(101..), _) | (_, Level(101..)) => Conflict,
            (Missing, value) | (value, Missing) => value,
            (Level(a), Level(b)) if a == b => Level(a),
            _ => Conflict,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Evidence {
    pub ble: bool,
    pub model_match: bool,
    pub battery: Cache,
}

impl Evidence {
    pub(crate) fn merge(&mut self, other: Self) {
        if other.ble {
            self.ble = true;
            self.model_match |= other.model_match;
            self.battery = self.battery.merge(other.battery);
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Descriptor {
    pub page: u16,
    pub usage: u16,
    pub input: u16,
    pub output: u16,
    pub feature: u16,
}

// No Debug/Display: container is for equality in this snapshot only.
pub(crate) struct Observation {
    pub container: u128,
    pub descriptor: Descriptor,
    pub evidence: Evidence,
}

#[derive(Debug, PartialEq, Eq)]
enum Status {
    NotFound,
    BleOnly,
    ReviewPid,
    Incomplete,
    Ambiguous,
    MissingHidpp,
    DuplicateHidpp,
    UnexpectedLengths,
    Candidate,
}

pub struct Report {
    status: Status,
    descriptors: Vec<Descriptor>,
    model_match: bool,
    cached_percent: Option<u8>,
    diagnostics: discovery::Diagnostics,
}

impl Report {
    pub fn candidate(&self) -> bool {
        self.status == Status::Candidate
    }
}

pub(crate) fn inspect(items: &[Observation]) -> Report {
    let mut report = Report {
        status: Status::NotFound,
        descriptors: Vec::new(),
        model_match: false,
        cached_percent: None,
        diagnostics: discovery::Diagnostics::default(),
    };
    let Some(first) = items.first() else {
        return report;
    };
    if !crate::devices::device_container(first.container)
        || items.iter().any(|item| item.container != first.container)
    {
        report.status = Status::Ambiguous;
        return report;
    }
    report.descriptors = items.iter().map(|item| item.descriptor).collect();
    report.model_match = items
        .iter()
        .any(|item| item.evidence.ble && item.evidence.model_match);
    let cached = items
        .iter()
        .filter(|item| item.evidence.ble)
        .fold(Cache::Missing, |level, item| {
            level.merge(item.evidence.battery)
        });
    if let Cache::Level(value) = cached {
        report.cached_percent = Some(value);
    }
    let mut vendor = report
        .descriptors
        .iter()
        .filter(|d| (d.page, d.usage) == LONG);
    report.status = match (vendor.next(), vendor.next()) {
        (None, _) => Status::MissingHidpp,
        (_, Some(_)) => Status::DuplicateHidpp,
        (Some(d), _) if d.input != LONG_BYTES || d.output != LONG_BYTES => {
            Status::UnexpectedLengths
        }
        _ => Status::Candidate,
    };
    report
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.diagnostics)?;
        write!(
            f,
            "MX BLE target={LOGITECH:04X}:{MX_3S_BLE:04X} | {:?}",
            self.status
        )?;
        if self.descriptors.is_empty() && !self.model_match {
            return Ok(());
        }
        write!(f, " | name-match={}", self.model_match)?;
        for d in &self.descriptors {
            write!(
                f,
                "\n  usage={:04X}:{:04X} in={} out={} feature={} (incl. ID)",
                d.page, d.usage, d.input, d.output, d.feature
            )?;
        }
        write!(f, "\nWindows battery cache=")?;
        match self.cached_percent {
            Some(value) => write!(f, "{value}%")?,
            None => write!(f, "Unknown")?,
        }
        write!(f, " | charging=Unknown")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    const SERVICE_ID: &str = r"HID\{00001812-0000-1000-8000-00805F9B34FB}_Dev_VID&02046D_PID&B034";

    fn observation(page: u16, usage: u16, battery: Cache) -> Observation {
        Observation {
            container: 987654321,
            descriptor: Descriptor {
                page,
                usage,
                input: 20,
                output: 20,
                feature: 0,
            },
            evidence: Evidence {
                ble: true,
                model_match: true,
                battery,
            },
        }
    }

    fn vendor() -> Observation {
        observation(0xff43, 0x0202, Cache::Level(84))
    }

    #[test]
    fn ble_service_or_independent_ble_parent_required() {
        for suffix in ["", "&Col02", "_REV&0006&Col03"] {
            let ids = wide(&format!("HID_DEVICE\0{SERVICE_ID}{suffix}\0\0"));
            assert!(identity(&ids).unwrap().ble(false));
        }
        let generic = identity(&wide(r"hid\vid_046d&pid_b034&col01")).unwrap();
        assert!(!generic.ble(false));
        assert!(generic.ble(true));
        assert_eq!(
            identity(&wide(&format!("HID_DEVICE\0\0{SERVICE_ID}"))),
            None
        );
    }

    #[test]
    fn ignore_receiver_classic_similar_ids_paths_and_k100_mouse_collection() {
        for other in [
            SERVICE_ID.replace("B034", "B043"),
            SERVICE_ID.replace("00001812", "00001124"),
            SERVICE_ID.replace("046D", "1B1C"),
            format!("{SERVICE_ID}F"),
            r"\\?\hid#vid_046d&pid_b034".to_owned(),
            r"HID\VID_046D&PID_C548".to_owned(),
            r"HID\VID_1B1C&PID_1B7C&MI_00&COL03".to_owned(),
        ] {
            assert_eq!(identity(&wide(&other)), None);
        }
    }

    #[test]
    fn names_are_advisory_and_raw_identifiers_never_reach_output() {
        assert!(is_model(&wide("MX MASTER 3S")));
        assert!(!is_model(&wide("MX Master 3")));
        assert!(!is_model(&wide("MX Master 3S private suffix")));
        let mut row = vendor();
        row.evidence.model_match = false;
        let report = inspect(&[observation(1, 2, Cache::Missing), row]);
        assert!(report.candidate());
        let text = report.to_string();
        assert!(text.contains("046D:B034 | Candidate"));
        assert!(text.contains("usage=FF43:0202 in=20 out=20 feature=0"));
        assert!(text.contains("Windows battery cache=84% | charging=Unknown"));
        assert!(!text.contains("987654321") && !text.contains("private"));
        let mut row = vendor();
        row.evidence = Evidence::default();
        let report = inspect(&[row]);
        assert!(report.candidate() && !report.model_match && report.cached_percent.is_none());
    }

    #[test]
    fn never_select_between_devices_or_duplicate_vendor_collections() {
        assert_eq!(inspect(&[]).status, Status::NotFound);
        for container in [0, 1, u128::MAX << 64] {
            let mut second = vendor();
            second.container = container;
            let report = inspect(&[second, vendor()]);
            assert_eq!(report.status, Status::Ambiguous);
            assert!(report.descriptors.is_empty() && report.cached_percent.is_none());
        }
        assert_eq!(
            inspect(&[vendor(), vendor()]).status,
            Status::DuplicateHidpp
        );
    }

    #[test]
    fn vendor_usage_and_both_lengths_must_match() {
        for (page, usage) in [(1, 2), (0xff00, 2), (0xff43, 1)] {
            let report = inspect(&[observation(page, usage, Cache::Missing)]);
            assert_eq!(report.status, Status::MissingHidpp);
        }
        for (input, output) in [(19, 20), (20, 0), (20, 21), (64, 64)] {
            let mut row = vendor();
            row.descriptor.input = input;
            row.descriptor.output = output;
            assert_eq!(inspect(&[row]).status, Status::UnexpectedLengths);
        }
    }

    #[test]
    fn cache_preserves_zero_and_never_guesses_from_missing_invalid_or_conflicting_values() {
        for value in 0..=u8::MAX {
            let mut row = vendor();
            row.evidence.battery = Cache::Level(value);
            let report = inspect(&[row]);
            assert_eq!(report.cached_percent, (value <= 100).then_some(value));
        }
        for other in [
            Cache::Level(85),
            Cache::Level(200),
            Cache::Level(10).merge(Cache::Level(11)),
        ] {
            let report = inspect(&[observation(1, 2, other), vendor()]);
            assert!(report.to_string().contains("cache=Unknown"));
        }
        let mut row = vendor();
        row.evidence.ble = false;
        let report = inspect(&[row]);
        assert!(report.cached_percent.is_none() && !report.model_match);
    }
}

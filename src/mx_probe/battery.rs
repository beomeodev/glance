//! One HID++ battery observation. Keep the reported status independent of
//! charge percentage and external power. Never synthesize a finer reading.
use std::fmt;

use super::{LEGACY, UNIFIED};

#[derive(Debug)]
pub(super) struct Battery {
    feature: u16,
    levels: u8,
    flags: u8,
    pub(super) percent: Option<u8>,
    pub(super) level_or_next: u8,
    pub(super) status: u8,
    pub(super) external: Option<u8>,
}

impl Battery {
    /// Require the B034 capabilities and a complete initial sample before
    /// accepting unsolicited percentages in the same session.
    pub(super) fn observed_unified(&self) -> bool {
        let (Some(percent), Some(external)) = (self.percent, self.external) else {
            return false;
        };
        self.feature == UNIFIED
            && self.levels == 0x0f
            && self.flags == 0x03
            && valid_status(percent, self.level_or_next, self.status, external)
    }

    pub(super) fn precise(&self) -> bool {
        self.percent.is_some()
    }

    fn hint(&self) -> &'static str {
        match (self.feature, self.status) {
            (_, 0) => "Discharging",
            (_, 1) => "Charging",
            (LEGACY, 2) => "ChargingFinal",
            (UNIFIED, 2) | (LEGACY, 4) => "ChargingSlow",
            (_, 3) => "Complete",
            (UNIFIED, 4) | (LEGACY, 5..=7) => "Error",
            _ => "Unknown",
        }
    }
}

pub(super) fn valid_status(percent: u8, level: u8, status: u8, external: u8) -> bool {
    percent <= 100 && matches!(level, 1 | 2 | 4 | 8) && status <= 3 && external <= 1
}

/// Accept the defined fields or their short/long report payloads. The
/// fourth unified status byte is unavailable on a short response.
pub(super) fn parse(feature: u16, caps: &[u8], status: &[u8]) -> Option<Battery> {
    if !matches!(caps.len(), 2 | 3 | 16) || !matches!(status.len(), 3 | 4 | 16) {
        return None;
    }
    let levels = caps[0];
    let flags = caps[1];
    let supported = match feature {
        UNIFIED => flags & 2 != 0,
        // Legacy capacity can be a placeholder while charging or complete.
        LEGACY => levels >= 10 && flags & 2 != 0 && status[2] == 0,
        _ => return None,
    };
    Some(Battery {
        feature,
        levels,
        flags,
        percent: (supported && status[0] <= 100).then_some(status[0]),
        level_or_next: status[1],
        status: status[2],
        external: status.get(3).copied().filter(|_| feature == UNIFIED),
    })
}

impl fmt::Display for Battery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Battery feature={:04X} | ", self.feature)?;
        if self.feature == UNIFIED {
            write!(
                f,
                "supportedMask=0x{:02X} levelMask=0x{:02X}",
                self.levels, self.level_or_next
            )?;
        } else {
            write!(f, "levelCount={} next={}", self.levels, self.level_or_next)?;
        }
        write!(f, " flags=0x{:02X} | percent=", self.flags)?;
        match self.percent {
            Some(value) => write!(f, "{value}")?,
            None => write!(f, "Unknown")?,
        }
        write!(
            f,
            " status={} hint={} externalPower=",
            self.status,
            self.hint()
        )?;
        match self.external {
            Some(value) => write!(f, "{value}"),
            None => write!(f, "Unknown"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_soc_distinguishes_zero_unknown_and_coarse_levels() {
        for value in 0..=u8::MAX {
            let report = parse(UNIFIED, &[0, 2], &[value, 0, 0]).unwrap();
            assert_eq!(report.precise(), value <= 100);
            assert_eq!(report.percent, (value <= 100).then_some(value));
            let coarse = parse(UNIFIED, &[15, 1], &[value, 8, 3, 1]).unwrap();
            assert!(!coarse.precise());
            assert!(coarse.to_string().contains("percent=Unknown"));
        }
    }

    #[test]
    fn legacy_percentage_requires_mileage_and_reliable_capacity() {
        for (levels, flags) in [(9, 2), (100, 4)] {
            assert!(
                !parse(LEGACY, &[levels, flags], &[92, 90, 0])
                    .unwrap()
                    .precise()
            );
        }
        for value in [0, 99, 100, 101, 255] {
            let report = parse(LEGACY, &[10, 2], &[value, 0, 0]).unwrap();
            assert_eq!(report.percent, (value <= 100).then_some(value));
        }
        for status in 1..=7 {
            assert!(!parse(LEGACY, &[100, 6], &[0, 0, status]).unwrap().precise());
        }
    }

    #[test]
    fn hints_are_feature_specific_and_do_not_change_a_unified_reading() {
        for (status, unified, legacy) in [
            (0, "Discharging", "Discharging"),
            (1, "Charging", "Charging"),
            (2, "ChargingSlow", "ChargingFinal"),
            (3, "Complete", "Complete"),
            (4, "Error", "ChargingSlow"),
            (5, "Unknown", "Error"),
            (255, "Unknown", "Unknown"),
        ] {
            let report = parse(UNIFIED, &[0, 3], &[92, 0, status, 1]).unwrap();
            assert_eq!(report.hint(), unified);
            assert_eq!(report.percent, Some(92));
            assert_eq!(
                parse(LEGACY, &[100, 6], &[0, 0, status]).unwrap().hint(),
                legacy
            );
        }
    }

    #[test]
    fn short_or_absent_external_power_and_padding_are_never_inferred() {
        let short = parse(UNIFIED, &[15, 3, 0], &[0, 1, 0]).unwrap();
        assert_eq!(
            short.to_string(),
            "Battery feature=1004 | supportedMask=0x0F levelMask=0x01 flags=0x03 | percent=0 status=0 hint=Discharging externalPower=Unknown"
        );
        let mut status = [0xab; 16];
        status[..4].copy_from_slice(&[91, 4, 0, 0]);
        let unified = parse(UNIFIED, &[15, 3], &status).unwrap();
        assert_eq!(unified.external, Some(0));
        let legacy = parse(LEGACY, &[10, 2], &status).unwrap();
        assert_eq!(
            legacy.to_string(),
            "Battery feature=1000 | levelCount=10 next=4 flags=0x02 | percent=91 status=0 hint=Discharging externalPower=Unknown"
        );
    }

    #[test]
    fn rejects_missing_fields_oversized_reports_and_other_features() {
        assert!(parse(0x1001, &[15, 2], &[99, 4, 0]).is_none());
        for length in [0, 1, 5, 15, 17] {
            assert!(parse(UNIFIED, &vec![0; length], &[99, 4, 0]).is_none());
            assert!(parse(LEGACY, &[10, 2], &vec![0; length]).is_none());
        }
        assert!(parse(UNIFIED, &[0, 3], &[99, 4]).is_none());
    }
}

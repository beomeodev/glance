//! P2 B: only three Bragi GET_PROPERTY queries on the wired command collection.
//! See docs/K100-REVIEW.md for the source revisions and hardware boundary.
use crate::properties::Property;

/// HIDP_CAPS length measured on one 1B7C, including the Windows report ID slot.
pub const REPORT_LEN: usize = 1025;
const GET: u8 = 0x02;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    ProductId(u16),
    // Preserve numeric replies without assuming a firmware or key layout mapping.
    Firmware(u32),
    Layout(u32),
}

/// No raw report bytes in diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    Length,
    ReportId,
    Header,
    Command,
    Device(u8),
    UnexpectedTail,
    ProductWidth,
}

pub fn request(property: Property) -> [u8; REPORT_LEN] {
    let key: u16 = match property {
        Property::ProductId => 0x12,
        Property::Firmware => 0x13,
        Property::Layout => 0x41,
    };
    let mut output = [0; REPORT_LEN];
    output[1] = 0x08;
    output[2] = GET;
    output[3..5].copy_from_slice(&key.to_le_bytes());
    output
}

/// The response echoes GET but has no property or transaction ID. The caller
/// must serialize requests and discard the session on loss of synchronization.
pub fn decode(property: Property, report: &[u8]) -> Result<Value, DecodeError> {
    let value = response_word(GET, report)?;
    match property {
        Property::ProductId => u16::try_from(value)
            .map(Value::ProductId)
            .map_err(|_| DecodeError::ProductWidth),
        Property::Firmware => Ok(Value::Firmware(value)),
        Property::Layout => Ok(Value::Layout(value)),
    }
}

pub(crate) fn response_word(command: u8, report: &[u8]) -> Result<u32, DecodeError> {
    if report.len() != REPORT_LEN {
        return Err(DecodeError::Length);
    }
    if report[0] != 0 {
        return Err(DecodeError::ReportId);
    }
    // Wired target 0 only. Exclude request echoes, transport errors and
    // responses addressed to other devices, even with a matching opcode.
    if report[1] != 0 {
        return Err(DecodeError::Header);
    }
    if report[2] != command {
        return Err(DecodeError::Command);
    }
    if report[3] != 0 {
        return Err(DecodeError::Device(report[3]));
    }
    // Conservative P2 B guard until the device reply format is confirmed.
    if report[8..].iter().any(|&byte| byte != 0) {
        return Err(DecodeError::UnexpectedTail);
    }
    Ok(u32::from_le_bytes([
        report[4], report[5], report[6], report[7],
    ]))
}

//! One read-only snapshot of a Bolt receiver's pairing table. A pairing
//! record can outlive a connection and never authorizes device control.
use std::fmt;

/// Distinct consent and device access scopes for the Windows launcher.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Trial {
    Metadata,
    Pairing,
    Mouse,
    Buttons,
    Actions,
    Repeat,
    Input,
    Wheel,
    Scroll,
}

pub const VID: u16 = 0x046d;
pub const PID: u16 = 0xc548;
const SLOTS: u8 = 6;
const OBSERVED_WPID: u16 = 0xb034;
const REVIEW_WPID: u16 = 0xb043;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Mouse(u16),
    Other,
    Error(u8),
    Unexpected,
}

/// Short errors echo the register, but not the slot. Only one GET may be
/// outstanding. Never retain the serial or other trailing fields.
pub fn decode(slot: u8, bytes: &[u8]) -> Reply {
    if !(1..=SLOTS).contains(&slot) {
        return Reply::Unexpected;
    }
    match bytes {
        [0x10, 0xff, 0x8f, 0x83, 0xb5, code, 0] => Reply::Error(*code),
        [0x11, 0xff, 0x83, 0xb5, sub, kind, lo, hi, ..]
            if bytes.len() == 20 && *sub == 0x50 + slot =>
        {
            let wpid = u16::from_le_bytes([*lo, *hi]);
            if matches!(wpid, 0 | 0xffff) {
                Reply::Unexpected
            } else if kind & 0x0f == 2 {
                Reply::Mouse(wpid)
            } else {
                Reply::Other
            }
        }
        _ => Reply::Unexpected,
    }
}

pub trait Transport {
    type Error;
    fn exchange(&mut self, request: &[u8; 7]) -> Result<Reply, Self::Error>;
}

#[derive(Debug)]
enum Stop {
    Unexpected,
    Error(u8),
    Transport,
}

#[derive(Debug, Default)]
pub struct Summary {
    requests: usize,
    invalid_address: u8,
    invalid_value: u8,
    unknown_device: u8,
    matches: [Option<u16>; SLOTS as usize],
    stopped: Option<Stop>,
}

impl Summary {
    pub fn requests(&self) -> usize {
        self.requests
    }

    pub fn candidate(&self) -> bool {
        self.stopped.is_none()
            && self.requests == usize::from(SLOTS)
            && self.invalid_address == 0
            && self.invalid_value == 0
            && self.matches.iter().flatten().copied().eq([OBSERVED_WPID])
    }

    /// Restrict a follow-up probe to the observed C548 pairing pattern:
    /// one B034 and UnknownDevice for every other slot in this snapshot.
    /// The slot may change between scans and does not establish a live link.
    pub fn observed_slot(&self) -> Option<u8> {
        if !self.candidate() || self.unknown_device != SLOTS - 1 {
            return None;
        }
        (1..=SLOTS).find(|&slot| self.matches[usize::from(slot - 1)] == Some(OBSERVED_WPID))
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Bolt slot requests={}/{SLOTS} | 02 InvalidAddress={} 03 InvalidValue={} 08 UnknownDevice={}",
            self.requests, self.invalid_address, self.invalid_value, self.unknown_device
        )?;
        let mut count = 0;
        for (index, entry) in self.matches.iter().enumerate() {
            if let Some(wpid) = entry {
                count += 1;
                write!(f, "\n  Mouse slot={} WPID={wpid:04X}", index + 1)?;
                if *wpid == REVIEW_WPID {
                    write!(f, " (unverified WPID)")?;
                }
            }
        }
        write!(f, "\nMX pairing=")?;
        if count > 1 {
            write!(f, "Ambiguous")?;
        } else if self.candidate() {
            write!(f, "Candidate")?;
        } else if self.stopped.is_some() || self.requests != usize::from(SLOTS) {
            write!(f, "Incomplete")?;
        } else if count > 0 || self.invalid_address > 0 || self.invalid_value > 0 {
            write!(f, "Review")?;
        } else {
            write!(f, "No match")?;
        }
        match self.stopped {
            Some(Stop::Unexpected) => write!(f, " | unexpected reply"),
            Some(Stop::Error(code)) => write!(f, " | receiver error=0x{code:02X}"),
            Some(Stop::Transport) => write!(f, " | transport stopped"),
            None => Ok(()),
        }
    }
}

/// Query the receiver only, once per slot. Different implementations model
/// absent slots differently. Keep their status codes distinct and never infer
/// that a slot is empty from a generic address or value error.
pub fn scan<T: Transport>(io: &mut T) -> Result<Summary, (Summary, T::Error)> {
    let mut summary = Summary::default();
    for slot in 1..=SLOTS {
        let request = [0x10, 0xff, 0x83, 0xb5, 0x50 + slot, 0, 0];
        summary.requests += 1;
        match io.exchange(&request) {
            Ok(Reply::Mouse(wpid @ (OBSERVED_WPID | REVIEW_WPID))) => {
                summary.matches[usize::from(slot - 1)] = Some(wpid);
            }
            Ok(Reply::Mouse(_) | Reply::Other) => {}
            Ok(Reply::Error(0x02)) => summary.invalid_address += 1,
            Ok(Reply::Error(0x03)) => summary.invalid_value += 1,
            Ok(Reply::Error(0x08)) => summary.unknown_device += 1,
            Ok(Reply::Error(code)) => summary.stopped = Some(Stop::Error(code)),
            Ok(Reply::Unexpected) => summary.stopped = Some(Stop::Unexpected),
            Err(error) => {
                summary.stopped = Some(Stop::Transport);
                return Err((summary, error));
            }
        }
        if summary.stopped.is_some() {
            break;
        }
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairing(sub: u8, kind: u8, lo: u8, hi: u8) -> [u8; 20] {
        let mut bytes = [0; 20];
        bytes[..8].copy_from_slice(&[0x11, 0xff, 0x83, 0xb5, sub, kind, lo, hi]);
        bytes[8..12].copy_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
        bytes
    }

    #[test]
    fn kind_is_the_low_nibble_and_wpid_is_little_endian() {
        for kind in [2, 0x42] {
            let bytes = pairing(0x56, kind, 0x34, 0xb0);
            assert_eq!(decode(6, &bytes), Reply::Mouse(0xb034));
        }
        assert_eq!(decode(1, &pairing(0x51, 0x41, 0x34, 0xb0)), Reply::Other);
        assert_eq!(
            decode(1, &pairing(0x51, 2, 0xb0, 0x34)),
            Reply::Mouse(0x34b0)
        );
        for invalid in [0, 0xff] {
            assert_eq!(
                decode(1, &pairing(0x51, 2, invalid, invalid)),
                Reply::Unexpected
            );
        }
    }

    #[test]
    fn enforce_exact_receiver_register_slot_and_lengths() {
        let success = pairing(0x51, 2, 0x34, 0xb0);
        let error = [0x10, 0xff, 0x8f, 0x83, 0xb5, 8, 0];
        for bytes in [&success[..], &error[..]] {
            for invalid in [0, 7, 255] {
                assert_eq!(decode(invalid, bytes), Reply::Unexpected);
            }
            for end in 0..bytes.len() {
                assert_eq!(decode(1, &bytes[..end]), Reply::Unexpected);
            }
            assert_eq!(decode(1, &[bytes, &[0]].concat()), Reply::Unexpected);
            for i in 0..5 {
                let mut changed = bytes.to_vec();
                changed[i] ^= 1;
                assert_eq!(decode(1, &changed), Reply::Unexpected);
            }
        }
        assert_eq!(decode(2, &success), Reply::Unexpected);
        assert_eq!(decode(1, &error), Reply::Error(8));
        assert_eq!(
            decode(1, &[0x10, 0xff, 0x8f, 0x83, 0xb5, 8, 1]),
            Reply::Unexpected
        );
    }

    struct Script {
        replies: [Reply; 6],
        calls: usize,
        timeout: Option<usize>,
    }

    impl Script {
        fn new(replies: [Reply; 6]) -> Self {
            Self {
                replies,
                calls: 0,
                timeout: None,
            }
        }
    }

    impl Transport for Script {
        type Error = &'static str;
        fn exchange(&mut self, request: &[u8; 7]) -> Result<Reply, Self::Error> {
            self.calls += 1;
            assert!(self.calls <= 6);
            assert_eq!(
                *request,
                [0x10, 0xff, 0x83, 0xb5, 0x50 + self.calls as u8, 0, 0]
            );
            if self.timeout == Some(self.calls) {
                return Err("timeout");
            }
            Ok(self.replies[self.calls - 1])
        }
    }

    const UNKNOWN: Reply = Reply::Error(8);
    const MX: Reply = Reply::Mouse(0xb034);
    const REVIEW: Reply = Reply::Mouse(0xb043);

    #[test]
    fn observed_c548_pairing_uses_the_current_snapshot_slot() {
        // Windows 9d3574d reported the mouse in slot 2. The other slots
        // and the payload beyond the WPID below are synthetic.
        for slot in [2, 6, 1, 3, 4, 5] {
            let mut replies = [UNKNOWN; 6];
            replies[usize::from(slot - 1)] = decode(slot, &pairing(0x50 + slot, 0x42, 0x34, 0xb0));
            let summary = scan(&mut Script::new(replies)).unwrap();
            assert_eq!(summary.observed_slot(), Some(slot));
            assert_eq!(
                summary.to_string(),
                format!(
                    "Bolt slot requests=6/6 | 02 InvalidAddress=0 03 InvalidValue=0 08 UnknownDevice=5\n  Mouse slot={slot} WPID=B034\nMX pairing=Candidate"
                )
            );
        }
    }

    #[test]
    fn another_device_or_unresolved_reply_prevents_a_follow_up_probe() {
        for other in [
            Reply::Other,
            Reply::Mouse(0xabcd),
            MX,
            REVIEW,
            Reply::Error(2),
            Reply::Error(3),
            Reply::Unexpected,
        ] {
            let mut io = Script::new([UNKNOWN, MX, UNKNOWN, UNKNOWN, UNKNOWN, other]);
            let summary = scan(&mut io).unwrap();
            assert_eq!(summary.observed_slot(), None, "{other:?}");
        }
    }

    #[test]
    fn no_early_selection_and_no_unrelated_device_details() {
        let mouse = decode(6, &pairing(0x56, 0x42, 0x34, 0xb0));
        let mut io = Script::new([
            UNKNOWN,
            Reply::Other,
            Reply::Mouse(0xabcd),
            UNKNOWN,
            UNKNOWN,
            mouse,
        ]);
        let summary = scan(&mut io).unwrap();
        assert_eq!((summary.requests(), io.calls), (6, 6));
        assert!(summary.candidate());
        assert_eq!(
            summary.to_string(),
            "Bolt slot requests=6/6 | 02 InvalidAddress=0 03 InvalidValue=0 08 UnknownDevice=3\n  Mouse slot=6 WPID=B034\nMX pairing=Candidate"
        );
    }

    #[test]
    fn no_selection_for_absent_unverified_or_duplicate_matches() {
        let mut replies = [UNKNOWN; 6];
        let absent = scan(&mut Script::new(replies)).unwrap();
        assert!(!absent.candidate());
        assert_eq!(absent.observed_slot(), None);
        assert!(absent.to_string().contains("No match"));
        replies[0] = REVIEW;
        let tentative = scan(&mut Script::new(replies)).unwrap();
        assert!(!tentative.candidate());
        assert_eq!(tentative.observed_slot(), None);
        assert!(
            tentative
                .to_string()
                .contains("WPID=B043 (unverified WPID)")
        );
        for first in [REVIEW, MX] {
            replies[0] = first;
            replies[5] = MX;
            let both = scan(&mut Script::new(replies)).unwrap();
            assert!(!both.candidate());
            let text = both.to_string();
            assert!(
                text.contains("Ambiguous") && text.contains("slot=1") && text.contains("slot=6")
            );
        }
    }

    #[test]
    fn unresolved_slot_errors_are_distinct_and_do_not_hide_later_matches() {
        let mut io = Script::new([
            Reply::Error(2),
            Reply::Error(3),
            UNKNOWN,
            UNKNOWN,
            UNKNOWN,
            MX,
        ]);
        let summary = scan(&mut io).unwrap();
        assert_eq!(io.calls, 6);
        assert!(!summary.candidate());
        let text = summary.to_string();
        assert!(text.contains("02 InvalidAddress=1 03 InvalidValue=1 08 UnknownDevice=3"));
        assert!(text.contains("slot=6 WPID=B034") && text.contains("Review"));
    }

    #[test]
    fn all_other_errors_or_unexpected_replies_stop_even_after_a_match() {
        for code in 0..=255 {
            if matches!(code, 2 | 3 | 8) {
                continue;
            }
            let mut io = Script::new([MX, Reply::Error(code), UNKNOWN, UNKNOWN, UNKNOWN, UNKNOWN]);
            let partial = scan(&mut io).unwrap();
            assert_eq!((io.calls, partial.requests()), (2, 2));
            assert!(!partial.candidate());
            assert!(partial.to_string().contains(&format!("error=0x{code:02X}")));
        }
        let mut io = Script::new([MX, UNKNOWN, UNKNOWN, UNKNOWN, UNKNOWN, Reply::Unexpected]);
        let partial = scan(&mut io).unwrap();
        assert_eq!(io.calls, 6);
        assert!(!partial.candidate());
        assert!(
            partial
                .to_string()
                .contains("Incomplete | unexpected reply")
        );
    }

    #[test]
    fn timeout_reports_partial_matches_and_never_advances_or_retries() {
        for failed in 1..=6 {
            let mut io = Script::new([MX, UNKNOWN, UNKNOWN, UNKNOWN, UNKNOWN, UNKNOWN]);
            io.timeout = Some(failed);
            let (partial, err) = scan(&mut io).unwrap_err();
            assert_eq!(err, "timeout");
            assert_eq!((io.calls, partial.requests()), (failed, failed));
            assert!(!partial.candidate());
            assert_eq!(partial.observed_slot(), None);
            assert_eq!(partial.to_string().contains("WPID=B034"), failed > 1);
            assert!(
                partial
                    .to_string()
                    .contains("Incomplete | transport stopped")
            );
        }
    }
}

//! Volatile general lighting on handle 0. Six positions observed on one
//! 1B7C during P2 D. The static test reuses its G1 frame unchanged.
use crate::{
    bragi::{DecodeError, REPORT_LEN, response_word},
    config::Rgb,
    lights::Language,
};

// Windows report ID, wired target, opcode and operands. Resource 0x22
// takes a 581-byte payload: 0x0012 followed by 193 interleaved RGB triples.
const OPEN: [u8; 6] = [0, 8, 0x0d, 0, 0x22, 0];
const WRITE: [u8; 10] = [0, 8, 6, 0, 0x45, 2, 0, 0, 0x12, 0];
const CLOSE: [u8; 5] = [0, 8, 5, 1, 0];
const FRAME_END: usize = WRITE.len() + 193 * 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Top3,
    Pad3,
    G1,
    G6,
    Sides,
    Dial,
}

fn packet(header: &[u8]) -> [u8; REPORT_LEN] {
    let mut report = [0; REPORT_LEN];
    report[..header.len()].copy_from_slice(header);
    report
}

pub fn open() -> [u8; REPORT_LEN] {
    packet(&OPEN)
}

fn paint(report: &mut [u8; REPORT_LEN], indices: impl Iterator<Item = usize>, color: Rgb) {
    for index in indices {
        let offset = WRITE.len() + 3 * index;
        report[offset..offset + 3].copy_from_slice(&color);
    }
}

pub fn frame(step: Step) -> [u8; REPORT_LEN] {
    let (indices, color) = match step {
        Step::Top3 => (32..=32, [48, 0, 0]),
        Step::Pad3 => (91..=91, [0, 48, 0]),
        Step::G1 => (131..=131, [0, 0, 48]),
        Step::G6 => (136..=136, [48, 0, 0]),
        Step::Sides => (160..=181, [0, 48, 0]),
        Step::Dial => (182..=189, [0, 0, 48]),
    };
    let mut report = packet(&WRITE);
    paint(&mut report, indices, color);
    report
}

/// Peak channel in the IME test's volatile frames, independent of P2.
pub const IME_RGB_PEAK: u8 = 204;

/// Diagnostic palette only. Among these candidate positions, P2 D
/// confirmed just the top-row 3 (32) on the target 1B7C.
pub fn language_frame(language: Language) -> [u8; REPORT_LEN] {
    // Scale the original trial palette from 48 to 204 (80% of 255),
    // keeping each hue to the nearest channel step. No device setting.
    let peak = IME_RGB_PEAK;
    let [letters_space, numbers_symbols] =
        language.zone_colors([0, 0, peak], [peak, 123, 0], [136, 0, peak]);
    let mut report = packet(&WRITE);
    paint(&mut report, (4..=29).chain([44]), letters_space);
    // Use the backslash candidate (49), leaving non-US hash (50) dark.
    paint(
        &mut report,
        (30..=39).chain(45..=49).chain(51..=56),
        numbers_symbols,
    );
    report
}

pub fn close() -> [u8; REPORT_LEN] {
    packet(&CLOSE)
}

/// Require a status-only ACK. Consecutive writes share an opcode, so even
/// a valid ACK cannot identify a particular frame or prove visible output.
pub fn check(request: &[u8; REPORT_LEN], response: &[u8; REPORT_LEN]) -> Result<(), DecodeError> {
    let used = if request.starts_with(&OPEN) {
        OPEN.len()
    } else if request.starts_with(&WRITE) {
        FRAME_END
    } else if request.starts_with(&CLOSE) {
        CLOSE.len()
    } else {
        return Err(DecodeError::Header);
    };
    if request[used..].iter().any(|&byte| byte != 0) || response_word(request[2], response)? != 0 {
        return Err(DecodeError::UnexpectedTail);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_general_lighting_on_handle_zero() {
        let bind = open();
        assert_eq!(&bind[..6], &[0, 8, 13, 0, 34, 0]);
        assert!(bind[6..].iter().all(|&b| b == 0));
        let unbind = close();
        assert_eq!(&unbind[..5], &[0, 8, 5, 1, 0]);
        assert!(unbind[5..].iter().all(|&b| b == 0));
    }

    #[test]
    fn each_step_fits_one_write_and_lights_only_the_selected_channel_and_range() {
        for (step, indices, channel) in [
            (Step::Top3, 32..=32, 0),
            (Step::Pad3, 91..=91, 1),
            (Step::G1, 131..=131, 2),
            (Step::G6, 136..=136, 0),
            (Step::Sides, 160..=181, 1),
            (Step::Dial, 182..=189, 2),
        ] {
            let report = frame(step);
            assert_eq!(&report[..4], &[0, 8, 6, 0]);
            assert_eq!(&report[4..8], &581u32.to_le_bytes());
            assert_eq!(&report[8..10], &[0x12, 0]);
            for (i, &value) in report[10..].iter().enumerate() {
                let lit = i % 3 == channel && indices.contains(&(i / 3));
                assert_eq!(value, if lit { 48 } else { 0 }, "{step:?} byte {i}");
            }
        }
    }

    #[test]
    fn language_probe_lights_only_the_two_candidate_zones() {
        let peak = u16::from(crate::config::Config::default().lights.brightness_pct) * 255 / 100;
        assert_eq!(peak, u16::from(IME_RGB_PEAK));
        // Independent reference: the previous dim trial's channel ratios.
        let brighter = |rgb: Rgb| rgb.map(|x| ((u16::from(x) * peak + 24) / 48) as u8);
        for (language, letters, symbols) in [
            (Language::Korean, [0, 0, 48], [0, 0, 48]),
            (Language::English, [48, 29, 0], [0; 3]),
            (Language::Unknown, [32, 0, 48], [32, 0, 48]),
        ] {
            let report = language_frame(language);
            assert_eq!(&report[..10], &[0, 8, 6, 0, 0x45, 2, 0, 0, 0x12, 0]);
            for (index, &rgb) in report[10..589].as_chunks::<3>().0.iter().enumerate() {
                let expected = match index {
                    4..=29 | 44 => brighter(letters),
                    30..=39 | 45..=49 | 51..=56 => brighter(symbols),
                    _ => [0; 3],
                };
                assert_eq!(rgb, expected, "{language:?} LED {index}");
            }
            assert!(report[589..].iter().all(|&b| b == 0));
        }
    }

    #[test]
    fn require_matching_opcode_and_zero_status_without_data_or_echo() {
        for request in [open(), frame(Step::G1), close()] {
            let mut ack = [0; REPORT_LEN];
            ack[2] = request[2];
            assert_eq!(check(&request, &ack), Ok(()));
            assert!(check(&request, &request).is_err());
            for offset in [0, 1, 2, 3, 4, 7, 8, 1024] {
                let mut bad = ack;
                bad[offset] ^= 1;
                assert!(check(&request, &bad).is_err());
            }
            let mut other_handle = request;
            let handle = if request[2] == 5 { 4 } else { 3 };
            other_handle[handle] = 1;
            assert!(check(&other_handle, &ack).is_err());
            let mut stray = request;
            stray[1024] = 1;
            assert!(check(&stray, &ack).is_err());
        }
    }
}

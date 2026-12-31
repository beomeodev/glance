//! P2 E. Keep only selected controls and counters for one short diagnostic.
//! No input dispatch, raw reports, text, timestamps or OS identifiers.
use std::fmt;

/// Select exactly one set of effects for a confirmed K100 guide.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub enum KeyTrial {
    #[default]
    Keys,
    Apps,
    Shortcuts,
    Terminal,
}

pub const LEFT_MS: u64 = 13_000;
pub const WINDOW_MS: u64 = 18_000;
pub const REPORT_LEN: usize = 65;

/// Common decoder for 1B7C input diagnostics. Discard all unselected
/// bits immediately, including standard keyboard and text input.
pub(crate) enum Selected {
    Bitmap { left: u8, volume: u8 },
    Dial(i16),
    Unrelated,
}

pub(crate) fn selected(report: &[u8]) -> Option<Selected> {
    if report.len() != REPORT_LEN || report[..2] != [0, 0] {
        return None;
    }
    Some(match report[2] {
        // LSB-first bitmap starting at byte 3. Only 131..137 and 103/104.
        2 => Selected::Bitmap {
            left: (report[19] >> 3) | ((report[20] & 3) << 5),
            volume: (report[15] >> 7) | ((report[16] & 1) << 1),
        },
        5 if report[3..5] == [0x60, 0] => {
            Selected::Dial(i16::from_le_bytes([report[5], report[6]]))
        }
        _ => Selected::Unrelated,
    })
}

#[derive(Default)]
pub struct Summary {
    previous: Option<u16>,
    held_at_start: bool,
    down: [u32; 7],
    up: [u32; 7],
    clockwise: u32,
    counterclockwise: u32,
    left_phase_volume: [u32; 2],
    roller_phase_volume: [u32; 2],
    roller_dial_steps: u32,
    bitmap_seen: bool,
    malformed: u32,
    unexpected: bool,
    progress: u8,
}

impl Summary {
    /// The report ID slot is part of the Windows read. The vendor data starts
    /// at offset 1 and its notification ID at offset 2.
    pub fn observe(&mut self, report: &[u8], elapsed_ms: u64) {
        if elapsed_ms >= WINDOW_MS {
            return;
        }
        let roller = elapsed_ms >= LEFT_MS;
        match selected(report) {
            None => self.malformed = self.malformed.saturating_add(1),
            Some(Selected::Bitmap { left, volume }) => {
                self.buttons(u16::from(left) | (u16::from(volume) << 7), roller);
            }
            Some(Selected::Dial(delta)) => {
                let steps = u32::from(delta.unsigned_abs());
                if roller {
                    self.roller_dial_steps = self.roller_dial_steps.saturating_add(steps);
                    self.unexpected = true;
                } else {
                    if delta > 0 {
                        self.clockwise = self.clockwise.saturating_add(steps);
                    } else {
                        self.counterclockwise = self.counterclockwise.saturating_add(steps);
                    }
                    if !matches!((self.progress, delta), (14, 1) | (15, -1)) {
                        self.unexpected = true;
                    } else {
                        self.progress += 1;
                    }
                }
            }
            Some(Selected::Unrelated) => {}
        }
    }

    fn buttons(&mut self, mask: u16, roller: bool) {
        // Only arm from a released baseline. The first bitmap after a
        // connection is an observation, never a new button press.
        self.bitmap_seen = true;
        let Some(previous) = self.previous else {
            if mask != 0 {
                self.held_at_start = true;
            } else {
                self.previous = Some(0);
            }
            return;
        };
        self.previous = Some(mask);
        let changed = mask ^ previous;
        if changed == 0 {
            return;
        }
        if changed.count_ones() > 1 || mask.count_ones() > 1 {
            self.unexpected = true;
        }
        for index in 0..9 {
            let bit = 1 << index;
            if changed & bit == 0 {
                continue;
            }
            let down = mask & bit != 0;
            if index >= 7 {
                self.unexpected |= !roller;
                if down {
                    // Attribute each rising edge to its own window, even when
                    // the release lands on the other side of the boundary.
                    let volume = if roller {
                        &mut self.roller_phase_volume
                    } else {
                        &mut self.left_phase_volume
                    };
                    let count = &mut volume[index - 7];
                    *count = count.saturating_add(1);
                    // Optional vendor notifications, when present, should
                    // follow the requested single up then single down.
                    self.unexpected |= !matches!(*volume, [1, 0] | [1, 1]);
                }
                continue;
            }
            let count = if down {
                &mut self.down[index]
            } else {
                &mut self.up[index]
            };
            *count = count.saturating_add(1);
            let edge = index as u8 * 2 + u8::from(!down);
            if roller || self.progress != edge {
                self.unexpected = true;
            } else {
                self.progress += 1;
            }
        }
    }

    fn unexpected(&self) -> bool {
        self.unexpected || !matches!(self.roller_phase_volume, [0, 0] | [1, 1])
    }

    /// A match only describes the observed vendor signals. Neither silence
    /// nor a single pair of edges proves that Windows volume was stable.
    pub fn matches_sequence(&self) -> bool {
        self.progress == 16
            && !self.unexpected()
            && self.malformed == 0
            && !self.held_at_start
            && self.previous == Some(0)
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Down/up:")?;
        for (i, key) in ["G1", "G2", "G3", "G4", "G5", "G6", "Center"]
            .iter()
            .enumerate()
        {
            write!(f, " {key}={}/{}", self.down[i], self.up[i])?;
        }
        writeln!(
            f,
            "\nLeft dial: CW={} CCW={}",
            self.clockwise, self.counterclockwise
        )?;
        writeln!(
            f,
            "Left phase: vendor volume up={} down={}",
            self.left_phase_volume[0], self.left_phase_volume[1]
        )?;
        writeln!(
            f,
            "Roller phase: dial steps={} | vendor volume up={} down={}",
            self.roller_dial_steps, self.roller_phase_volume[0], self.roller_phase_volume[1]
        )?;
        write!(
            f,
            "Bitmap={} held-at-start={} malformed={} unexpected={} sequence={}",
            self.bitmap_seen,
            self.held_at_start,
            self.malformed,
            self.unexpected(),
            if self.matches_sequence() {
                "MATCH"
            } else {
                "CHECK"
            }
        )
    }
}

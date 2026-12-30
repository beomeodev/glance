//! 1B04 observations. Keep only selected button edges. No input dispatch,
//! mapping changes, raw reports, pointer deltas or unrecognized CIDs.
use std::fmt;

const BUTTONS: [u16; 3] = [0x0053, 0x0056, 0x00c3];

#[derive(Debug, Clone, Copy)]
enum Stop {
    InvalidTarget,
    Malformed,
    WrongSlot,
    UnexpectedReport,
    UnexpectedButton,
    Overlap,
    OutOfOrder,
}

#[derive(Debug)]
pub(crate) struct Capture {
    slot: u8,
    index: u8,
    held: Option<usize>,
    edges: [[u8; 2]; 3],
    clicks: &'static [usize],
    progress: usize,
    stop: Option<Stop>,
}

impl Capture {
    /// Start after flushing the receiver queues, with all buttons released.
    /// Notifications can begin with a press and omit an initial empty list.
    pub(crate) fn new(slot: u8, index: u8) -> Self {
        let valid = (1..=6).contains(&slot) && (1..0x80).contains(&index);
        Self {
            slot,
            index,
            held: None,
            edges: [[0; 2]; 3],
            clicks: &[0, 1, 2],
            progress: 0,
            stop: (!valid).then_some(Stop::InvalidTarget),
        }
    }

    pub(crate) fn for_actions(slot: u8, index: u8) -> Self {
        Self {
            clicks: &[0, 1, 2, 2],
            ..Self::new(slot, index)
        }
    }

    pub(crate) fn for_repeat(slot: u8, index: u8) -> Self {
        Self {
            clicks: &[0, 1],
            ..Self::new(slot, index)
        }
    }

    pub(crate) fn held(&self) -> bool {
        self.held.is_some()
    }

    /// False means stop. A rejected report invalidates the entire trial.
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> bool {
        if self.stop.is_none() {
            self.stop = self.observe(bytes).err();
        }
        self.stop.is_none()
    }

    fn observe(&mut self, bytes: &[u8]) -> Result<(), Stop> {
        if !matches!(
            (bytes.first(), bytes.len()),
            (Some(0x11), 20) | (Some(0x10), 7)
        ) {
            return Err(Stop::Malformed);
        }
        if bytes[1] != self.slot {
            return Err(Stop::WrongSlot);
        }
        if bytes[2] != self.index {
            return Ok(()); // e.g. a battery notification
        }
        if bytes[0] != 0x11 {
            return Err(Stop::Malformed);
        }
        match bytes[3] {
            0 => {}
            0x10 | 0x20 => return Ok(()), // ignore movement and analytics
            _ => return Err(Stop::UnexpectedReport), // including stale GET replies
        }

        // Four big-endian CIDs describe the current pressed set. This trial
        // requires one button at a time, so only the first may be nonzero.
        // This also rejects duplicates and nonzero entries after a gap.
        if bytes[6..12] != [0; 6] {
            return Err(Stop::Overlap);
        }
        let cid = u16::from_be_bytes([bytes[4], bytes[5]]);
        let current = if cid == 0 {
            None
        } else {
            Some(
                BUTTONS
                    .iter()
                    .position(|&v| v == cid)
                    .ok_or(Stop::UnexpectedButton)?,
            )
        };
        let (button, edge) = match (self.held, current) {
            (old, new) if old == new => return Ok(()),
            (None, Some(button)) => (button, 0),
            (Some(button), None) => (button, 1),
            _ => return Err(Stop::Overlap),
        };
        self.held = current;
        // At most eight accepted transitions plus one mismatch before stopping.
        self.edges[button][edge] += 1;
        if self.clicks.get(self.completed()) != Some(&button) || self.progress % 2 != edge {
            return Err(Stop::OutOfOrder);
        }
        self.progress += 1;
        Ok(())
    }

    pub(crate) fn completed(&self) -> usize {
        self.progress / 2
    }

    pub(crate) fn passed(&self) -> bool {
        self.stop.is_none() && self.progress == self.clicks.len() * 2 && self.held.is_none()
    }
}

impl fmt::Display for Capture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Down/up:")?;
        for (i, name) in ["Back", "Forward", "Thumb"].iter().enumerate() {
            let [down, up] = self.edges[i];
            write!(f, " {name}({:04X})={down}/{up}", BUTTONS[i])?;
        }
        if let Some(reason) = self.stop {
            write!(f, " | sequence=CHECK stopped={reason:?}")
        } else if self.passed() {
            write!(f, " | sequence=MATCH")
        } else {
            write!(f, " | sequence=CHECK held={}", self.held.is_some())
        }
    }
}

#[cfg(test)]
mod tests;

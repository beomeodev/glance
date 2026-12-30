//! Shared scripted K100 transport for timed lighting tests.
use super::*;
use crate::mode::Transport;
use crate::properties::Clearance;
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
pub(crate) struct Window {
    pub(crate) clock: Rc<Cell<u64>>,
    pub(crate) cancel: Option<u64>,
}

impl HoldGuide for Window {
    fn begin(&self) -> bool {
        true
    }
    fn cancelled(&self) -> bool {
        self.cancel.is_some_and(|t| self.clock.get() >= t)
    }
}

#[derive(Default)]
pub(crate) struct Device {
    pub(crate) guide: Window,
    pub(crate) software: bool,
    pub(crate) frames: Vec<[u8; REPORT_LEN]>,
    pub(crate) writes: Vec<(u64, u8, u8)>,
    pub(crate) fail: Option<usize>,
    pub(crate) stalled: bool,
    pub(crate) reverted: bool,
}

impl Display for Device {
    fn wait_ms(&mut self, ms: u64) {
        assert!((1..=250).contains(&ms));
        let delta = if self.stalled { 6500 } else { ms };
        self.guide.clock.set(self.now_ms() + delta);
    }
}

impl Transport for Device {
    type Error = ();
    fn now_ms(&self) -> u64 {
        self.guide.clock.get()
    }
    fn clearance(&self) -> Clearance {
        Clearance::Clear
    }
    fn exchange_until(
        &mut self,
        p: &[u8; REPORT_LEN],
        deadline: u64,
    ) -> Result<[u8; REPORT_LEN], ()> {
        assert!(deadline > self.now_ms());
        self.writes.push((self.now_ms(), p[2], p[5]));
        if self.fail == Some(self.writes.len()) {
            return Err(());
        }
        if p[2] == 6 {
            self.frames.push(*p);
        }
        let word: u32 = match (p[2], p[3]) {
            (2, 0x12) => 0x1b7c,
            (2, 3) => {
                if self.reverted && self.now_ms() >= WINDOW_MS {
                    self.software = false;
                }
                1 + u32::from(self.software)
            }
            (1, 3) => {
                self.software = p[5] == 2;
                0
            }
            (13, 0) | (5, 1) | (6, 0) if self.software => 0,
            _ => panic!("unplanned command"),
        };
        let mut reply = [0; REPORT_LEN];
        reply[2] = p[2];
        reply[4..8].copy_from_slice(&word.to_le_bytes());
        Ok(reply)
    }
}

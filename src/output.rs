//! A single owner schedules at most one write at a time. Recompute from the
//! latest state on completion instead of queuing intermediate frames.
use crate::lights::Frame;

#[derive(Debug)]
pub struct Write {
    generation: u64,
    frame: Frame,
}

impl Write {
    pub fn frame(&self) -> &Frame {
        &self.frame
    }
}

#[derive(Default)]
pub struct Output {
    generation: u64,
    active: bool,
    busy: bool,
    last_success: Option<Frame>,
}

impl Output {
    /// Detach, reconnect, resume or control transfer. Old completions are stale.
    pub fn reset(&mut self, active: bool) {
        self.generation += 1;
        self.active = active;
        self.busy = false;
        self.last_success = None;
    }

    pub fn begin(&mut self, frame: Frame) -> Option<Write> {
        if !self.active || self.busy || self.last_success == Some(frame) {
            return None;
        }
        self.busy = true;
        Some(Write {
            generation: self.generation,
            frame,
        })
    }

    /// Consume the write exactly once. Retry failures only on a later event or backoff.
    pub fn finish(&mut self, write: Write, success: bool) {
        if write.generation == self.generation {
            self.busy = false;
            if success {
                self.last_success = Some(write.frame);
            }
        }
    }
}

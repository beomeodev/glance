//! Test doubles. No sleep, HID, network, shell or OS input.
use crate::{input::Action, lights::Frame, output::Output};

#[derive(Default)]
pub struct Clock(u64);

impl Clock {
    pub fn now(&self) -> u64 {
        self.0
    }
    pub fn advance(&mut self, ms: u64) {
        self.0 = self.0.checked_add(ms).expect("mock clock overflow");
    }
}

#[derive(Default)]
pub struct Recorder {
    pub attempts: Vec<(Frame, bool)>,
    pub actions: Vec<Action>,
    pub fail_next: bool,
}

impl Recorder {
    pub fn submit(&mut self, output: &mut Output, frame: Frame) {
        if let Some(write) = output.begin(frame) {
            let success = !std::mem::take(&mut self.fail_next);
            self.attempts.push((*write.frame(), success));
            output.finish(write, success);
        }
    }
}

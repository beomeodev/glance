//! Wait for the local browser fixture before taking any K100 handle.
use super::{
    browser_page::{Kind, Page},
    console,
    query::ProbeError,
    scroll_target::FocusTarget,
};
use crate::{
    focus_trial::{Observer, Reading},
    light_trial::HoldGuide,
};
use std::time::{Duration, Instant};

pub(super) struct Guide {
    page: Page,
    target: FocusTarget,
    start: Instant,
}

impl Guide {
    pub(super) fn open() -> Result<Self, ProbeError> {
        let page = Page::open(Kind::Focus).map_err(ProbeError::Page)?;
        let waiting = Instant::now();
        while waiting.elapsed() < Duration::from_secs(60) && page.ready() && !console::interrupted()
        {
            if let Some(target) = FocusTarget::bind(page.tag()).map_err(ProbeError::Browser)? {
                return Ok(Self {
                    page,
                    target,
                    start: Instant::now(),
                });
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        Err(ProbeError::Cancelled)
    }

    fn active(&self) -> bool {
        !console::interrupted() && self.page.ready()
    }
}

impl HoldGuide for Guide {
    fn begin(&self) -> bool {
        self.elapsed_ms() < 6000 && self.phase() == Some(0)
    }

    fn cancelled(&self) -> bool {
        !self.begin()
    }
}

impl Observer for Guide {
    fn elapsed_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn phase(&self) -> Option<u8> {
        if !self.active() {
            return None;
        }
        self.target.phase(self.page.tag())
    }

    fn read(&self) -> Option<(u8, Reading)> {
        if !self.active() {
            return None;
        }
        let observation = self.target.read(self.page.tag())?;
        self.active().then_some(observation)
    }
}

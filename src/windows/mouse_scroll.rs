//! One local test document, one identified foreground browser tab, two
//! possible horizontal wheel dispatches. No network server or browser hooks.
use super::browser_page::{Kind, Page};
use super::{
    bolt_probe::{BoltError, check_controller},
    console, events,
    scroll_target::Target,
};
use crate::mx_scroll::{SECONDS, Trial};
use std::{
    os::windows::io::OwnedHandle,
    time::{Duration, Instant},
};

pub(super) fn run(handle: &OwnedHandle, trial: &mut Trial) -> Result<(), BoltError> {
    check_controller()?;
    if console::interrupted() {
        return Err(BoltError::Cancelled);
    }
    let start = Instant::now();
    let page = Page::open(Kind::Scroll).map_err(BoltError::Page)?;
    let mut target = Target::new(page.tag());
    let mut failure = None;
    let result = events::watch_scheduled::<20>(
        handle,
        start,
        Duration::from_secs(SECONDS),
        |_| false,
        |packet, current| {
            let arrived = Instant::now();
            let mut step = || -> Result<bool, BoltError> {
                if !page.ready() {
                    return Err(BoltError::ScrollSession);
                }
                let mask = target.poll().map_err(BoltError::ScrollTarget)?;
                let elapsed = start.elapsed().as_millis() as u64;
                trial.advance(elapsed, packet, mask, current(), |delta| {
                    check_controller()?;
                    let fresh = || {
                        page.ready() && arrived.elapsed() < Duration::from_millis(100) && current()
                    };
                    target.send(delta, &fresh).map_err(BoltError::ScrollTarget)
                })
            };
            match step() {
                Ok(true) => Some(Instant::now() + Duration::from_millis(40)),
                Ok(false) => None,
                Err(e) => {
                    failure = Some(e);
                    None
                }
            }
        },
    );
    if let Some(e) = failure {
        return Err(e);
    }
    result.map_err(BoltError::Capture)?;
    trial.timeout();
    check_controller()
}

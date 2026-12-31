//! Dispatch only while our native guide is still active. No global hook,
//! no window titles, no shell commands. Shortcuts require separate consent.
use super::{conflict, events, key_apps, key_guide::Guide};
use crate::{
    config::NormalAction,
    events::REPORT_LEN,
    key_trial::{AppResult, End, Kind, SECONDS, Summary, Target, Trial, WHEEL_TAG},
    properties::Clearance,
    shortcuts::{self, Outcome, Shortcut},
};
use std::{
    cell::Cell,
    os::windows::io::OwnedHandle,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::{PtInRect, ScreenToClient},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

struct Guard<'a> {
    guide: &'a Guide,
    kind: Kind,
    apps: Option<&'a key_apps::Apps>,
    epoch: u64,
    arrived: Instant,
    current: &'a dyn Fn() -> bool,
    conflict: Cell<bool>,
}

impl Guard<'_> {
    fn permits(&self) -> bool {
        self.guide.poll()
            && !self.guide.finished()
            && self.guide.active()
            && self.guide.epoch() == self.epoch
            && self.arrived.elapsed() < Duration::from_millis(160)
            && (self.current)()
    }
    fn check(&self) -> bool {
        if conflict::scan() != Clearance::Clear {
            self.conflict.set(true);
            return false;
        }
        self.permits()
    }
    fn focused(&self) -> bool {
        let hwnd = self.guide.hwnd();
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: reject a foreground switch, menu, modal loop or capture.
        unsafe {
            GetGUIThreadInfo(0, &mut gui) != 0
                && gui.hwndActive == hwnd
                && gui.hwndFocus == hwnd
                && gui.hwndCapture.is_null()
                && gui.flags
                    & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)
                    == 0
                && GetForegroundWindow() == hwnd
        }
    }
    fn pointer(&self) -> bool {
        let hwnd = self.guide.hwnd();
        let mut pt = POINT::default();
        let mut area = RECT::default();
        // SAFETY: check the guide client area. Do not retain coordinates.
        unsafe {
            [
                VK_CONTROL,
                VK_SHIFT,
                VK_MENU,
                VK_LWIN,
                VK_RWIN,
                VK_ESCAPE,
                VK_LBUTTON,
                VK_RBUTTON,
                VK_MBUTTON,
                VK_XBUTTON1,
                VK_XBUTTON2,
            ]
            .into_iter()
            .all(|key| GetAsyncKeyState(key.into()) >= 0)
                && GetCursorPos(&mut pt) != 0
                && WindowFromPoint(pt) == hwnd
                && ScreenToClient(hwnd, &mut pt) != 0
                && GetClientRect(hwnd, &mut area) != 0
                && PtInRect(&area, pt) != 0
                && self.focused()
        }
    }
}
impl Target for Guard<'_> {
    fn guide_clicks(&self) -> u64 {
        self.guide.clicks()
    }
    fn shortcut(&self, action: Shortcut) -> Outcome {
        if self.kind != Kind::Shortcuts || !self.check() {
            return Outcome::Cancelled;
        }
        shortcuts::send(action, || {
            self.permits() && self.focused() && (self.current)()
        })
    }

    fn activate(&self, app: NormalAction) -> AppResult {
        if !matches!(self.kind, Kind::Apps | Kind::Keys) || !self.check() {
            return AppResult::Cancelled;
        }
        key_apps::activate(app, self.apps, || self.permits())
    }

    fn wheel(&self, delta: i32) -> Result<bool, ()> {
        if self.kind != Kind::Keys || !matches!(delta, -120 | 120) {
            return Err(());
        }
        if !self.pointer() || !self.check() || !self.pointer() || !(self.current)() {
            return Ok(false);
        }
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    mouseData: delta as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    dwExtraInfo: WHEEL_TAG as usize,
                    ..Default::default()
                },
            },
        };
        // SAFETY: one signed vertical wheel input, tagged for the guide.
        // No retry on failure. Windows cannot bind SendInput atomically to
        // the checked window, so require guide receipt before reporting success.
        (unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) } == 1)
            .then_some(true)
            .ok_or(())
    }
}

pub(super) fn capture(
    handle: &OwnedHandle,
    guide: &Guide,
    trial: &mut Trial,
    apps: Option<&key_apps::Apps>,
    mut observer: Option<&mut key_apps::ForegroundObserver>,
) -> Result<Summary, events::Error> {
    let mut completed = None;
    let mut listening = false;
    let result = events::watch_scheduled::<REPORT_LEN>(
        handle,
        Instant::now(),
        Duration::from_secs(SECONDS),
        |_| false,
        |packet, current| {
            let arrived = Instant::now();
            if !guide.poll() {
                trial.report.end = End::Cancelled;
                return None;
            }
            if guide.finished() {
                trial.report.end = End::Enter;
                return None;
            }
            // The initial callback precedes the flush and the first read.
            // Do not ask for Shift until a read really is outstanding.
            listening |= packet.is_some() || current();
            if !listening {
                return Some(Instant::now() + Duration::from_millis(48));
            }
            let result = if let Some(observer) = observer.as_deref_mut() {
                // No Guard or other action adapter is constructed here.
                // Recheck foreground ownership at every HID edge. Reject
                // stale observations rather than borrowing a later focus.
                let observed = observer.observe(guide.hwnd(), guide.epoch(), packet.is_some());
                if !guide.poll() {
                    trial.report.end = End::Cancelled;
                    return None;
                }
                let focus = if packet.is_some() {
                    let checked = observer.observe(guide.hwnd(), guide.epoch(), false);
                    if checked == observed
                        && current()
                        && arrived.elapsed() < Duration::from_millis(160)
                    {
                        checked
                    } else {
                        crate::input::Foreground::Unknown
                    }
                } else {
                    observed
                };
                trial.terminal_sample(packet.map(|p| p.as_slice()), focus, observer.notices())
            } else {
                if let Some((index, outcome)) = apps.and_then(key_apps::Apps::poll) {
                    trial.settle(index, outcome);
                }
                let guard = Guard {
                    kind: trial.kind(),
                    apps,
                    guide,
                    epoch: guide.epoch(),
                    arrived,
                    current,
                    conflict: Cell::new(false),
                };
                let active = guide.active().then_some(guard.epoch);
                let result =
                    trial.sample(packet.map(|p| p.as_slice()), active, guide.wheel(), &guard);
                if guard.conflict.get() {
                    trial.report.end = End::Controller;
                    return None;
                }
                // App activation or a new wheel event may already have changed
                // the guide. Pump before showing completion or accepting Enter.
                if !guide.poll() {
                    trial.report.end = End::Cancelled;
                    return None;
                }
                let next = guide.active().then_some(guide.epoch());
                if packet.is_some() && result.is_ok() {
                    trial.sample(None, next, guide.wheel(), &guard)
                } else {
                    result
                }
            };
            let view = match result {
                Ok(view) => view,
                Err(end) => {
                    trial.report.end = end;
                    return None;
                }
            };
            guide.show(view);
            if view.done && guide.active() {
                if completed.get_or_insert_with(Instant::now).elapsed()
                    >= Duration::from_millis(1200)
                {
                    trial.report.end = End::Complete;
                    return None;
                }
            } else {
                completed = None;
            }
            Some(Instant::now() + Duration::from_millis(48))
        },
    );
    if let Some(apps) = apps {
        apps.cancel();
        trial.report.scans = apps.scans();
        trial.report.crown_link = apps.crown_problem();
    }
    result?;
    Ok(std::mem::take(&mut trial.report))
}

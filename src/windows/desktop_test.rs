//! A consenting round trip using only Explorer and our own ordinary window.
//! No receiver, keyboard command handle, audio endpoint or input injection.
use super::{
    confirm, console,
    desktop::{self, Desktop},
    mouse_guide::MouseGuide,
    tray,
};
use crate::desktop_trial::{self, Host, Scene};
use std::{
    ptr::null_mut,
    sync::mpsc,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
    },
    WindowsAndMessaging::{
        DispatchMessageW, GetForegroundWindow, IsIconic, IsWindowVisible, MSG, PM_REMOVE,
        PeekMessageW, WM_QUIT,
    },
};

struct Trial {
    guide: MouseGuide,
    shell: Desktop,
    start: Instant,
    end: Instant,
}

impl Trial {
    fn scene(&self) -> Option<Scene> {
        if Instant::now() >= self.end
            || console::interrupted()
            || !self.shell.same_shell()
            || !desktop::keys_up()
        {
            return None;
        }
        // SAFETY: query only button-down flags and borrowed window handles.
        unsafe {
            if [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
                .into_iter()
                .any(|key| GetAsyncKeyState(key.into()) < 0)
            {
                return None;
            }
            let current = GetForegroundWindow();
            let guide = self.guide.hwnd();
            let minimized = IsIconic(guide) != 0;
            let scene = if !minimized && current == guide && IsWindowVisible(guide) != 0 {
                Scene::Guide
            } else if minimized && desktop::desktop_foreground() == Some(current) {
                Scene::Desktop(current as usize)
            } else {
                Scene::Other
            };
            Some(if GetForegroundWindow() == current {
                scene
            } else {
                Scene::Other
            })
        }
    }
}

impl Host for Trial {
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn observe(&mut self) -> Option<Scene> {
        if !self.guide.pump() {
            return None;
        }
        // SAFETY: the STA also owns COM's hidden message window. Service its queue
        // without reading any other process's input or blocking cancellation.
        unsafe {
            let mut msg = MSG::default();
            for _ in 0..32 {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if msg.message == WM_QUIT {
                    return None;
                }
                DispatchMessageW(&msg);
            }
        }
        self.guide.pump().then_some(())?;
        self.scene()
    }

    fn wait(&mut self) {
        std::thread::sleep(Duration::from_millis(25));
    }

    fn toggle(&mut self, from: Scene) -> Option<i32> {
        if self.observe()? != from {
            return None;
        }
        let expected = match from {
            Scene::Guide if self.guide.arm_desktop() => self.guide.hwnd(),
            Scene::Desktop(token) => token as _,
            _ => return None,
        };
        match self.shell.toggle_guide(expected) {
            Ok(()) => Some(0),
            Err(desktop::Error::Toggle(hr)) => Some(hr),
            Err(_) => None,
        }
    }
}

fn check(end: Instant) -> Result<desktop_trial::Report, String> {
    let shell = Desktop::open().map_err(|e| format!("{e:?}"))?;
    if console::interrupted() || Instant::now() >= end {
        return Err("Cancelled before guide".into());
    }
    let guide = MouseGuide::open_desktop().map_err(|e| format!("Guide({e})"))?;
    Ok(desktop_trial::run(&mut Trial {
        guide,
        shell,
        start: Instant::now(),
        end,
    }))
}

pub fn run() -> Result<bool, String> {
    let _instance = tray::single_instance().map_err(|e| format!("Instance({e})"))?;
    if !confirm::confirm_desktop() {
        return Err("Cancelled".into());
    }
    let _guard = console::Guard::install().map_err(|e| format!("Console({e})"))?;
    // A hung Explorer proxy must not keep the launcher waiting indefinitely.
    // COM and the guide stay on their own thread through final Release.
    let end = Instant::now() + Duration::from_secs(12);
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(check(end));
        })
        .map_err(|_| "Worker unavailable")?;
    let report = rx
        .recv_timeout(end.saturating_duration_since(Instant::now()) + Duration::from_secs(1))
        .map_err(|_| "Worker did not finish. Check the taskbar for minimized windows.")??;
    let win = desktop::win_down_detected();
    println!("{report}");
    println!("Win key down detected at exit={win}");
    if !report.passed() {
        println!("No retry. If a window is still minimized, restore it from the taskbar.");
    }
    Ok(report.passed() && !win)
}

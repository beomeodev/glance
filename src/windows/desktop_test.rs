//! A consenting round trip via Explorer's taskbar. No device session.
//! The guide thread never makes UI Automation calls.
use super::{
    confirm, console,
    desktop::{self, Taskbar},
    focus_guide::last_input,
    mouse_guide::MouseGuide,
    tray, tray_access,
};
use crate::desktop_trial::{self, Attempt, Host, Scene};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, S_OK},
    Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1,
            VK_XBUTTON2,
        },
        WindowsAndMessaging::{
            GA_ROOT, GetAncestor, GetClassNameW, GetForegroundWindow, IsIconic, IsWindowVisible,
        },
    },
};

fn open_window(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: query the borrowed top-level HWND. DWMWA_CLOAKED writes a DWORD.
    unsafe {
        !hwnd.is_null()
            && GetAncestor(hwnd, GA_ROOT) == hwnd
            && IsWindowVisible(hwnd) != 0
            && IsIconic(hwnd) == 0
            && DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            ) == S_OK
            && cloaked == 0
    }
}

fn restored(guide: HWND, current: HWND, taskbar: Taskbar) -> Scene {
    if !open_window(guide) {
        return Scene::Other;
    }
    if current == guide {
        return Scene::Guide;
    }
    let Some(pid) = desktop::owner(current) else {
        return Scene::Other;
    };
    if current as usize == taskbar.shell
        || current as usize == taskbar.window
        || !open_window(current)
    {
        return Scene::Other;
    }
    // A File Explorer folder can share Explorer's PID with the desktop.
    // Inspect only the window class, never its title or the folder name.
    let mut class = [0u16; 256];
    // SAFETY: the output buffer lives through the call. Length is in UTF-16 units.
    let len = unsafe { GetClassNameW(current, class.as_mut_ptr(), class.len() as i32) };
    if len <= 0 {
        return Scene::Other;
    }
    let matches = |name: &str| {
        class[..len as usize]
            .iter()
            .copied()
            .eq(name.encode_utf16())
    };
    if [
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
    ]
    .into_iter()
    .any(matches)
        || (pid == taskbar.pid && !matches("CabinetWClass") && !matches("ExploreWClass"))
    {
        return Scene::Other;
    }
    Scene::GuideBehind {
        window: current as usize,
        pid,
    }
}

#[derive(Clone, Copy)]
struct Guard {
    taskbar: Taskbar,
    guide: usize,
    end: Instant,
    input: Option<u32>,
}

impl Guard {
    fn scene(self, returning: bool) -> Option<Scene> {
        if Instant::now() >= self.end
            || console::interrupted()
            || Taskbar::capture() != Some(self.taskbar)
            || !desktop::keys_up()
            || self.input.is_some() && last_input() != self.input
        {
            return None;
        }
        // SAFETY: query only button-down flags and borrowed window handles.
        unsafe {
            if [
                VK_ESCAPE,
                VK_LBUTTON,
                VK_RBUTTON,
                VK_MBUTTON,
                VK_XBUTTON1,
                VK_XBUTTON2,
            ]
            .into_iter()
            .any(|key| GetAsyncKeyState(key.into()) < 0)
            {
                return None;
            }
            let current = GetForegroundWindow();
            let guide = self.guide as HWND;
            let minimized = IsIconic(guide) != 0;
            let scene = if returning && !minimized {
                restored(guide, current, self.taskbar)
            } else if !minimized && current == guide && IsWindowVisible(guide) != 0 {
                Scene::Guide
            } else if minimized && desktop::desktop_foreground() == Some(current) {
                Scene::Desktop(current as usize)
            } else if minimized {
                Scene::Minimized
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

struct Trial {
    guide: MouseGuide,
    guard: Guard,
    cancelled: Arc<AtomicBool>,
    returning: bool,
    start: Instant,
}

impl Host for Trial {
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn observe(&mut self) -> Option<Scene> {
        if self.cancelled.load(Ordering::Acquire) || !self.guide.pump() {
            return None;
        }
        self.guard.scene(self.returning)
    }

    fn wait(&mut self) {
        std::thread::sleep(Duration::from_millis(25));
    }

    fn toggle(&mut self, from: Scene) -> Attempt {
        if from == Scene::Guide {
            // Keep this same sample through the return. Even a brief input
            // during a slow provider call should inhibit automatic restore.
            self.guard.input = Some(last_input().ok_or("InputClock")?);
        }
        if self.observe() != Some(from) || (from == Scene::Guide && !self.guide.arm_desktop()) {
            return Err("Cancelled");
        }
        let guard = self.guard;
        let taskbar = guard.taskbar;
        let stop = self.cancelled.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        // Resolve the unique control afresh for each action in a windowless MTA.
        // Keep pumping the guide, including during a synchronous minimize.
        std::thread::Builder::new()
            .spawn(move || {
                let result =
                    tray_access::invoke_desktop(taskbar.window as HWND, taskbar.pid, || {
                        guard.scene(false) == Some(from) && !stop.load(Ordering::Acquire)
                    });
                let _ = tx.send(result);
            })
            .map_err(|_| "Worker")?;
        loop {
            // Latch a consumed quit or Esc across the in-flight request.
            if !self.guide.pump() {
                self.cancelled.store(true, Ordering::Release);
            }
            if Instant::now() >= guard.end {
                self.cancelled.store(true, Ordering::Release);
                return Err("Timeout");
            }
            match rx.recv_timeout(Duration::from_millis(15)) {
                Ok(result) => {
                    self.returning = matches!(from, Scene::Desktop(_));
                    return result;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("Worker"),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

fn check(end: Instant) -> Result<desktop_trial::Report, String> {
    let taskbar = Taskbar::capture().ok_or("ExplorerTaskbar")?;
    if console::interrupted() || Instant::now() >= end {
        return Err("Cancelled before guide".into());
    }
    let guide = MouseGuide::open_desktop().map_err(|e| format!("Guide({e})"))?;
    let guard = Guard {
        taskbar,
        guide: guide.hwnd() as usize,
        end,
        input: None,
    };
    Ok(desktop_trial::run(&mut Trial {
        guide,
        guard,
        cancelled: Arc::new(AtomicBool::new(false)),
        returning: false,
        start: Instant::now(),
    }))
}

pub fn run() -> Result<bool, String> {
    let _instance = tray::single_instance().map_err(|e| format!("Instance({e})"))?;
    if !confirm::confirm_desktop() {
        return Err("Cancelled".into());
    }
    let _guard = console::Guard::install().map_err(|e| format!("Console({e})"))?;
    // A hung Explorer proxy must not keep the launcher waiting indefinitely.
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
    if !report.passed() || win {
        println!("No retry. If a window is still minimized, restore it from the taskbar.");
    }
    Ok(report.passed() && !win)
}

//! One click, one foreground check, one UIA observation. The worker has no
//! keyboard, clipboard or shell capability. Nothing is sampled between clicks.
use super::{
    confirm,
    key_apps::ForegroundObserver,
    pane_guide::{Event, Guide},
    tray_access::PaneProbe,
};
use crate::pane_trial::{End, Report, Sample, Trial};
use std::{
    sync::mpsc::{TryRecvError, sync_channel},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{ERROR_CANCELLED, ERROR_NOT_READY, HWND, LPARAM},
    UI::WindowsAndMessaging::{
        EnumChildWindows, GetForegroundWindow, GetWindowThreadProcessId, IsChild,
    },
};

fn owned(hwnd: HWND, pid: u32) -> bool {
    let mut actual = 0;
    // SAFETY: borrowed HWND and writable process ID. Stale handles fail.
    !hwnd.is_null()
        && pid != 0
        && unsafe { GetWindowThreadProcessId(hwnd, &mut actual) } != 0
        && actual == pid
}

pub(super) fn child_valid(root: HWND, pid: u32, child: HWND) -> bool {
    // SAFETY: only observe descendants of the live foreground window.
    child != root
        && owned(root, pid)
        && owned(child, pid)
        && unsafe { GetForegroundWindow() == root && IsChild(root, child) != 0 }
}

/// Never enumerate the desktop. The verified input child gets the first
/// attempt. A full buffer is a refusal, never a truncated list of candidates.
pub(super) fn children(root: HWND, pid: u32, focus: HWND) -> Result<Vec<HWND>, &'static str> {
    struct Query {
        root: HWND,
        pid: u32,
        list: Vec<HWND>,
        overflow: bool,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        // SAFETY: synchronous callback with the live Query from below.
        let q = unsafe { &mut *(param as *mut Query) };
        if child_valid(q.root, q.pid, hwnd) && !q.list.contains(&hwnd) {
            if q.list.len() >= 8 {
                q.overflow = true;
                return 0;
            }
            q.list.push(hwnd);
        }
        1
    }
    // SAFETY: reject NULL explicitly. NULL would enumerate all top-level windows.
    if !owned(root, pid) || unsafe { GetForegroundWindow() } != root {
        return Err("Foreground");
    }
    let mut q = Query {
        root,
        pid,
        list: Vec::with_capacity(8),
        overflow: false,
    };
    if focus != root {
        if !child_valid(root, pid, focus) {
            return Err("FocusChild");
        }
        q.list.push(focus);
    }
    // SAFETY: q does not move during this synchronous enumeration. The API
    // does not give a meaningful return value, so recheck the snapshot.
    unsafe { EnumChildWindows(root, Some(visit), (&raw mut q) as LPARAM) };
    if q.overflow {
        return Err("ChildLimit");
    }
    if !owned(root, pid)
        || unsafe { GetForegroundWindow() } != root
        || q.list.iter().any(|&child| !child_valid(root, pid, child))
    {
        return Err("ChildChanged");
    }
    Ok(q.list)
}

pub fn run_pane_test() -> Result<Report, u32> {
    if !confirm::confirm_pane() {
        return Err(ERROR_CANCELLED);
    }
    let mut observer = ForegroundObserver::start()?;
    let mut guide = Guide::open()?;
    let (send, jobs) = sync_channel::<(usize, u32, usize)>(1);
    let (return_sample, samples) = sync_channel(1);
    // UIA calls can block on another process. Keep the guide responsive,
    // never move an apartment-bound interface, and allow at most one job.
    std::thread::Builder::new()
        .spawn(move || {
            let Some(mut probe) = PaneProbe::new() else {
                return;
            };
            while let Ok((root, pid, child)) = jobs.recv() {
                let focus = probe.sample(root as _, pid);
                let (tabs, scan) = if focus.is_ok() {
                    probe.tabs(root as _, pid, child as _)
                } else {
                    (Err("NoFocus"), Default::default())
                };
                let sample = Sample { focus, tabs, scan };
                if return_sample.send(sample).is_err() {
                    break;
                }
            }
        })
        .map_err(|_| ERROR_NOT_READY)?;

    let mut trial = Trial::default();
    let start = Instant::now();
    let now = || start.elapsed().as_millis() as u64;
    while trial.report.end == End::Incomplete {
        // Sleep until a message or the deadline when no measurement is in flight.
        let left = 90_000u64.saturating_sub(now());
        let event = guide.wait(if trial.busy() { left.min(40) } else { left } as u32);
        if event == Event::Cancel {
            trial.report.end = End::Cancel;
            break;
        }
        trial.check_time(now());
        if trial.report.end != End::Incomplete {
            break;
        }
        if trial.busy() {
            match samples.try_recv() {
                Ok(sample) => {
                    trial.finish(observer.terminal_target(), now(), sample);
                    if trial.report.end == End::Incomplete {
                        guide.show(trial.report.step, false, false);
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => trial.report.end = End::ProbeStopped,
            }
        } else if event == Event::Sample {
            let job = trial.begin(observer.terminal_target(), now());
            guide.show(trial.report.step, job.is_some(), job.is_none());
            if let Some(job) = job
                && send.try_send(job).is_err()
            {
                trial.report.end = End::ProbeStopped;
            }
        }
    }
    Ok(trial.report)
}

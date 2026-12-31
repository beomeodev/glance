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
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, ERROR_NOT_READY};

pub fn run_pane_test() -> Result<Report, u32> {
    if !confirm::confirm_pane() {
        return Err(ERROR_CANCELLED);
    }
    let mut observer = ForegroundObserver::start()?;
    let mut guide = Guide::open()?;
    let (send, jobs) = sync_channel::<(usize, u32)>(1);
    let (return_sample, samples) = sync_channel(1);
    // UIA calls can block on another process. Keep the guide responsive,
    // never move an apartment-bound interface, and allow at most one job.
    std::thread::Builder::new()
        .spawn(move || {
            let Some(mut probe) = PaneProbe::new() else {
                return;
            };
            while let Ok((root, pid)) = jobs.recv() {
                let sample = Sample {
                    focus: probe.sample(root as _, pid),
                    tabs: probe.tabs(root as _, pid),
                };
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

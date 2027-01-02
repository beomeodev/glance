//! Bounded, consented single-instance exercise. A helper can only request
//! this owner's read-only settings window. It cannot start another trial.
use super::{
    confirm, console,
    instance_gate::{self, Entry, Kind},
    report_write_attempts, settings_window,
    tray::{Event, Tray},
};
use crate::instance_trial::{Exchange, REQUEST_LIMIT, Status};
use std::{
    cell::RefCell,
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, ERROR_CANCELLED, ERROR_GEN_FAILURE, ERROR_TIMEOUT},
    System::Threading::{CREATE_NO_WINDOW, WaitForSingleObject},
};

/// No owner fallback, even if the original process exited before startup.
pub fn instance_request() -> bool {
    matches!(instance_gate::enter(Kind::Trial), Ok(Entry::Forwarded))
        && report_write_attempts() == 0
}

fn code(error: std::io::Error) -> u32 {
    error.raw_os_error().map_or(ERROR_GEN_FAILURE, |c| c as u32)
}

struct Helper {
    child: Child,
    exchange: Exchange,
}

impl Helper {
    fn start(tray: &Tray) -> Result<Self, u32> {
        if console::interrupted() || tray.interrupted() {
            return Err(ERROR_CANCELLED);
        }
        if tray.show_requested()? {
            return Err(ERROR_ALREADY_EXISTS);
        }
        let exchange = Exchange::new(Instant::now());
        let child = Command::new(std::env::current_exe().map_err(code)?)
            .arg("instance-request")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(code)?;
        Ok(Self { child, exchange })
    }

    fn poll(&mut self, tray: &Tray, wait: Duration) -> Result<bool, u32> {
        let received = match tray.wait(wait)? {
            Event::Settings => true,
            Event::Timeout => false,
            _ => return Err(ERROR_CANCELLED),
        };
        let exit = self
            .child
            .try_wait()
            .map_err(code)?
            .map(|status| status.success());
        match self.exchange.update(
            Instant::now(),
            console::interrupted() || tray.interrupted(),
            received,
            exit,
        ) {
            Status::Pending => Ok(false),
            Status::Received => Ok(true),
            Status::Failed => Err(ERROR_GEN_FAILURE),
            Status::Interrupted => Err(ERROR_CANCELLED),
            Status::Expired => Err(ERROR_TIMEOUT),
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        // On abort only, retire our own disposable helper before closing the
        // event. Never target an existing Glance process or look one up by PID.
        if !matches!(self.child.try_wait(), Ok(Some(_))) && self.child.kill().is_ok() {
            // SAFETY: the child owns this handle for the complete bounded wait.
            unsafe {
                WaitForSingleObject(self.child.as_raw_handle(), 500);
            }
        }
    }
}

fn exercise(tray: &Tray) -> Result<bool, String> {
    let end = Instant::now() + 2 * REQUEST_LIMIT + Duration::from_secs(6);
    let stop = || console::interrupted() || tray.interrupted() || Instant::now() >= end;
    {
        let mut first = Helper::start(tray).map_err(|e| format!("Open helper ({e})"))?;
        while !first
            .poll(tray, Duration::from_millis(100))
            .map_err(|e| format!("Open request ({e})"))?
        {}
    }
    // The second signal is generated only after the first form is visible.
    // Pump that form while waiting. Never sleep or wait on a child in its UI loop.
    let second = RefCell::new(None);
    let visible = settings_window::instance(
        stop,
        || {
            *second.borrow_mut() = Some(Helper::start(tray)?);
            Ok(())
        },
        || {
            second
                .borrow_mut()
                .as_mut()
                .ok_or(ERROR_GEN_FAILURE)?
                .poll(tray, Duration::ZERO)
        },
    )
    .map_err(|e| format!("Settings window or reuse request ({e})"))?;
    Ok(visible && !stop())
}

pub fn instance_test() -> Result<bool, String> {
    let Entry::Owner(owner) =
        instance_gate::enter(Kind::Trial).map_err(|e| format!("Instance ({e})"))?
    else {
        println!("Existing instance | settings request sent");
        return Ok(true);
    };
    if !confirm::confirm_instance() {
        return Err("Cancelled".into());
    }
    let _guard = console::Guard::install().map_err(|e| format!("Console ({e})"))?;
    let requests = owner.listen().map_err(|e| format!("Listener ({e})"))?;
    let tray = Tray::open_settings(requests).map_err(|e| format!("Tray ({e})"))?;
    let trial = exercise(&tray);
    let closed = tray.finish();
    drop(owner);
    closed.map_err(|e| format!("Tray shutdown ({e})"))?;
    instance_gate::verify_released().map_err(|e| format!("Ownership release ({e})"))?;
    if !trial? || console::interrupted() {
        println!("Instance | interrupted | released=true result=CHECK");
        return Ok(false);
    }
    println!(
        "Instance | helpers=2 requests=2 settingsOpened=1 reused=1 released=true result=MATCH"
    );
    Ok(true)
}

//! Keep Ctrl+C or Break from killing this one-shot CLI while returning the
//! keyboard. Closing a console or killing a process is not recoverable here.
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::{
    Foundation::GetLastError,
    System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler},
};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn interrupt(event: u32) -> i32 {
    if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        // The handler never accesses the device. The owning thread cancels
        // before entry or completes its mandatory restoration if already armed.
        INTERRUPTED.store(true, Ordering::SeqCst);
        super::tray::interrupt();
        return 1;
    }
    0
}

pub(super) fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

pub(super) struct Guard;

impl Guard {
    pub(super) fn install() -> Result<Self, u32> {
        // SAFETY: a process-local callback with static lifetime. The caller
        // holds the unique command session and executes just one trial.
        unsafe {
            if SetConsoleCtrlHandler(Some(interrupt), 1) == 0 {
                return Err(GetLastError());
            }
        }
        Ok(Self)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: remove exactly the callback installed for this command.
        unsafe { SetConsoleCtrlHandler(Some(interrupt), 0) };
    }
}

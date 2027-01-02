//! One session-local request to open settings. Owning the tray mutex does
//! not enable requests until the owner explicitly starts listening.
use super::tray;
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    ptr::null,
    sync::Arc,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_GEN_FAILURE, ERROR_NOT_READY,
            GetLastError, SetLastError, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        System::Threading::{
            CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject,
        },
    },
    core::PCWSTR,
    w,
};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Trial,
    Cycle,
    Settings,
    Resident,
}

impl Kind {
    fn name(self) -> PCWSTR {
        // The diagnostic and real settings window must never signal each other.
        match (cfg!(test), self) {
            (false, Self::Trial) => w!("Local\\Glance.Trial.OpenSettings"),
            (false, Self::Cycle) => w!("Local\\Glance.Cycle.OpenSettings"),
            (false, Self::Resident) => w!("Local\\Glance.Resident.OpenSettings"),
            (true, Self::Resident) => w!("Local\\Glance.UnitTest.Resident.OpenSettings"),
            (false, Self::Settings) => w!("Local\\Glance.Settings.OpenSettings"),
            (true, Self::Trial) => w!("Local\\Glance.UnitTest.Trial.OpenSettings"),
            (true, Self::Cycle) => w!("Local\\Glance.UnitTest.Cycle.OpenSettings"),
            (true, Self::Settings) => w!("Local\\Glance.UnitTest.Settings.OpenSettings"),
        }
    }

    fn forward(self) -> Result<Entry, u32> {
        // SAFETY: this is a fixed, terminated name. Open only an existing
        // event, with permission to signal it and no inherited handle.
        unsafe {
            let raw = OpenEventW(EVENT_MODIFY_STATE, 0, self.name());
            if raw.is_null() {
                return Err(match GetLastError() {
                    ERROR_FILE_NOT_FOUND => ERROR_NOT_READY,
                    code => code,
                });
            }
            let event = OwnedHandle::from_raw_handle(raw);
            if SetEvent(event.as_raw_handle()) == 0 {
                return Err(GetLastError());
            }
        }
        Ok(Entry::Forwarded)
    }
}

pub(super) enum Entry {
    Owner(Owner),
    Forwarded,
}

pub(super) fn enter(kind: Kind) -> Result<Entry, u32> {
    match tray::single_instance() {
        Ok(mutex) => Ok(Entry::Owner(Owner {
            kind,
            mutex: Arc::new(mutex),
        })),
        Err(ERROR_ALREADY_EXISTS) => kind.forward(),
        Err(code) => Err(code),
    }
}

pub(super) struct Owner {
    kind: Kind,
    mutex: Arc<OwnedHandle>,
}

impl Owner {
    pub(super) fn listen(&self) -> Result<Requests, u32> {
        // SAFETY: default ACL, non-inheritable, initially clear, auto-reset.
        // Never adopt an existing object's state or reset policy.
        let event = unsafe {
            SetLastError(0);
            let raw = CreateEventW(null(), 0, 0, self.kind.name());
            let code = GetLastError();
            if raw.is_null() {
                return Err(code);
            }
            let event = OwnedHandle::from_raw_handle(raw);
            if code == ERROR_ALREADY_EXISTS {
                return Err(code);
            }
            event
        };
        Ok(Requests {
            event,
            _mutex: self.mutex.clone(),
        })
    }
}

pub(super) struct Requests {
    event: OwnedHandle,
    // Fields drop in declaration order. Keep the instance reserved through
    // event closure even if the listener has moved to another thread.
    _mutex: Arc<OwnedHandle>,
}

impl AsRawHandle for Requests {
    fn as_raw_handle(&self) -> RawHandle {
        self.event.as_raw_handle()
    }
}

impl Requests {
    pub(super) fn take(&self) -> Result<bool, u32> {
        self.wait(Duration::ZERO)
    }

    pub(super) fn wait(&self, timeout: Duration) -> Result<bool, u32> {
        // Round positive sub-millisecond waits up without producing INFINITE.
        let ms = timeout
            .as_nanos()
            .div_ceil(1_000_000)
            .min(u128::from(INFINITE - 1)) as u32;
        // SAFETY: this borrow keeps the handle live throughout the wait.
        match unsafe { WaitForSingleObject(self.as_raw_handle(), ms) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            WAIT_FAILED => Err(unsafe { GetLastError() }),
            _ => Err(ERROR_GEN_FAILURE),
        }
    }
}

// Do not call enter here. A racing new owner must not receive a request.
pub(super) fn verify_released(kind: Kind) -> Result<(), u32> {
    let fresh = Owner {
        kind,
        mutex: Arc::new(tray::single_instance()?),
    };
    let listener = fresh.listen()?;
    if listener.take()? {
        return Err(ERROR_ALREADY_EXISTS);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::CreateMutexW;

    #[test]
    fn one_bit_only_after_consent_for_the_same_kind() {
        // Use an unnamed mutex and the isolated test event names. An active
        // Glance process outside this test cannot receive these requests.
        // SAFETY: null name creates an isolated, non-inheritable mutex.
        let make_mutex = || unsafe {
            let raw = CreateMutexW(null(), 0, null());
            assert!(!raw.is_null());
            Arc::new(OwnedHandle::from_raw_handle(raw))
        };
        let mutex = make_mutex();
        let instance = Arc::downgrade(&mutex);
        let owner = Owner {
            kind: Kind::Trial,
            mutex,
        };
        assert!(matches!(Kind::Trial.forward(), Err(ERROR_NOT_READY)));
        let requests = owner.listen().unwrap();
        assert!(matches!(owner.listen(), Err(ERROR_ALREADY_EXISTS)));
        assert!(matches!(Kind::Settings.forward(), Err(ERROR_NOT_READY)));
        assert!(matches!(Kind::Cycle.forward(), Err(ERROR_NOT_READY)));
        assert!(matches!(Kind::Resident.forward(), Err(ERROR_NOT_READY)));
        assert!(!requests.take().unwrap());
        for _ in 0..2 {
            assert!(matches!(Kind::Trial.forward(), Ok(Entry::Forwarded)));
        }
        drop(owner);
        assert!(instance.upgrade().is_some());
        assert!(requests.take().unwrap());
        assert!(!requests.wait(Duration::from_millis(1)).unwrap());
        drop(requests);
        assert!(instance.upgrade().is_none());
        assert!(matches!(Kind::Trial.forward(), Err(ERROR_NOT_READY)));

        // Recreate the same listener name, as the trial does after the
        // original tray shuts down. No request may survive the old owner.
        let fresh = Owner {
            kind: Kind::Trial,
            mutex: make_mutex(),
        };
        let reopened = fresh.listen().unwrap();
        assert!(!reopened.take().unwrap());
    }
}

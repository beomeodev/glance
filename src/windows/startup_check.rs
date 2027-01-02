//! Current-user stability check. Only a transacted key can write. Every
//! path rolls back, including process exit when KTM closes the last handle.
use crate::startup_check::{self, Error, MAX_UNITS, Reason, Trial};
use std::{
    fs,
    os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, GetLastError,
            INVALID_HANDLE_VALUE,
        },
        Storage::FileSystem::{
            CreateTransaction, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW, RollbackTransaction,
        },
        System::{
            Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
                RegDeleteValueW, RegOpenKeyExW, RegOpenKeyTransactedW, RegQueryValueExW,
                RegSetValueExW,
            },
            WindowsProgramming::DRIVE_FIXED,
        },
    },
    core::PCWSTR,
    w,
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE: PCWSTR = w!("Glance Stability Test");

fn status(code: u32) -> Result<(), u32> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(code)
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: each key was opened with a nonempty subkey and is owned here.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn absent(&self) -> Result<bool, u32> {
        // SAFETY: query only the named value's presence. Never read prior data.
        match unsafe { RegQueryValueExW(self.0, VALUE, null(), null_mut(), null_mut(), null_mut()) }
        {
            ERROR_FILE_NOT_FOUND => Ok(true),
            ERROR_SUCCESS => Ok(false),
            e => Err(e),
        }
    }
}

fn final_absent() -> Result<bool, u32> {
    let mut key = null_mut();
    // SAFETY: open an existing key read-only after releasing the transaction.
    status(unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN, 0, KEY_QUERY_VALUE, &mut key) })?;
    Key(key).absent()
}

struct Sandbox {
    // Drop the key first, then the non-inheritable transaction handle.
    key: Key,
    transaction: OwnedHandle,
}

impl Sandbox {
    fn open() -> Result<Self, Reason> {
        // SAFETY: local unnamed transaction with a five-second timeout. There
        // is no commit path. Closing the last handle also rolls it back.
        unsafe {
            let raw = CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 5000, null());
            if raw == INVALID_HANDLE_VALUE || raw.is_null() {
                return Err(Reason::Transaction(GetLastError()));
            }
            let transaction = OwnedHandle::from_raw_handle(raw);
            let mut key = null_mut();
            status(RegOpenKeyTransactedW(
                HKEY_CURRENT_USER,
                RUN,
                0,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                &mut key,
                transaction.as_raw_handle(),
                null(),
            ))
            .map_err(Reason::Open)?;
            Ok(Self {
                key: Key(key),
                transaction,
            })
        }
    }
}

impl Trial for Sandbox {
    fn absent(&mut self) -> Result<bool, u32> {
        self.key.absent()
    }

    fn write(&mut self, text: &[u16]) -> Result<(), u32> {
        // SAFETY: the bounded, NUL-terminated command stays live throughout
        // this synchronous call. Only the transacted key has write access.
        status(unsafe {
            RegSetValueExW(
                self.key.0,
                VALUE,
                0,
                REG_SZ,
                text.as_ptr().cast(),
                size_of_val(text) as u32,
            )
        })
    }

    fn exact(&mut self, text: &[u16]) -> Result<bool, u32> {
        let mut data = [0u16; MAX_UNITS + 1];
        let mut bytes = size_of_val(&data) as u32;
        let mut kind = 0;
        // SAFETY: compare raw type, byte count and all UTF-16 units including
        // the terminator. The buffer size is in bytes and supplied explicitly.
        match unsafe {
            RegQueryValueExW(
                self.key.0,
                VALUE,
                null(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut bytes,
            )
        } {
            ERROR_SUCCESS => {
                Ok(kind == REG_SZ && startup_check::exact_text(&data, bytes as usize, text))
            }
            ERROR_FILE_NOT_FOUND | ERROR_MORE_DATA => Ok(false),
            e => Err(e),
        }
    }

    fn remove(&mut self) -> Result<(), u32> {
        // SAFETY: only the fixed value just checked in this transaction.
        status(unsafe { RegDeleteValueW(self.key.0, VALUE) })
    }

    fn rollback(self) -> Result<(), u32> {
        drop(self.key);
        // SAFETY: the transaction stays live until synchronous rollback ends.
        if unsafe { RollbackTransaction(self.transaction.as_raw_handle()) } == 0 {
            return Err(unsafe { GetLastError() });
        }
        Ok(())
    }
}

pub(super) fn local_file(path: &Path) -> Result<(), Reason> {
    // Check from the drive root down, before opening the registry. Avoid
    // traversing a mapped drive, junction, mount point or other reparse point.
    let parts: Vec<_> = path.ancestors().collect();
    let root = parts.last().ok_or(Reason::UnsupportedPath)?;
    let drive: Vec<_> = root.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the absolute drive root is NUL-terminated and lives through the call.
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
        return Err(Reason::UnsupportedPath);
    }
    for part in parts.into_iter().rev() {
        let meta = fs::symlink_metadata(part).map_err(|_| Reason::UnsupportedPath)?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || (part == path && !meta.is_file())
            || (part != path && !meta.is_dir())
        {
            return Err(Reason::UnsupportedPath);
        }
    }
    Ok(())
}

pub(super) fn round_trip() -> Result<(), Error> {
    let unsupported = Error::Skipped(Reason::UnsupportedPath);
    let exe = std::env::current_exe().map_err(|_| unsupported)?;
    startup_check::check(
        exe.to_str().ok_or(unsupported)?,
        || {
            local_file(&exe)?;
            Sandbox::open()
        },
        final_absent,
    )
}

//! Explicit current-user startup control, independent of the reversible
//! stability probe. The resident's tray is the only opt-in surface.
use crate::{
    login::{self, Transaction},
    startup_check::{MAX_UNITS, exact_text},
};
use std::{
    fs,
    os::windows::{
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_INVALID_DATA, ERROR_INVALID_NAME,
            ERROR_MORE_DATA, ERROR_SUCCESS, GetLastError, INVALID_HANDLE_VALUE, S_OK,
        },
        Storage::FileSystem::{
            CommitTransaction, CreateTransaction, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW,
        },
        System::{
            Com::CoTaskMemFree,
            Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
                RegDeleteValueW, RegOpenKeyExW, RegOpenKeyTransactedW, RegQueryValueExW,
                RegSetValueExW,
            },
            WindowsProgramming::DRIVE_FIXED,
        },
        UI::{
            Shell::{FOLDERID_LocalAppData, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
            WindowsAndMessaging::{
                IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK,
                MB_SETFOREGROUND, MB_YESNO, MessageBoxW,
            },
        },
    },
    core::PCWSTR,
    w,
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE: PCWSTR = w!("Glance");

/// Use the OS known folder, independent of the process environment. The
/// installer checks or creates the two children before copying anything.
pub(super) fn app_dir() -> Result<PathBuf, u32> {
    let mut ptr = null_mut();
    // SAFETY: on success Shell returns a terminated string. Always free
    // the task allocation, including when the call reports failure.
    let path = unsafe {
        let hr = SHGetKnownFolderPath(
            &FOLDERID_LocalAppData,
            KF_FLAG_DONT_VERIFY as u32,
            null_mut(),
            &mut ptr,
        );
        let path = if hr == S_OK && !ptr.is_null() {
            let mut n = 0;
            while *ptr.add(n) != 0 {
                n += 1;
            }
            String::from_utf16(std::slice::from_raw_parts(ptr, n)).ok()
        } else {
            None
        };
        CoTaskMemFree(ptr.cast());
        path
    }
    .filter(|s| login::local_path(s))
    .ok_or(ERROR_INVALID_NAME)?;
    let drive = [u16::from(path.as_bytes()[0]), 58, 92, 0];
    // SAFETY: the checked ASCII drive prefix forms a NUL-terminated root.
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
        return Err(ERROR_INVALID_NAME);
    }
    let base = PathBuf::from(path);
    for ancestor in base.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = fs::symlink_metadata(ancestor).map_err(|_| ERROR_INVALID_NAME)?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(ERROR_INVALID_NAME);
        }
    }
    Ok(base.join("Glance").join("App"))
}

fn command() -> Result<Vec<u16>, u32> {
    let exe = std::env::current_exe().map_err(|_| ERROR_INVALID_NAME)?;
    let text = login::command(
        exe.to_str().ok_or(ERROR_INVALID_NAME)?,
        app_dir()?.to_str().ok_or(ERROR_INVALID_NAME)?,
    )
    .ok_or(ERROR_INVALID_NAME)?;
    super::startup_check::local_file(&exe).map_err(|_| ERROR_INVALID_NAME)?;
    Ok(text)
}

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
        // SAFETY: only successful opens of the nonempty subkey are wrapped.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn registered(&self, expected: &[u16]) -> Result<bool, u32> {
        let mut kind = 0;
        let mut buf = [0u16; MAX_UNITS + 1];
        let mut len = size_of_val(&buf) as u32;
        // SAFETY: use the returned byte count, never scan registry data for
        // a terminator. An entry we cannot recognize must stay untouched.
        match unsafe {
            RegQueryValueExW(
                self.0,
                VALUE,
                null(),
                &mut kind,
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        } {
            ERROR_FILE_NOT_FOUND => Ok(false),
            ERROR_SUCCESS if kind == REG_SZ && exact_text(&buf, len as usize, expected) => Ok(true),
            ERROR_SUCCESS | ERROR_MORE_DATA => Err(ERROR_ALREADY_EXISTS),
            e => Err(e),
        }
    }
}

fn current(text: &[u16]) -> Result<bool, u32> {
    let mut raw = null_mut();
    // SAFETY: fixed subkey, query-only access, local output.
    let code = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN, 0, KEY_QUERY_VALUE, &mut raw) };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    status(code)?;
    Key(raw).registered(text)
}

pub(super) fn enabled() -> Result<bool, u32> {
    current(&command()?)
}

// Drop the key first. Closing the last handle without a commit rolls back
// staged changes on every error path, including failed readback.
struct Edit<'a> {
    key: Key,
    transaction: OwnedHandle,
    text: &'a [u16],
}

impl<'a> Edit<'a> {
    fn open(text: &'a [u16]) -> Result<Self, u32> {
        // SAFETY: unnamed non-inheritable transaction, five-second timeout.
        // The transaction outlives the only key with write access.
        unsafe {
            let raw = CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 5000, null());
            if raw == INVALID_HANDLE_VALUE || raw.is_null() {
                return Err(GetLastError());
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
            ))?;
            Ok(Self {
                key: Key(key),
                transaction,
                text,
            })
        }
    }
}

impl Transaction for Edit<'_> {
    type Error = u32;
    fn read(&self) -> Result<bool, u32> {
        self.key.registered(self.text)
    }

    fn stage(&self, enabled: bool) -> Result<(), u32> {
        // SAFETY: only the single previously checked name. The installer
        // command is bounded and includes the terminal UTF-16 NUL.
        status(unsafe {
            if enabled {
                RegSetValueExW(
                    self.key.0,
                    VALUE,
                    0,
                    REG_SZ,
                    self.text.as_ptr().cast(),
                    size_of_val(self.text) as u32,
                )
            } else {
                RegDeleteValueW(self.key.0, VALUE)
            }
        })
    }

    fn commit(self) -> Result<(), u32> {
        drop(self.key);
        // SAFETY: synchronous commit after successful checked readback.
        if unsafe { CommitTransaction(self.transaction.as_raw_handle()) } == 0 {
            return Err(unsafe { GetLastError() });
        }
        Ok(())
    }
}

pub(super) fn set(enable: bool) -> Result<(), u32> {
    let text = command()?;
    login::change(
        Edit::open(&text)?,
        enable,
        || current(&text),
        ERROR_INVALID_DATA,
    )
}

fn prompt(text: &str, style: u32) -> i32 {
    let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
    // SAFETY: the UTF-16 buffers live for the entire modal call.
    unsafe {
        MessageBoxW(
            null_mut(),
            wide.as_ptr(),
            w!("Glance · 로그인 자동 시작"),
            style | MB_SETFOREGROUND,
        )
    }
}

fn failure(code: u32) {
    let reason = match code {
        ERROR_ALREADY_EXISTS => "같은 이름의 다른 등록 항목이 있어 변경할 수 없습니다.",
        ERROR_INVALID_NAME => "설치된 Glance 실행 파일의 경로와 길이를 확인해 주세요.",
        _ => "등록 상태를 확인할 수 없습니다. Windows 시작 앱에서 Glance를 확인해 주세요.",
    };
    prompt(
        &format!("{reason}\r\n오류 코드 {code}"),
        MB_OK | MB_ICONERROR,
    );
}

/// A failed dialog and all answers except an explicit Yes leave Run alone.
pub(super) fn toggle_prompt() {
    let active = match enabled() {
        Ok(value) => value,
        Err(code) => return failure(code),
    };
    let question = if active {
        "현재 계정에 Glance 자동 시작이 등록돼 있습니다.\r\n\r\n다음 로그인부터 자동 시작을 해제할까요?\r\n지금 실행 중인 Glance는 계속 동작합니다."
    } else {
        "현재 계정에 Glance 자동 시작이 등록돼 있지 않습니다.\r\n\r\nWindows에 로그인할 때마다 Glance를 실행하도록 등록할까요?\r\nK100 조명과 MX 마우스 버튼을 제어하는 앱입니다.\r\n이 메뉴에서 언제든지 해제할 수 있습니다."
    };
    if prompt(question, MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) != IDYES {
        return;
    }
    if let Err(code) = set(!active) {
        return failure(code);
    }
    let result = if active {
        "현재 계정의 Glance 자동 시작 등록을 해제했습니다."
    } else {
        "현재 계정에 Glance 자동 시작을 등록했습니다.\r\nWindows 시작 앱에서 사용을 차단했다면 실행되지 않을 수 있습니다."
    };
    prompt(result, MB_OK | MB_ICONINFORMATION);
}

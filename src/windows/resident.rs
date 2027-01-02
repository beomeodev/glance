//! Per-user tray owner. Installation and registration are independent actions.
//! The public launcher waits only for the first acknowledged lighting frame.
mod ambient;
mod install;
pub(super) fn calibrate() {
    ambient::calibrate()
}
pub(super) fn stop_calibration() {
    ambient::stop_calibration()
}

pub(super) fn desktop() -> crate::desk_trial::Desktop {
    ambient::desktop()
}

use super::{
    instance_gate::{self, Entry, Kind},
    login, query, report_write_attempts, startup_check,
    tray::{Event, Tray},
};
use crate::pilot_trial::record::{self, Record};
use std::{
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, GetLastError, SetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        System::Threading::{
            CREATE_NO_WINDOW, CreateEventW, EVENT_MODIFY_STATE, OpenEventW, SetEvent,
            WaitForSingleObject,
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
    w,
};

// Counts refer to OS notifications and requested resumes, not simulated
// hardware events or a claim that the hardware survived a full power cycle.
// An explicit Exit or Windows shutdown wins even if device cleanup
// simultaneously reports an error. Never resurrect the waiting icon.
static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);
pub(super) fn request_exit() {
    EXIT_REQUESTED.store(true, Ordering::Release);
}

static LOCKS: AtomicUsize = AtomicUsize::new(0);
static UNLOCKS: AtomicUsize = AtomicUsize::new(0);
static SUSPENDS: AtomicUsize = AtomicUsize::new(0);
static WAKES: AtomicUsize = AtomicUsize::new(0);
static REQUESTS: AtomicUsize = AtomicUsize::new(0);

pub(super) fn track(signal: super::tray_panel::Signal) {
    use super::tray_panel::Signal::*;
    let count = match signal {
        Lock => &LOCKS,
        Unlock => &UNLOCKS,
        Suspend => &SUSPENDS,
        InteractiveWake => &WAKES,
        Released | Timer => return,
    };
    count.fetch_add(1, Ordering::Relaxed);
}

pub(super) fn auto_requested() {
    REQUESTS.fetch_add(1, Ordering::Relaxed);
}

fn signals() -> String {
    let [locks, unlocks, suspend, wake, resume] =
        [&LOCKS, &UNLOCKS, &SUSPENDS, &WAKES, &REQUESTS].map(|c| c.load(Ordering::Relaxed));
    format!(
        "Windows notices | locks={locks} unlocks={unlocks} suspend={suspend} interactiveWake={wake} autoResumeRequests={resume}"
    )
}

fn message(text: &str, style: u32) -> i32 {
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: synchronous call, both strings are live and NUL terminated.
    unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            w!("Glance · K100과 MX"),
            style | MB_SETFOREGROUND,
        )
    }
}

fn error(text: &str) -> ExitCode {
    message(text, MB_ICONERROR | MB_OK);
    ExitCode::FAILURE
}

pub(super) fn open_folder() {
    if let Ok(path) = login::app_dir() {
        let dir: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: only the fixed known folder, with no shell parameters.
        unsafe {
            ShellExecuteW(
                null_mut(),
                w!("open"),
                dir.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
        }
    }
}

fn installed() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?;
    let dir = login::app_dir().ok()?;
    if path != dir.join("glance.exe") {
        return None;
    }
    startup_check::local_file(&path).ok()?;
    Some(path)
}

pub fn resident_installed() -> bool {
    installed().is_some()
}

pub fn resident_disable_login() -> ExitCode {
    if installed().is_none() {
        return ExitCode::FAILURE;
    }
    if message(
        "이 계정의 Glance 로그인 자동 시작 등록을 해제할까요?\r\n실행 중인 앱은 트레이에서 따로 종료합니다.",
        MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
    ) != IDYES
    {
        return ExitCode::from(3);
    }
    if login::set(false).is_err() {
        return error(
            "등록을 확인하거나 해제할 수 없습니다. Windows 시작 앱에서 Glance를 확인해 주세요.",
        );
    }
    message(
        "Glance 로그인 자동 시작이 등록되어 있지 않습니다.",
        MB_OK | MB_ICONINFORMATION,
    );
    ExitCode::SUCCESS
}

// Readiness carries no command or device authority. Session ownership is
// independently checked by the installed process before any device access.
const READY: *const u16 = w!("Local\\Glance.Resident.FirstFrame");

pub(super) fn first_frame() {
    // SAFETY: open only an existing one-bit acknowledgement, never wait.
    unsafe {
        let raw = OpenEventW(EVENT_MODIFY_STATE, 0, READY);
        if !raw.is_null() {
            let event = OwnedHandle::from_raw_handle(raw);
            SetEvent(event.as_raw_handle());
        }
    }
}

fn start(path: &Path, login: bool) -> io::Result<std::process::Child> {
    Command::new(path)
        .arg(if login {
            "resident-login-run"
        } else {
            "resident-run"
        })
        .current_dir(path.parent().ok_or(io::ErrorKind::InvalidInput)?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
}

pub fn install_resident() -> ExitCode {
    let owner = match instance_gate::enter(Kind::Resident) {
        Ok(Entry::Owner(owner)) => owner,
        Ok(Entry::Forwarded) => {
            println!(
                "Glance is already running. Settings requested. Exit via tray G before updating."
            );
            return ExitCode::SUCCESS;
        }
        Err(_) => {
            return error("다른 Glance가 실행 중입니다. 트레이 G에서 종료 후 다시 시작해 주세요.");
        }
    };
    let text = "이 계정의 %LOCALAPPDATA%\\Glance\\App에 Glance와 복구·등록 해제 파일을 설치하거나 업데이트합니다.\r\n\r\n시간 제한 없이 K100 조명과 MX 세 버튼을 제어합니다. 뒤로·앞으로는 음량, 엄지 받침은 바탕 화면을 전환합니다. 키 입력을 합성하지 않습니다.\r\n잠금·절전 시 제어 반환을 시도하며 복귀 후 장치를 다시 확인합니다. 연결 실패 시 G → 다시 연결을 사용하세요.\r\n\r\niCUE와 Logi Options+, G HUB를 정상 종료하세요. 트레이 G에서 설정·일시 중지·종료를 선택할 수 있습니다. 로그인 자동 시작은 별도 선택입니다. 이전 등록은 유지됩니다.\r\n앱 폴더에 최근 실행 요약 한 개를 저장합니다.\r\n\r\n설치하고 지금 시작할까요?";
    if message(text, MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) != IDYES {
        return ExitCode::from(3);
    }
    // SAFETY: a new non-inheritable named event. Reject a previous instance.
    let ready = unsafe {
        SetLastError(0);
        let raw = CreateEventW(null(), 1, 0, READY);
        if raw.is_null() {
            return ExitCode::FAILURE;
        }
        let occupied = GetLastError() == ERROR_ALREADY_EXISTS;
        let handle = OwnedHandle::from_raw_handle(raw);
        if occupied {
            return ExitCode::FAILURE;
        }
        handle
    };
    let path = match install::stage() {
        Ok(path) => path,
        Err(e) => {
            eprintln!(
                "Resident installation stopped | {:?} {:?}",
                e.kind(),
                e.raw_os_error()
            );
            return error(
                "설치 위치나 기존 파일을 확인할 수 없습니다. Glance를 종료하고 앱 폴더의 파일과 권한을 확인하세요.",
            );
        }
    };
    println!("Glance installed in %LOCALAPPDATA%\\Glance\\App | login setting unchanged");
    drop(owner);
    let Ok(mut child) = start(&path, false) else {
        return error("Glance 실행 실패. Windows의 앱 차단 안내를 확인하세요.");
    };
    // SAFETY: the launcher owns the event through all the bounded waits.
    for _ in 0..100 {
        match unsafe { WaitForSingleObject(ready.as_raw_handle(), 250) } {
            WAIT_OBJECT_0 if matches!(child.try_wait(), Ok(None)) => {
                println!(
                    "Resident | K100 first frame acknowledged + MX ready | tray G | launcher can close"
                );
                return ExitCode::SUCCESS;
            }
            WAIT_TIMEOUT => {}
            _ => break,
        }
        if !matches!(child.try_wait(), Ok(None)) {
            return ExitCode::FAILURE;
        }
    }
    println!(
        "Resident | first frame not confirmed yet. Check tray G and Glance-Resident.txt in the App folder."
    );
    ExitCode::from(3)
}

// No automatic consent for a ZIP or a renamed copy. A normal launch only
// works from the per-user installation. Windows login verifies the exact
// opt-in value again in the actual owner before accessing devices.
pub fn resident_entry(login_launch: bool, worker: bool) -> ExitCode {
    let Some(exe) = installed() else {
        return ExitCode::FAILURE;
    };
    if login_launch && login::enabled() != Ok(true) {
        return ExitCode::FAILURE;
    }
    if !worker {
        // A console-subsystem image remains compatible with the existing
        // PowerShell tests. Start the tray in a separate console-free process.
        return match start(&exe, login_launch) {
            Ok(_) => ExitCode::SUCCESS,
            Err(_) => error("Glance를 시작할 수 없습니다."),
        };
    }
    let owner = match instance_gate::enter(Kind::Resident) {
        Ok(Entry::Owner(owner)) => owner,
        Ok(Entry::Forwarded) => return ExitCode::SUCCESS,
        Err(_) => return ExitCode::FAILURE,
    };
    let Ok(record) = Record::resident(&exe) else {
        return error("실행 기록 파일을 열 수 없어 장치 제어를 시작하지 않았습니다.");
    };
    let mut reconnects = 0usize;
    let mut previous = String::new();
    loop {
        let before = report_write_attempts();
        let cycle = query::run_resident(&owner);
        stop_calibration();
        let attempts = report_write_attempts() - before;
        let notices = signals();
        match cycle {
            Ok((report, settled)) => {
                let text = record::summary_text(&report, attempts);
                let body = format!(
                    "Resident | login={login_launch} manualReconnects={reconnects}\n{notices}\n{previous}{settled}\n{text}"
                );
                if record.replace(&body).is_err() {
                    return error("장치 제어를 종료했지만 실행 결과를 저장할 수 없습니다.");
                }
                return ExitCode::from(record::exit_code(&report, attempts));
            }
            Err((cause, reason)) => {
                let stopped = EXIT_REQUESTED.load(Ordering::Acquire)
                    || matches!(
                        cause,
                        query::ProbeError::Cancelled
                            | query::ProbeError::Bolt(super::BoltError::Cancelled)
                    );
                let label = if stopped {
                    "Stopped"
                } else {
                    "Waiting for manual reconnect"
                };
                previous = format!("Last interruption | {reason} | attempts={attempts}\n");
                let details = format!(
                    "Resident | login={login_launch} manualReconnects={reconnects}\n{notices}\n{previous}{label}"
                );
                if record.replace(&details).is_err() {
                    return error("장치 오류를 기록하지 못했습니다. Glance 폴더를 확인해 주세요.");
                }
                if stopped {
                    return ExitCode::from(3);
                }
            }
        }
        // Never loop on failed transfers or take over a replugged device
        // without a new user request. Both owners have already released.
        let Ok(waiting) = Tray::open_waiting() else {
            return error("트레이를 시작할 수 없습니다. Glance-Resident.txt를 확인하세요.");
        };
        let retry = matches!(waiting.wait(crate::resident::LIFETIME), Ok(Event::Resume));
        let notices = signals();
        if waiting.finish().is_err() || !retry || EXIT_REQUESTED.load(Ordering::Acquire) {
            let _ = record.replace(&format!("Resident | login={login_launch} manualReconnects={reconnects}\n{notices}\n{previous}Exit while waiting"));
            return ExitCode::from(3);
        }
        reconnects += 1;
        let restarting = format!(
            "Resident | login={login_launch} manualReconnects={reconnects}\n{notices}\n{previous}INCOMPLETE | Rechecking devices"
        );
        if record.replace(&restarting).is_err() {
            return error("실행 기록을 갱신하지 못해 재연결을 중지했습니다.");
        }
    }
}

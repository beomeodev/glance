//! One short-lived trial. Prepare the out-of-process activation manager
//! before HID mode and keep every COM call on one dedicated MTA thread.
use super::{chat_package::Registration, console, crown_link::Crown};
use crate::config::NormalAction;
use std::{
    cell::Cell,
    ffi::c_void,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, S_OK},
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoAllowSetForegroundWindow,
                CoCreateInstance, CoInitializeEx, CoUninitialize,
            },
            SystemInformation::GetSystemDirectoryW,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, IsWindowEnabled, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU,
                VK_RWIN, VK_SHIFT,
            },
            Shell::{ACTIVATEOPTIONS, AO_NOERRORUI, ApplicationActivationManager},
            WindowsAndMessaging::{
                GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
            },
        },
    },
    core::{GUID, HRESULT, IUnknown_Vtbl, PCWSTR},
};

// shobjidl_core.h: IUnknown, ActivateApplication, ActivateForFile,
// ActivateForProtocol. Only the first method past IUnknown is used.
const IID_MANAGER: GUID = GUID::from_u128(0x2e941141_7f97_4756_ba1d_9decde894a3d);
type Ptr = *mut c_void;
#[repr(C)]
struct Vtable {
    base: IUnknown_Vtbl,
    activate: unsafe extern "system" fn(Ptr, PCWSTR, PCWSTR, ACTIVATEOPTIONS, *mut u32) -> HRESULT,
}
const _: () = assert!(std::mem::offset_of!(Vtable, activate) == 3 * size_of::<usize>());

struct Manager(Ptr);
impl Manager {
    fn create() -> Option<Self> {
        // SAFETY: fresh worker thread. Balance either S_OK or S_FALSE
        // on this thread, including failure to obtain the interface.
        unsafe {
            if CoInitializeEx(null(), COINIT_MULTITHREADED as u32) < 0 {
                return None;
            }
            let mut ptr = null_mut();
            if CoCreateInstance(
                &ApplicationActivationManager,
                null_mut(),
                CLSCTX_LOCAL_SERVER,
                &IID_MANAGER,
                &mut ptr,
            ) != S_OK
                || ptr.is_null()
            {
                CoUninitialize();
                return None;
            }
            Some(Self(ptr))
        }
    }

    fn table(&self) -> &Vtable {
        // SAFETY: the owned reference was obtained for this exact IID.
        unsafe { &**self.0.cast::<*const Vtable>() }
    }

    fn activate(
        &self,
        job: &Job,
        id: &[u16],
        is_terminal: bool,
        terminal: Option<&[u16]>,
        stopped: &AtomicBool,
    ) -> bool {
        let arguments = match (is_terminal, terminal) {
            (false, _) => null(),
            (true, None) => return false,
            (true, Some(args)) => args.as_ptr(),
        };
        if !job.current(stopped) {
            return false;
        }
        // SAFETY: local COM server proxy. Foreground transfer is advisory.
        // The proxy call can block, so recheck the request after it returns.
        unsafe {
            CoAllowSetForegroundWindow(self.0, null());
        }
        let mut pid = 0;
        if !job.current(stopped) {
            return false;
        }
        // SAFETY: owned NUL-terminated ID, optional fixed NUL-terminated
        // arguments and a local DWORD output all live through the call.
        let status = unsafe {
            (self.table().activate)(self.0, id.as_ptr(), arguments, AO_NOERRORUI, &mut pid)
        };
        status == S_OK && pid != 0
    }
}
impl Drop for Manager {
    fn drop(&mut self) {
        // SAFETY: release the single reference before leaving the worker's MTA.
        unsafe {
            (self.table().base.Release)(self.0);
            CoUninitialize();
        }
    }
}

// Windows Terminal treats semicolons as command separators. Only insert
// a literal, absolute local system directory into the quoted program name.
fn arguments(system: &[u16]) -> Option<Vec<u16>> {
    let dir = String::from_utf16(system).ok()?;
    let bytes = dir.as_bytes();
    if bytes.len() <= 3
        || !bytes[0].is_ascii_alphabetic()
        || &bytes[1..3] != b":\\"
        || dir[3..].split('\\').any(|part| {
            matches!(part, "" | "." | "..")
                || !part
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || " ._-".contains(ch))
        })
    {
        return None;
    }
    Some(
        format!(
            r#"-w new new-tab "{dir}\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile"#
        )
        .encode_utf16()
        .chain([0])
        .collect(),
    )
}

fn terminal_arguments() -> Option<Vec<u16>> {
    let mut system = [0; 1024];
    // SAFETY: sized local UTF-16 output. Fail closed on a short buffer.
    let n = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    if n == 0 || n >= system.len() {
        return None;
    }
    arguments(&system[..n])
}

struct Job {
    guide: usize,
    posted: Instant,
    launch: Launch,
}
enum Launch {
    Package { terminal: bool, id: Vec<u16> },
    Crown(Crown),
}
impl Job {
    fn current(&self, stopped: &AtomicBool) -> bool {
        let hwnd = self.guide as HWND;
        let mut pid = 0;
        // SAFETY: borrowed guide handle. Reject stale, disabled, background
        // or foreign windows. Only inspect the down bit of modifiers and Esc.
        (unsafe {
            !hwnd.is_null()
                && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                && pid == std::process::id()
                && IsWindowVisible(hwnd) != 0
                && IsIconic(hwnd) == 0
                && IsWindowEnabled(hwnd) != 0
                && [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_ESCAPE]
                    .into_iter()
                    .all(|key| GetAsyncKeyState(key.into()) >= 0)
                && GetForegroundWindow() == hwnd
        }) && !console::interrupted()
            && self.posted.elapsed() <= Duration::from_millis(150)
            && !stopped.load(Ordering::Acquire)
    }
}

pub(super) struct Opener {
    jobs: SyncSender<Job>,
    replies: Receiver<bool>,
    pending: Cell<bool>,
    stopped: Arc<AtomicBool>,
}
impl Opener {
    pub(super) fn prepare() -> Option<Self> {
        let (jobs, work) = sync_channel::<Job>(1);
        let (reply, replies) = sync_channel(1);
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopped);
        std::thread::Builder::new()
            .spawn(move || {
                let manager = Manager::create();
                let terminal = terminal_arguments();
                // First message is readiness only. No jobs can be submitted
                // until prepare consumes it.
                if reply.try_send(true).is_err() {
                    return;
                }
                while let Ok(job) = work.recv() {
                    let result = match &job.launch {
                        Launch::Package {
                            terminal: is_terminal,
                            id,
                        } => manager.as_ref().is_some_and(|m| {
                            m.activate(&job, id, *is_terminal, terminal.as_deref(), &stop)
                        }),
                        Launch::Crown(crown) => {
                            let mut command = crown.command();
                            job.current(&stop) && command.spawn().is_ok()
                        }
                    };
                    if reply.try_send(result).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        replies.recv_timeout(Duration::from_secs(3)).ok()?;
        Some(Self {
            jobs,
            replies,
            pending: Cell::new(false),
            stopped,
        })
    }

    pub(super) fn request(&self, app: NormalAction, reg: &Registration, guide: HWND) -> bool {
        let terminal = match app {
            NormalAction::Chatgpt if reg.is_chat() => false,
            NormalAction::Terminal if reg.is_terminal() => true,
            _ => return false,
        };
        self.submit(
            guide,
            Launch::Package {
                terminal,
                id: reg.id.clone(),
            },
        )
    }

    pub(super) fn crown(&self, crown: &Crown, guide: HWND) -> bool {
        self.submit(guide, Launch::Crown(crown.clone()))
    }

    fn submit(&self, guide: HWND, launch: Launch) -> bool {
        if self.pending.get() || guide.is_null() || self.stopped.load(Ordering::Acquire) {
            return false;
        }
        let job = Job {
            guide: guide as usize,
            posted: Instant::now(),
            launch,
        };
        let sent = self.jobs.try_send(job).is_ok();
        self.pending.set(sent);
        sent
    }

    /// Permanently invalidate queued work before restoring the keyboard.
    /// An activation already accepted by Windows cannot be recalled.
    pub(super) fn cancel(&self) {
        self.stopped.store(true, Ordering::Release);
    }

    /// Reports the activation API result once. Window checks are separate.
    pub(super) fn poll(&self) -> Option<bool> {
        if !self.pending.get() {
            return None;
        }
        let outcome = match self.replies.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => false,
        };
        self.pending.set(false);
        Some(outcome)
    }
}
impl Drop for Opener {
    fn drop(&mut self) {
        // Disconnect on drop. Never join a potentially blocked COM worker.
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_outstanding_request_until_reply_and_drop_cancels() {
        // No worker, COM, guide or real activation.
        let (jobs, work) = sync_channel::<Job>(1);
        let (reply, replies) = sync_channel(1);
        let stopped = Arc::new(AtomicBool::new(false));
        let opener = Opener {
            jobs,
            replies,
            pending: Cell::new(false),
            stopped: Arc::clone(&stopped),
        };
        let guide: HWND = std::ptr::dangling_mut();
        let terminal = Registration {
            id: "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App\0"
                .encode_utf16()
                .collect(),
            unified: false,
        };
        assert!(!opener.request(NormalAction::Chatgpt, &terminal, guide));
        assert!(!opener.request(NormalAction::Terminal, &terminal, null_mut()));
        assert!(opener.request(NormalAction::Terminal, &terminal, guide));
        let job = work.try_recv().unwrap();
        assert!(matches!(job.launch, Launch::Package{terminal:true,id} if id==terminal.id));
        let crown = Crown {
            exe: "browser.exe".into(),
            app_id: "a".repeat(32),
            profile: None,
        };
        assert!(!opener.crown(&crown, guide));
        assert_eq!(opener.poll(), None);
        assert!(!opener.request(NormalAction::Terminal, &terminal, guide));
        reply.try_send(true).unwrap();
        assert_eq!(opener.poll(), Some(true));
        assert_eq!(opener.poll(), None);
        assert!(opener.crown(&crown, guide));
        assert!(!opener.request(NormalAction::Terminal, &terminal, guide));
        drop(reply);
        assert_eq!(opener.poll(), Some(false));
        assert_eq!(opener.poll(), None);
        assert!(work.try_recv().is_ok());
        opener.cancel();
        assert!(stopped.load(Ordering::Acquire));
        assert!(!opener.request(NormalAction::Terminal, &terminal, guide));
        assert!(work.try_recv().is_err());
        drop(opener);
        assert!(stopped.load(Ordering::Acquire));
    }

    #[test]
    fn one_new_window_fixed_powershell_only() {
        let system = r"D:\System Root\System32"
            .encode_utf16()
            .collect::<Vec<_>>();
        let value = arguments(&system).unwrap();
        assert_eq!(value.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&value[..value.len() - 1]).unwrap(),
            r#"-w new new-tab "D:\System Root\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile"#
        );
        for path in [
            "",
            "relative",
            "C:tmp",
            r"C:\..\folder",
            r"\\server\sys",
            "C:\\temp\0",
            r"C:\temp;new-tab",
            "C:\\temp\"",
            r"C:\%temp%",
            "C:\\temp\n",
        ] {
            assert!(arguments(&path.encode_utf16().collect::<Vec<_>>()).is_none());
        }
    }
}

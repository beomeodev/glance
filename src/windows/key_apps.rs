//! Existing-window activation, opt-in registered application startup, and
//! separate passive Terminal detection. No window titles or user text.
use crate::{
    config::NormalAction,
    key_trial::{AppResult, Scan},
};
use std::time::Duration;

#[derive(Clone, Copy)]
struct Identity {
    family: &'static str,
    image: &'static str,
}

impl Identity {
    fn for_action(action: NormalAction) -> Option<Self> {
        match action {
            NormalAction::Chatgpt => Some(Self {
                family: "OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0",
                image: "ChatGPT.exe",
            }),
            NormalAction::Terminal => Some(Self {
                family: "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
                image: "WindowsTerminal.exe",
            }),
            _ => None,
        }
    }

    fn index(self) -> usize {
        usize::from(self.image == "WindowsTerminal.exe")
    }

    fn window_result(self, elapsed: Duration, accepted: bool, seen: bool) -> Option<AppResult> {
        // A Terminal profile may need time for the user's UAC decision.
        // Keep the trial's overall deadline and never retry an activation.
        let limit = if self.index() == 1 { 25 } else { 10 };
        if elapsed >= Duration::from_secs(limit) {
            Some(AppResult::Unverified)
        } else if accepted && seen {
            Some(AppResult::Opened)
        } else {
            None
        }
    }

    fn family(self, name: &[u16], allow_unified: bool, scan: &mut Scan) -> Option<bool> {
        if self.family_matches(name) {
            if self.index() == 0 {
                scan.classic += 1;
            } else {
                scan.terminal += 1;
            }
            return Some(false);
        }
        if allow_unified
            && self.index() == 0
            && name
                .iter()
                .copied()
                .eq("OpenAI.Codex_2p2nqsd0c76g0".encode_utf16().chain([0]))
        {
            scan.unified += 1;
            return Some(true);
        }
        None
    }

    fn family_matches(self, name: &[u16]) -> bool {
        // GetPackageFamilyName includes the terminator in the length.
        name.iter()
            .copied()
            .eq(self.family.encode_utf16().chain([0]))
    }

    fn image_matches(self, path: &[u16]) -> bool {
        // QueryFullProcessImageNameW excludes the terminator. Compare the
        // whole basename, independent of the installed package version.
        let Some((_, file)) = path.rsplit_once(|c| *c == b'\\' as u16) else {
            return false;
        };
        file.len() == self.image.len()
            && file
                .iter()
                .zip(self.image.bytes())
                .all(|(&c, b)| u8::try_from(c).is_ok_and(|a| a.eq_ignore_ascii_case(&b)))
    }
}

#[derive(Debug, Eq, PartialEq)]
enum Choice {
    Focus,
    Open,
    Stop(AppResult),
}

fn choose(action: NormalAction, apps_only: bool, scan: Scan) -> Choice {
    use Choice::*;
    if !matches!(action, NormalAction::Chatgpt | NormalAction::Terminal) {
        return Stop(AppResult::Denied);
    }
    // G2 always requests a new window in the launch trial. The older
    // existing-window trial has no opener and still only switches focus.
    if apps_only && action == NormalAction::Terminal {
        return Open;
    }
    match scan.eligible {
        1 => Focus,
        // ChatGPT may already have a modal dialog or a window on another desktop.
        0 if apps_only && scan.images == 0 => Open,
        0 => Stop(AppResult::Missing),
        _ => Stop(AppResult::Ambiguous),
    }
}

#[path = "key_apps/foreground.rs"]
mod foreground;
#[cfg(windows)]
pub(super) use foreground::ForegroundObserver;
#[cfg(windows)]
pub(super) use native::{Apps, activate};

#[cfg(windows)]
mod native {
    use super::*;
    use crate::{
        key_trial::Package,
        windows::{
            app_open::Opener,
            chat_package::{self, Problem, Registration},
            crown_link::{self, Crown},
        },
    };
    use std::cell::{Cell, RefCell};
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        time::Instant,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_SUCCESS, GetLastError, HWND, LPARAM, S_OK, SetLastError, WAIT_TIMEOUT},
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Storage::Packaging::Appx::GetPackageFamilyName,
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            QueryFullProcessImageNameW, WaitForSingleObject,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, IsWindowEnabled, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU,
                VK_RWIN, VK_SHIFT,
            },
            WindowsAndMessaging::{
                EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindow,
                GetWindowLongW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE,
                SetForegroundWindow, ShowWindowAsync, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                WS_POPUP,
            },
        },
    };

    struct Windows {
        slots: [HWND; 256],
        count: usize,
    }

    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
        // SAFETY: EnumWindows calls synchronously with our stack pointer.
        // Do not allocate or inspect titles in the callback.
        unsafe {
            if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() {
                return 1;
            }
            let list = &mut *(data as *mut Windows);
            let Some(slot) = list.slots.get_mut(list.count) else {
                return 0; // Never choose from a truncated snapshot.
            };
            *slot = hwnd;
            list.count += 1;
            1
        }
    }

    pub(super) fn owner(hwnd: HWND) -> Option<(u32, u32)> {
        let mut pid = 0;
        // SAFETY: the borrowed HWND may have gone away. Zero means stale.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        (thread != 0 && pid != 0).then_some((pid, thread))
    }

    pub(super) struct Target {
        hwnd: HWND,
        process: OwnedHandle,
        owner: (u32, u32),
        unified: bool,
    }

    impl Target {
        pub(super) fn terminal(hwnd: HWND) -> Option<Self> {
            Self::inspect(
                hwnd,
                Identity::for_action(NormalAction::Terminal)?,
                false,
                &mut Scan::default(),
            )
        }

        fn inspect(
            hwnd: HWND,
            app: Identity,
            allow_unified: bool,
            scan: &mut Scan,
        ) -> Option<Self> {
            let owner = owner(hwnd)?;
            if owner.0 == std::process::id() {
                return None;
            }
            // SAFETY: retain one process reference until after verification.
            // The local buffers are sized in UTF-16 units. Only query the
            // image path of an already matching package, never log it.
            unsafe {
                let raw = OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    0,
                    owner.0,
                );
                if raw.is_null() {
                    return None;
                }
                let process = OwnedHandle::from_raw_handle(raw);
                let mut name = [0; 128];
                let mut len = name.len() as u32;
                if GetPackageFamilyName(raw, &mut len, name.as_mut_ptr()) != ERROR_SUCCESS {
                    return None;
                }
                let unified = app.family(name.get(..len as usize)?, allow_unified, scan)?;
                let mut path = [0; 1024];
                len = path.len() as u32;
                if QueryFullProcessImageNameW(raw, 0, path.as_mut_ptr(), &mut len) == 0
                    || !app.image_matches(path.get(..len as usize)?)
                {
                    return None;
                }
                scan.images += 1;
                let target = Self {
                    unified,
                    hwnd,
                    process,
                    owner,
                };
                target.valid().then_some(target)
            }
        }

        pub(super) fn valid(&self) -> bool {
            let hwnd = self.hwnd;
            let mut cloaked = 0u32;
            // SAFETY: query the live process and borrowed HWND again before
            // use. DWMWA_CLOAKED writes a DWORD. A zero ex-style is legal.
            unsafe {
                let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
                SetLastError(ERROR_SUCCESS);
                let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                (ex != 0 || GetLastError() == ERROR_SUCCESS)
                    && ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) == 0
                    && style != 0
                    && style & (WS_CHILD | WS_POPUP) == 0
                    && IsWindowVisible(hwnd) != 0
                    && IsWindowEnabled(hwnd) != 0
                    && GetWindow(hwnd, GW_OWNER).is_null()
                    && DwmGetWindowAttribute(
                        hwnd,
                        DWMWA_CLOAKED as u32,
                        (&raw mut cloaked).cast(),
                        size_of::<u32>() as u32,
                    ) == S_OK
                    && cloaked == 0
                    && owner(hwnd) == Some(self.owner)
                    && WaitForSingleObject(self.process.as_raw_handle(), 0) == WAIT_TIMEOUT
            }
        }
    }

    // Package lookup and COM setup finish before opening K100 handles.
    // A failed lookup cannot authorize launching a guessed executable.
    pub(in crate::windows) struct Apps {
        registrations: [Result<Registration, Problem>; 2],
        opener: Option<Opener>,
        crown: Result<Crown, crown_link::Problem>,
        scans: Cell<[Scan; 2]>,
        pending: RefCell<Option<Pending>>,
        retired: Cell<bool>,
    }
    struct WindowCheck {
        app: Identity,
        previous: Windows,
        seen: bool,
    }
    struct Pending {
        window: Option<WindowCheck>,
        start: Instant,
        reply: bool,
    }

    impl Apps {
        pub(in crate::windows) fn prepare() -> Self {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let _ = std::thread::Builder::new().spawn(move || {
                let _ = tx.try_send([chat_package::discover(), chat_package::terminal()]);
            });
            let (crown_tx, crown_rx) = std::sync::mpsc::sync_channel(1);
            let _ = std::thread::Builder::new().spawn(move || {
                let _ = crown_tx.try_send(crown_link::discover());
            });
            let opener = Opener::prepare();
            let registrations = rx
                .recv_timeout(Duration::from_secs(3))
                .unwrap_or_else(|_| std::array::from_fn(|_| Err(Problem::Unavailable)));
            let crown = crown_rx
                .recv_timeout(Duration::from_secs(3))
                .unwrap_or(Err(crown_link::Problem::Unavailable));
            Self {
                crown,
                registrations,
                opener,
                scans: Cell::default(),
                pending: RefCell::default(),
                retired: Cell::new(false),
            }
        }

        pub(in crate::windows) fn cancel(&self) {
            if let Some(opener) = &self.opener {
                opener.cancel();
            }
        }

        pub(in crate::windows) fn scans(&self) -> [Scan; 2] {
            self.scans.get()
        }

        pub(in crate::windows) fn crown_problem(&self) -> Option<crown_link::Problem> {
            self.crown.as_ref().err().copied()
        }

        fn request_crown(&self, guide: HWND) -> AppResult {
            let (Some(opener), Ok(crown)) = (&self.opener, &self.crown) else {
                return AppResult::Unavailable;
            };
            if self.retired.get() || self.pending.borrow().is_some() || !opener.crown(crown, guide)
            {
                return AppResult::Denied;
            }
            *self.pending.borrow_mut() = Some(Pending {
                window: None,
                start: Instant::now(),
                reply: false,
            });
            AppResult::Opening
        }

        fn record(&self, index: usize, mut scan: Scan) {
            scan.package = match &self.registrations[index] {
                Ok(_) if index == 1 => Package::Terminal,
                Ok(reg) if reg.unified => Package::Unified,
                Ok(_) => Package::Classic,
                Err(Problem::Missing) => Package::Missing,
                Err(Problem::Unavailable) => Package::Unavailable,
                Err(Problem::Ambiguous) => Package::Ambiguous,
            };
            let mut scans = self.scans.get();
            scans[index] = scan;
            self.scans.set(scans);
        }

        fn open(
            &self,
            action: NormalAction,
            app: Identity,
            guide: HWND,
            previous: Windows,
        ) -> AppResult {
            let index = app.index();
            let (Some(opener), Ok(reg)) = (&self.opener, &self.registrations[index]) else {
                return AppResult::Unavailable;
            };
            if self.retired.get()
                || self.pending.borrow().is_some()
                || !opener.request(action, reg, guide)
            {
                return AppResult::Denied;
            }
            let mut scans = self.scans.get();
            scans[index].requested = true;
            self.scans.set(scans);
            *self.pending.borrow_mut() = Some(Pending {
                window: Some(WindowCheck {
                    app,
                    previous,
                    seen: false,
                }),
                start: Instant::now(),
                reply: false,
            });
            AppResult::Opening
        }

        pub(in crate::windows) fn poll(&self) -> Option<(usize, AppResult)> {
            let mut slot = self.pending.borrow_mut();
            let p = slot.as_mut()?;
            let index = p.window.as_ref().map_or(2, |w| w.app.index());
            let opener = self.opener.as_ref()?;
            if !p.reply
                && let Some(ok) = opener.poll()
            {
                if !ok {
                    slot.take();
                    return Some((index, AppResult::Denied));
                }
                p.reply = true;
            }
            // Require a newly visible matching HWND, even when Terminal
            // routes the request to an existing process. Never use the PID
            // of the activation broker as proof of the resulting window.
            let result = if let Some(w) = &mut p.window {
                let reg = self.registrations[index].as_ref().ok()?;
                if !w.seen {
                    // SAFETY: compare borrowed window handles within this sample.
                    let front = unsafe { GetForegroundWindow() };
                    if !front.is_null()
                        && !w.previous.slots[..w.previous.count].contains(&front)
                        && let Some(target) =
                            Target::inspect(front, w.app, true, &mut Scan::default())
                        && target.unified == reg.unified
                        && unsafe { IsIconic(front) == 0 && GetForegroundWindow() == front }
                    {
                        w.seen = true;
                    }
                }
                w.app.window_result(p.start.elapsed(), p.reply, w.seen)?
            } else if p.reply {
                // A browser process may hand off to an existing profile.
                // The user must confirm that the PWA actually appeared.
                AppResult::Dispatched
            } else if p.start.elapsed() >= Duration::from_secs(10) {
                AppResult::Unverified
            } else {
                return None;
            };
            if !p.reply {
                // A late result must never be assigned to another request.
                self.retired.set(true);
            }
            slot.take();
            Some((index, result))
        }
    }

    fn snapshot() -> Result<Windows, AppResult> {
        let mut list = Windows {
            slots: [std::ptr::null_mut(); 256],
            count: 0,
        };
        // SAFETY: collect borrows list only during synchronous enumeration.
        if unsafe { EnumWindows(Some(collect), (&raw mut list) as LPARAM) } == 0 {
            return Err(AppResult::Denied);
        }
        Ok(list)
    }

    pub(in crate::windows) fn activate(
        action: NormalAction,
        apps: Option<&Apps>,
        allowed: impl Fn() -> bool,
    ) -> AppResult {
        // SAFETY: the guide is a borrowed top-level window of this process.
        let guide = unsafe { GetForegroundWindow() };
        let permit = || {
            allowed() && !guide.is_null()
                && owner(guide).is_some_and(|(pid, _)| pid == std::process::id())
                && [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_ESCAPE].into_iter()
                    // SAFETY: only the high bit of these specific keys is used.
                    .all(|key| unsafe { GetAsyncKeyState(key.into()) } >= 0)
                // SAFETY: recheck the same foreground HWND after the predicate.
                && unsafe { GetForegroundWindow() } == guide
        };
        if !permit() {
            return AppResult::Cancelled;
        }
        if action == NormalAction::Crown {
            return apps.map_or(AppResult::Denied, |a| a.request_crown(guide));
        }
        let Some(app) = Identity::for_action(action) else {
            return AppResult::Denied;
        };
        let list = match snapshot() {
            Ok(list) => list,
            Err(reason) => return reason,
        };
        let mut target = None;
        let mut scan = Scan::default();
        for &hwnd in &list.slots[..list.count] {
            if let Some(found) = Target::inspect(hwnd, app, apps.is_some(), &mut scan) {
                scan.eligible += 1;
                target = Some(found);
            }
        }
        if let Some(apps) = apps {
            // SAFETY: observational flag only; the handle is revalidated below.
            scan.minimized = scan.eligible == 1
                && target
                    .as_ref()
                    .is_some_and(|t| unsafe { IsIconic(t.hwnd) != 0 });
            apps.record(app.index(), scan);
        }
        if !permit() {
            return AppResult::Cancelled;
        }
        let target = match choose(action, apps.is_some(), scan) {
            Choice::Open => {
                return apps.map_or(AppResult::Denied, |a| a.open(action, app, guide, list));
            }
            Choice::Stop(result) => return result,
            Choice::Focus => match target {
                Some(t) => t,
                None => return AppResult::Missing,
            },
        };
        if !target.valid() || !permit() {
            return AppResult::Cancelled;
        }
        // SAFETY: one request only. SW_RESTORE also asks for activation.
        // Never attach queues or wait for a foreign window procedure.
        let requested = unsafe {
            if IsIconic(target.hwnd) != 0 {
                ShowWindowAsync(target.hwnd, SW_RESTORE)
            } else {
                SetForegroundWindow(target.hwnd)
            }
        };
        if requested == 0 {
            return AppResult::Denied;
        }
        let start = Instant::now();
        loop {
            // SAFETY: readback only. Quit if a different foreground won.
            unsafe {
                let front = GetForegroundWindow();
                if front == target.hwnd
                    && IsIconic(front) == 0
                    && target.valid()
                    && GetForegroundWindow() == front
                {
                    return AppResult::Focused;
                }
                if !front.is_null() && front != guide && front != target.hwnd {
                    return AppResult::Denied;
                }
            }
            if start.elapsed() >= Duration::from_millis(90) {
                return AppResult::Denied;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn exact_packaged_app_and_executable_only() {
        let chat = Identity::for_action(NormalAction::Chatgpt).unwrap();
        assert!(chat.family_matches(&wide("OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0\0")));
        assert!(!chat.family_matches(&wide("OpenAI.Codex_2p2nqsd0c76g0\0")));
        assert!(!chat.family_matches(&wide("OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0\0x")));
        assert!(chat.image_matches(&wide(r"C:\test\app\chatgpt.exe")));
        assert!(!chat.image_matches(&wide(r"C:\test\notchatgpt.exe")));
        let terminal = Identity::for_action(NormalAction::Terminal).unwrap();
        assert!(terminal.family_matches(&wide("Microsoft.WindowsTerminal_8wekyb3d8bbwe\0")));
        assert!(
            !terminal.family_matches(&wide("Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe\0"))
        );
        assert!(terminal.image_matches(&wide(r"C:\test\WindowsTerminal.EXE")));
        assert!(!terminal.image_matches(&wide(r"C:\test\wt.exe")));
        assert!(!terminal.image_matches(&wide(r"C:\test\WindowsTerminal.exe.bak")));
        assert!(!terminal.image_matches(&wide("WindowsTerminal.exe")));
        assert!(Identity::for_action(NormalAction::None).is_none());
    }

    #[test]
    fn choose_one_window_or_a_single_registration_request() {
        use NormalAction::{Chatgpt, Terminal};
        for action in [Chatgpt, Terminal] {
            let mut scan = Scan::default();
            assert_eq!(
                choose(action, false, scan),
                Choice::Stop(AppResult::Missing)
            );
            assert_eq!(choose(action, true, scan), Choice::Open);
            scan.images = 1;
            assert_eq!(
                choose(action, false, scan),
                Choice::Stop(AppResult::Missing)
            );
            scan.eligible = 1;
            assert_eq!(choose(action, false, scan), Choice::Focus);
            scan.eligible = 2;
            assert_eq!(
                choose(action, false, scan),
                Choice::Stop(AppResult::Ambiguous)
            );
        }
        assert_eq!(
            choose(NormalAction::Dictation, true, Scan::default()),
            Choice::Stop(AppResult::Denied)
        );
    }

    #[test]
    fn g2_always_opens_a_fresh_window_while_g1_keeps_its_focus_policy() {
        use NormalAction::{Chatgpt, Terminal};
        for (images, eligible, expected_chat) in [
            (0, 0, Choice::Open),
            (1, 0, Choice::Stop(AppResult::Missing)),
            (1, 1, Choice::Focus),
            (4, 4, Choice::Stop(AppResult::Ambiguous)),
        ] {
            let mut scan = Scan {
                images,
                eligible,
                ..Scan::default()
            };
            for minimized in [false, true] {
                scan.minimized = minimized;
                assert_eq!(choose(Terminal, true, scan), Choice::Open);
                assert_eq!(choose(Chatgpt, true, scan), expected_chat);
            }
        }
    }

    #[test]
    fn terminal_waits_for_both_activation_and_a_new_foreground_window_within_25s() {
        let chat = Identity::for_action(NormalAction::Chatgpt).unwrap();
        let terminal = Identity::for_action(NormalAction::Terminal).unwrap();
        let later = Duration::from_millis(24_999);
        for accepted in [false, true] {
            for seen in [false, true] {
                assert_eq!(
                    terminal.window_result(later, accepted, seen),
                    (accepted && seen).then_some(AppResult::Opened)
                );
                assert_eq!(
                    terminal.window_result(Duration::from_secs(25), accepted, seen),
                    Some(AppResult::Unverified)
                );
            }
        }
        assert_eq!(
            chat.window_result(Duration::from_secs(10), true, false),
            Some(AppResult::Unverified)
        );
        assert_eq!(
            terminal.window_result(Duration::from_secs(10), true, false),
            None
        );
    }

    #[test]
    fn unified_family_requires_chatgpt_executable_and_opt_in() {
        let mut scan = Scan::default();
        let chat = Identity::for_action(NormalAction::Chatgpt).unwrap();
        let terminal = Identity::for_action(NormalAction::Terminal).unwrap();
        let merged = wide("OpenAI.Codex_2p2nqsd0c76g0\0");
        assert_eq!(chat.family(&merged, false, &mut scan), None);
        assert_eq!(terminal.family(&merged, true, &mut scan), None);
        assert_eq!(chat.family(&merged, true, &mut scan), Some(true));
        assert_eq!(
            chat.family(
                &wide("OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0\0"),
                true,
                &mut scan
            ),
            Some(false)
        );
        assert!(!chat.image_matches(&wide(r"C:\test\Codex.exe")));
        assert_eq!((scan.classic, scan.unified, scan.terminal), (1, 1, 0));
    }
}

//! G1/G2 trial. Only existing, visible (possibly minimized) windows of the
//! two expected packaged desktop apps qualify. No title reads or launches.
use crate::{config::NormalAction, key_trial::AppResult};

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

fn unique<T>(mut windows: impl Iterator<Item = T>) -> Result<T, AppResult> {
    let first = windows.next().ok_or(AppResult::Missing)?;
    match windows.next() {
        Some(_) => Err(AppResult::Ambiguous),
        None => Ok(first),
    }
}

#[cfg(windows)]
pub(super) use native::activate;

#[cfg(windows)]
mod native {
    use super::*;
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        time::{Duration, Instant},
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

    fn owner(hwnd: HWND) -> Option<(u32, u32)> {
        let mut pid = 0;
        // SAFETY: the borrowed HWND may have gone away. Zero means stale.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        (thread != 0 && pid != 0).then_some((pid, thread))
    }

    struct Target {
        hwnd: HWND,
        process: OwnedHandle,
        owner: (u32, u32),
    }

    impl Target {
        fn inspect(hwnd: HWND, app: Identity) -> Option<Self> {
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
                if GetPackageFamilyName(raw, &mut len, name.as_mut_ptr()) != ERROR_SUCCESS
                    || !app.family_matches(name.get(..len as usize)?)
                {
                    return None;
                }
                let mut path = [0; 1024];
                len = path.len() as u32;
                if QueryFullProcessImageNameW(raw, 0, path.as_mut_ptr(), &mut len) == 0
                    || !app.image_matches(path.get(..len as usize)?)
                {
                    return None;
                }
                let target = Self {
                    hwnd,
                    process,
                    owner,
                };
                target.valid().then_some(target)
            }
        }

        fn valid(&self) -> bool {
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

    fn find(app: Identity) -> Result<Target, AppResult> {
        let mut list = Windows {
            slots: [std::ptr::null_mut(); 256],
            count: 0,
        };
        // SAFETY: collect borrows list only during this synchronous enumeration.
        if unsafe { EnumWindows(Some(collect), (&raw mut list) as LPARAM) } == 0 {
            return Err(AppResult::Denied);
        }
        unique(
            list.slots[..list.count]
                .iter()
                .filter_map(|&hwnd| Target::inspect(hwnd, app)),
        )
    }

    pub(in crate::windows) fn activate(
        action: NormalAction,
        allowed: impl Fn() -> bool,
    ) -> AppResult {
        let Some(app) = Identity::for_action(action) else {
            return AppResult::Denied;
        };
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
        let target = match find(app) {
            Ok(target) => target,
            Err(reason) => return reason,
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
    fn only_one_eligible_window_may_be_activated() {
        assert!(matches!(
            unique(std::iter::empty::<usize>()),
            Err(AppResult::Missing)
        ));
        assert!(matches!(unique([2].into_iter()), Ok(2)));
        assert!(matches!(
            unique([2, 4].into_iter()),
            Err(AppResult::Ambiguous)
        ));
    }
}

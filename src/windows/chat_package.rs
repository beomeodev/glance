//! Current-user Store registrations for G1/G2. Only a verified, fixed
//! application ID leaves this module, never an executable path or command.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Problem {
    Missing,
    Ambiguous,
    Unavailable,
}

// No Debug: the caller reports the outcome, not registration data.
pub(super) struct Registration {
    pub id: Vec<u16>,
    pub unified: bool,
}

impl Registration {
    pub(super) fn is_chat(&self) -> bool {
        let app = if self.unified {
            App::Unified
        } else {
            App::Classic
        };
        self.id == app.expected()
    }

    pub(super) fn is_terminal(&self) -> bool {
        !self.unified && self.id == App::Terminal.expected()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum App {
    Classic,
    Unified,
    Terminal,
}

impl App {
    fn family(self) -> &'static str {
        match self {
            Self::Classic => "OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0",
            Self::Unified => "OpenAI.Codex_2p2nqsd0c76g0",
            Self::Terminal => "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
        }
    }

    fn expected(self) -> Vec<u16> {
        let suffix = match self {
            Self::Classic => "!ChatGPT\0",
            Self::Unified | Self::Terminal => "!App\0",
        };
        self.family()
            .encode_utf16()
            .chain(suffix.encode_utf16())
            .collect()
    }
}

fn prefer_classic(
    mut lookup: impl FnMut(App) -> Result<Registration, Problem>,
) -> Result<Registration, Problem> {
    match lookup(App::Classic) {
        Err(Problem::Missing) => lookup(App::Unified),
        result => result,
    }
}

// GetPackageApplicationIds puts the pointer table and UTF-16 strings in
// one byte buffer. Validate every offset without following a raw pointer.
fn registration(
    app: App,
    ids: &[usize],
    base: usize,
    body: &[u16],
) -> Result<Registration, Problem> {
    let id = app.expected();
    let mut found = false;
    for &address in ids {
        let offset = address.checked_sub(base).ok_or(Problem::Unavailable)?;
        if !offset.is_multiple_of(2) {
            return Err(Problem::Unavailable);
        }
        let tail = body.get(offset / 2..).ok_or(Problem::Unavailable)?;
        let last = tail
            .iter()
            .position(|&c| c == 0)
            .ok_or(Problem::Unavailable)?;
        if tail[..=last] == id {
            if found {
                return Err(Problem::Ambiguous);
            }
            found = true;
        }
    }
    if !found {
        return Err(Problem::Missing);
    }
    Ok(Registration {
        id,
        unified: app == App::Unified,
    })
}

#[cfg(windows)]
pub(super) fn discover() -> Result<Registration, Problem> {
    prefer_classic(native::lookup)
}

#[cfg(windows)]
pub(super) fn terminal() -> Result<Registration, Problem> {
    native::lookup(App::Terminal)
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
        Storage::Packaging::Appx::{
            _PACKAGE_INFO_REFERENCE, ClosePackageInfo, FindPackagesByPackageFamily,
            GetPackageApplicationIds, GetPackagePathByFullName, OpenPackageInfoByFullName,
            PACKAGE_FILTER_HEAD,
        },
    };

    struct Package(*mut _PACKAGE_INFO_REFERENCE);

    impl Drop for Package {
        fn drop(&mut self) {
            // SAFETY: the sole successful OpenPackageInfoByFullName reference.
            unsafe {
                ClosePackageInfo(self.0);
            }
        }
    }

    pub(super) fn lookup(app: App) -> Result<Registration, Problem> {
        let family: Vec<_> = app.family().encode_utf16().chain([0]).collect();
        let mut full = [0u16; 256];
        let mut chars = full.len() as u32;
        let mut count = 1;
        let mut name = null_mut();
        // SAFETY: room for one main package and one full name. Ignore
        // resource packages and refuse multiple registered versions.
        let status = unsafe {
            FindPackagesByPackageFamily(
                family.as_ptr(),
                PACKAGE_FILTER_HEAD,
                &mut count,
                &mut name,
                &mut chars,
                full.as_mut_ptr(),
                null_mut(),
            )
        };
        if count > 1 && matches!(status, ERROR_SUCCESS | ERROR_INSUFFICIENT_BUFFER) {
            return Err(Problem::Ambiguous);
        }
        if status != ERROR_SUCCESS {
            return Err(Problem::Unavailable);
        }
        if count == 0 {
            return Err(Problem::Missing);
        }
        if name != full.as_mut_ptr() || full[0] == 0 || !full.contains(&0) {
            return Err(Problem::Unavailable);
        }
        if app == App::Unified {
            check_unified(&full)?;
        }
        let mut raw = null_mut();
        // SAFETY: full lives through this call, reserved is required to be zero.
        if unsafe { OpenPackageInfoByFullName(full.as_ptr(), 0, &mut raw) } != ERROR_SUCCESS
            || raw.is_null()
        {
            return Err(Problem::Unavailable);
        }
        let package = Package(raw);
        let mut length = 0;
        // SAFETY: null output buffers request the required byte length.
        let status =
            unsafe { GetPackageApplicationIds(package.0, &mut length, null_mut(), null_mut()) };
        if status == ERROR_SUCCESS && length == 0 {
            return Err(Problem::Missing);
        }
        if status != ERROR_INSUFFICIENT_BUFFER || !(1..=65536).contains(&length) {
            return Err(Problem::Unavailable);
        }
        // Allocate explicitly aligned storage for the native pointer table.
        let capacity = length;
        let mut words = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        count = 0;
        // SAFETY: at least length bytes of writable backing storage, with
        // the table and all referenced strings kept alive until validation.
        let status = unsafe {
            GetPackageApplicationIds(
                package.0,
                &mut length,
                words.as_mut_ptr().cast(),
                &mut count,
            )
        };
        if status != ERROR_SUCCESS || length > capacity || !length.is_multiple_of(2) || count > 100
        {
            return Err(Problem::Unavailable);
        }
        let head = count as usize;
        let body_len = (length as usize)
            .checked_sub(head * size_of::<usize>())
            .ok_or(Problem::Unavailable)?;
        let (ids, text) = words.split_at(head);
        // SAFETY: usize storage is u16 aligned and fully initialized. The
        // checked byte length refers only to the data after the pointer table.
        let body = unsafe { std::slice::from_raw_parts(text.as_ptr().cast::<u16>(), body_len / 2) };
        registration(app, ids, body.as_ptr().addr(), body)
    }

    // A legacy Codex-only package may have the same family and relative ID.
    // Check just the known image locations, never use them as launch targets.
    fn check_unified(full: &[u16]) -> Result<(), Problem> {
        let mut path = vec![0u16; 32768];
        let mut length = path.len() as u32;
        // SAFETY: the package name is NUL terminated and path is in UTF-16 units.
        if unsafe { GetPackagePathByFullName(full.as_ptr(), &mut length, path.as_mut_ptr()) }
            != ERROR_SUCCESS
        {
            return Err(Problem::Unavailable);
        }
        let end = path
            .iter()
            .position(|&c| c == 0)
            .ok_or(Problem::Unavailable)?;
        let root = PathBuf::from(OsString::from_wide(&path[..end]));
        if !root.is_absolute() {
            return Err(Problem::Unavailable);
        }
        for image in [
            root.join("app").join("ChatGPT.exe"),
            root.join("ChatGPT.exe"),
        ] {
            match image.metadata() {
                Ok(data) if data.is_file() => return Ok(()),
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(Problem::Unavailable);
                }
                _ => {}
            }
        }
        Err(Problem::Missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_registration_only_and_no_relative_id_or_lookalike() {
        for (app, expected) in [
            (App::Classic, "OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0!ChatGPT"),
            (App::Unified, "OpenAI.Codex_2p2nqsd0c76g0!App"),
            (App::Terminal, "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
        ] {
            let body: Vec<_> = format!("!App\0{expected}\0{expected}X\0")
                .encode_utf16()
                .collect();
            let first = 1024;
            let next = first + 10;
            let end = next + 2 * (expected.len() + 1);
            let got = registration(app, &[first, next, end], first, &body).unwrap();
            assert_eq!(got.unified, app == App::Unified);
            assert_eq!(got.is_chat(), app != App::Terminal);
            assert_eq!(got.is_terminal(), app == App::Terminal);
            assert_eq!(
                got.id,
                expected.encode_utf16().chain([0]).collect::<Vec<_>>()
            );
            assert_eq!(
                registration(app, &[first, end], first, &body).err(),
                Some(Problem::Missing)
            );
            assert_eq!(
                registration(app, &[next, next], first, &body).err(),
                Some(Problem::Ambiguous)
            );
        }
    }

    #[test]
    fn malformed_pointer_table_never_authorizes_an_application() {
        let body = App::Unified.expected();
        for addr in [0, 101, usize::MAX, 100 + body.len() * 2] {
            assert_eq!(
                registration(App::Unified, &[100, addr], 100, &body).err(),
                Some(Problem::Unavailable)
            );
        }
        assert_eq!(
            registration(App::Unified, &[100], 100, &body[..body.len() - 1]).err(),
            Some(Problem::Unavailable)
        );
        assert_eq!(
            registration(App::Classic, &[100], 100, &body).err(),
            Some(Problem::Missing)
        );
    }

    #[test]
    fn only_absence_allows_fallback_to_unified() {
        for error in [Problem::Missing, Problem::Unavailable, Problem::Ambiguous] {
            let mut requests = Vec::new();
            let _ = prefer_classic(|app| {
                requests.push(app);
                Err(error)
            });
            assert_eq!(
                requests.len(),
                if error == Problem::Missing { 2 } else { 1 }
            );
            assert_eq!(requests[0], App::Classic);
            if requests.len() == 2 {
                assert_eq!(requests[1], App::Unified);
            }
        }
        let got = prefer_classic(|app| {
            assert_eq!(app, App::Classic);
            registration(app, &[0x20], 0x20, &app.expected())
        })
        .unwrap();
        assert!(!got.unified);
    }
}

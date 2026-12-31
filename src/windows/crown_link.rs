//! G6. Read only the current user's named PWA links. Never resolve or
//! execute a link. Return just the parts needed to build a new command.
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Problem {
    Missing,
    Ambiguous,
    Unsupported,
    Unavailable,
}

// Deliberately no Debug. Paths and application IDs stay local.
#[derive(Clone, Eq, PartialEq)]
pub(super) struct Crown {
    pub exe: PathBuf,
    pub app_id: String,
    pub profile: Option<String>,
}

impl Crown {
    // Rebuild the argument list. Never pass the link or its original command
    // line to a shell. Do not share the Glance console with the PWA.
    pub(super) fn command(&self) -> std::process::Command {
        use std::process::{Command, Stdio};
        let mut command = Command::new(&self.exe);
        if let Some(profile) = &self.profile {
            command.arg(format!("--profile-directory={profile}"));
        }
        command
            .arg(format!("--app-id={}", self.app_id))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }
}

fn browser(path: &str, roots: &[String]) -> Result<PathBuf, Problem> {
    for root in roots {
        for (dir, name) in [
            (r"Microsoft\Edge\Application", "msedge"),
            (r"Google\Chrome\Application", "chrome"),
            (r"Naver\Naver Whale\Application", "whale"),
        ] {
            for suffix in ["_proxy.exe", ".exe"] {
                let expected = format!(r"{root}\{dir}\{name}{suffix}");
                if path.eq_ignore_ascii_case(&expected) {
                    return Ok(expected.into());
                }
            }
        }
    }
    Err(Problem::Unsupported)
}

fn target(exe: PathBuf, args: &[String]) -> Result<Crown, Problem> {
    let mut app_id = None;
    let mut profile = None;
    for arg in args {
        let (flag, value) = arg.split_once('=').unwrap_or((arg, ""));
        match flag {
            "--app-id" => {
                if app_id.is_some()
                    || value.len() != 32
                    || !value.bytes().all(|b| (b'a'..=b'p').contains(&b))
                {
                    return Err(Problem::Unsupported);
                }
                app_id = Some(value.to_owned());
            }
            "--profile-directory" => {
                let numbered = value.strip_prefix("Profile ").is_some_and(|n| {
                    !n.starts_with('0')
                        && !n.is_empty()
                        && n.bytes().all(|b| b.is_ascii_digit())
                        && n.parse::<u32>().is_ok()
                });
                if profile.is_some() || !(value == "Default" || numbered) {
                    return Err(Problem::Unsupported);
                }
                profile = Some(value.to_owned());
            }
            // Other switches and positional arguments are never forwarded.
            _ => {}
        }
    }
    Ok(Crown {
        exe,
        app_id: app_id.ok_or(Problem::Unsupported)?,
        profile,
    })
}

fn unique(candidates: impl IntoIterator<Item = Result<Crown, Problem>>) -> Result<Crown, Problem> {
    let mut found = None;
    for candidate in candidates {
        let candidate = candidate?;
        if found.as_ref().is_some_and(|prior| prior != &candidate) {
            return Err(Problem::Ambiguous);
        }
        found = Some(candidate);
    }
    found.ok_or(Problem::Missing)
}

#[cfg(windows)]
pub(super) fn discover() -> Result<Crown, Problem> {
    native::discover()
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{
        ffi::c_void,
        fs,
        io::ErrorKind,
        os::windows::{ffi::OsStrExt, fs::MetadataExt},
        path::Path,
        ptr::{null, null_mut},
    };
    use windows_sys::{
        Win32::{
            Foundation::{LocalFree, S_OK},
            Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, WIN32_FIND_DATAW},
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, STGM_READ,
            },
            UI::Shell::{
                CommandLineToArgvW, FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_ProgramFiles,
                FOLDERID_ProgramFilesX86, FOLDERID_Programs, KF_FLAG_DONT_VERIFY,
                SHGetKnownFolderPath, SLGP_RAWPATH, ShellLink,
            },
        },
        core::{GUID, HRESULT, IUnknown_Vtbl, PCWSTR, PWSTR},
    };

    type Ptr = *mut c_void;
    const IID_LINK: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
    const IID_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

    // shobjidl_core.h: IShellLinkW through GetArguments.
    #[repr(C)]
    struct LinkTable {
        base: IUnknown_Vtbl,
        path: unsafe extern "system" fn(Ptr, PWSTR, i32, *mut WIN32_FIND_DATAW, u32) -> HRESULT,
        skipped: [usize; 6],
        args: unsafe extern "system" fn(Ptr, PWSTR, i32) -> HRESULT,
    }
    // objidl.h: IPersistFile through Load, skipping GetClassID and IsDirty.
    #[repr(C)]
    struct FileTable {
        base: IUnknown_Vtbl,
        skipped: [usize; 2],
        load: unsafe extern "system" fn(Ptr, PCWSTR, u32) -> HRESULT,
    }
    const _: () = assert!(std::mem::offset_of!(LinkTable, args) == 10 * size_of::<usize>());
    const _: () = assert!(std::mem::offset_of!(FileTable, load) == 5 * size_of::<usize>());

    struct Interface(Ptr);
    impl Drop for Interface {
        fn drop(&mut self) {
            // SAFETY: both owned interfaces begin with IUnknown.
            unsafe {
                ((**self.0.cast::<*const IUnknown_Vtbl>()).Release)(self.0);
            }
        }
    }

    // SAFETY: caller supplies a valid NUL-terminated string owned by Shell.
    unsafe fn string(ptr: PCWSTR) -> Result<String, Problem> {
        let mut n = 0;
        unsafe {
            while *ptr.add(n) != 0 {
                n += 1;
            }
            String::from_utf16(std::slice::from_raw_parts(ptr, n)).map_err(|_| Problem::Unsupported)
        }
    }

    fn folder(id: &GUID) -> Result<String, Problem> {
        let mut ptr = null_mut();
        // SAFETY: receive and free the task allocation even on failure.
        unsafe {
            let hr = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, null_mut(), &mut ptr);
            let result = if hr == S_OK && !ptr.is_null() {
                string(ptr)
            } else {
                Err(Problem::Unavailable)
            };
            CoTaskMemFree(ptr.cast());
            let dir = result?;
            if !matches!(dir.as_bytes(), [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\', ..]) {
                return Err(Problem::Unsupported);
            }
            Ok(dir)
        }
    }

    fn arguments(raw: &[u16]) -> Result<Vec<String>, Problem> {
        // Supply a dummy argv[0] because the first token has different quoting rules.
        let command: Vec<_> = "x "
            .encode_utf16()
            .chain(raw.iter().copied())
            .chain([0])
            .collect();
        let mut count = 0;
        // SAFETY: a live NUL-terminated buffer, then one LocalFree for the
        // entire system-produced table after copying its strings.
        unsafe {
            let argv = CommandLineToArgvW(command.as_ptr(), &mut count);
            if argv.is_null() {
                return Err(Problem::Unavailable);
            }
            let result = std::slice::from_raw_parts(argv, count as usize)
                .iter()
                .skip(1)
                .map(|&s| string(s))
                .collect();
            LocalFree(argv.cast());
            result
        }
    }

    fn content(buf: &[u16]) -> Result<&[u16], Problem> {
        // Reject possible truncation even if GetArguments returned S_OK.
        let n = buf
            .iter()
            .position(|&u| u == 0)
            .filter(|&n| n + 1 < buf.len())
            .ok_or(Problem::Unsupported)?;
        Ok(&buf[..n])
    }

    fn read(file: &Path, roots: &[String]) -> Result<Crown, Problem> {
        let name: Vec<_> = file.as_os_str().encode_wide().chain([0]).collect();
        let mut path = [0; 260];
        let mut args = vec![0; 32768];
        // SAFETY: on the worker's initialized STA. Use only the vtables
        // corresponding to the requested IIDs, and owned buffers with
        // capacities in WCHARs. No Resolve, Save or UI.
        unsafe {
            let mut ptr = null_mut();
            if CoCreateInstance(
                &ShellLink,
                null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_LINK,
                &mut ptr,
            ) != S_OK
                || ptr.is_null()
            {
                return Err(Problem::Unavailable);
            }
            let link = Interface(ptr);
            let table = &**link.0.cast::<*const LinkTable>();
            let mut ptr = null_mut();
            if (table.base.QueryInterface)(link.0, &IID_FILE, &mut ptr) != S_OK || ptr.is_null() {
                return Err(Problem::Unavailable);
            }
            let persist = Interface(ptr);
            let file = &**persist.0.cast::<*const FileTable>();
            if (file.load)(persist.0, name.as_ptr(), STGM_READ) != S_OK
                || (table.path)(
                    link.0,
                    path.as_mut_ptr(),
                    path.len() as i32,
                    null_mut(),
                    SLGP_RAWPATH as u32,
                ) != S_OK
                || (table.args)(link.0, args.as_mut_ptr(), args.len() as i32) != S_OK
            {
                return Err(Problem::Unsupported);
            }
        }
        let path = String::from_utf16(content(&path)?).map_err(|_| Problem::Unsupported)?;
        let exe = browser(&path, roots)?;
        // Each allowed target has exactly three directories below its
        // known folder. Check in order, before traversing a junction.
        let install: Vec<_> = exe.ancestors().take(4).collect();
        for part in install.into_iter().rev() {
            let meta = fs::symlink_metadata(part).map_err(|_| Problem::Unavailable)?;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                || (part == exe && !meta.is_file())
            {
                return Err(Problem::Unsupported);
            }
        }
        target(exe, &arguments(content(&args)?)?)
    }

    fn collect(dir: &Path, links: &mut Vec<PathBuf>) -> Result<(), Problem> {
        // Direct case-insensitive lookup on Windows, including a redirected Desktop.
        let file = dir.join("Crown.lnk");
        let meta = match fs::symlink_metadata(&file) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(Problem::Unavailable),
        };
        if !meta.is_file()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || meta.len() > 1_048_576
        {
            return Err(Problem::Unsupported);
        }
        if links.len() >= 8 {
            return Err(Problem::Ambiguous);
        }
        links.push(file);
        Ok(())
    }

    fn scan() -> Result<Crown, Problem> {
        let mut links = vec![];
        collect(Path::new(&folder(&FOLDERID_Desktop)?), &mut links)?;
        let programs = PathBuf::from(folder(&FOLDERID_Programs)?);
        collect(&programs, &mut links)?;
        match fs::read_dir(programs) {
            Ok(entries) => {
                for (i, item) in entries.enumerate() {
                    if i >= 512 {
                        return Err(Problem::Unavailable);
                    }
                    let entry = item.map_err(|_| Problem::Unavailable)?;
                    let meta = entry.metadata().map_err(|_| Problem::Unavailable)?;
                    if meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
                        collect(&entry.path(), &mut links)?;
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(_) => return Err(Problem::Unavailable),
        }
        let roots = [
            folder(&FOLDERID_ProgramFiles)?,
            folder(&FOLDERID_ProgramFilesX86)?,
            folder(&FOLDERID_LocalAppData)?,
        ];
        unique(links.iter().map(|file| read(file, &roots)))
    }

    pub(super) fn discover() -> Result<Crown, Problem> {
        // SAFETY: called on a dedicated worker. All COM references drop
        // inside scan before balancing S_OK or S_FALSE on the same thread.
        unsafe {
            if CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) < 0 {
                return Err(Problem::Unavailable);
            }
            let result = scan();
            CoUninitialize();
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "--app-id=abcdefghijklmnopabcdefghijklmnop";

    fn parse(args: &[&str]) -> Result<Crown, Problem> {
        target(
            "browser.exe".into(),
            &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        )
    }

    #[test]
    fn only_fixed_browser_paths_are_accepted() {
        let roots = [r"C:\Apps".to_owned()];
        for file in [
            r"Microsoft\Edge\Application\msedge_proxy.exe",
            r"Google\Chrome\Application\chrome.exe",
            r"Naver\Naver Whale\Application\whale_proxy.exe",
        ] {
            let path = format!(r"C:\Apps\{file}");
            assert_eq!(
                browser(&path.to_ascii_lowercase(), &roots),
                Ok(PathBuf::from(path))
            );
        }
        for path in [
            r"chrome.exe",
            r"C:\Apps\chrome.exe",
            r"C:\Apps\Google\Chrome\Application\..\chrome.exe",
            r"C:\Apps\Google\Chrome\Application\whale.exe",
            r"\\share\Google\Chrome\Application\chrome.exe",
        ] {
            assert_eq!(browser(path, &roots), Err(Problem::Unsupported));
        }
    }

    #[test]
    fn only_application_and_profile_survive() {
        let result = parse(&[
            "--other=ignored",
            ID,
            "--profile-directory=Profile 12",
            "discard",
        ])
        .ok()
        .unwrap();
        assert_eq!(result.profile.as_deref(), Some("Profile 12"));
        assert_eq!(result.app_id, &ID[9..]);
        let cmd = result.command();
        assert_eq!(cmd.get_program(), "browser.exe");
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            ["--profile-directory=Profile 12", ID]
        );
        assert_eq!(
            parse(&[ID])
                .ok()
                .unwrap()
                .command()
                .get_args()
                .collect::<Vec<_>>(),
            [ID]
        );
        assert!(parse(&[ID]).ok().unwrap().profile.is_none());
        assert!(parse(&["--profile-directory=Default", ID]).is_ok());
    }

    #[test]
    fn reject_unsafe_or_duplicate_arguments() {
        for args in [
            vec![],
            vec![ID, ID],
            vec!["--app-id=short"],
            vec!["--app-id=abcdefghijklmnopabcdefghijklmnoq"],
            vec![ID, "--profile-directory=../Default"],
            vec![ID, "--profile-directory=Profile 0"],
            vec![
                ID,
                "--profile-directory=Default",
                "--profile-directory=Profile 1",
            ],
        ] {
            assert_eq!(parse(&args).err(), Some(Problem::Unsupported));
        }
    }

    #[test]
    fn duplicate_links_collapse_but_conflicts_and_errors_block() {
        let a = parse(&[ID]);
        let b = parse(&[ID, "--profile-directory=Profile 1"]);
        assert_eq!(unique([]).err(), Some(Problem::Missing));
        assert!(unique([a.clone(), a.clone()]) == a);
        assert_eq!(unique([a.clone(), b]).err(), Some(Problem::Ambiguous));
        assert_eq!(
            unique([a, Err(Problem::Unavailable)]).err(),
            Some(Problem::Unavailable)
        );
    }
}

//! Bind to the automation object of Explorer's actual desktop. The old
//! in-process Shell object's ToggleDesktop call returned S_FALSE.
//! https://devblogs.microsoft.com/oldnewthing/20131118-00/?p=2643
use super::Error;
use std::{ffi::c_void, ptr::null_mut};
use windows_sys::{
    Win32::{
        Foundation::S_OK,
        System::{
            Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance},
            Variant::{VARIANT, VT_I4},
        },
        UI::Shell::{
            CSIDL_DESKTOP, IUnknown_QueryService, SID_STopLevelBrowser, SVGIO_BACKGROUND,
            SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
        },
    },
    core::{GUID, HRESULT, IUnknown_Vtbl},
};

const WINDOWS: GUID = GUID::from_u128(0x85cb6900_4d95_11cf_960c_0080c7f4ee85);
const BROWSER: GUID = GUID::from_u128(0x000214e2_0000_0000_c000_000000000046);
const DISPATCH: GUID = GUID::from_u128(0x00020400_0000_0000_c000_000000000046);
const FOLDER: GUID = GUID::from_u128(0xe7a1af80_4d96_11cf_960c_0080c7f4ee85);
const SHELL: GUID = GUID::from_u128(0xefd84b2d_4bcf_4298_be25_eb542a59fbda);
type Ptr = *mut c_void;
type Out = *mut Ptr;
type Getter = unsafe extern "system" fn(Ptr, Out) -> HRESULT;

// Prefixes through the last member we use. windows-sys exports the class
// IDs, but not these interface definitions. Check against exdisp.h,
// shobjidl.h and shldisp.h in the Windows SDK.
#[repr(C)]
struct Windows {
    base: IUnknown_Vtbl,
    unused: [usize; 12],
    find_window_sw: unsafe extern "system" fn(
        Ptr,
        *mut VARIANT,
        *mut VARIANT,
        i32,
        *mut i32,
        i32,
        Out,
    ) -> HRESULT,
}
#[repr(C)]
struct Browser {
    base: IUnknown_Vtbl,
    unused: [usize; 12],
    query_active_shell_view: Getter,
}
#[repr(C)]
struct View {
    base: IUnknown_Vtbl,
    unused: [usize; 12],
    get_item_object: unsafe extern "system" fn(Ptr, u32, *const GUID, Out) -> HRESULT,
}
#[repr(C)]
struct Folder {
    base: IUnknown_Vtbl,
    dispatch: [usize; 4],
    get_application: Getter,
}
#[repr(C)]
struct Shell {
    base: IUnknown_Vtbl,
    unused: [usize; 38],
    toggle_desktop: unsafe extern "system" fn(Ptr) -> HRESULT,
}
const _: () = {
    let p = size_of::<usize>();
    assert!(std::mem::offset_of!(Windows, find_window_sw) == 15 * p);
    assert!(std::mem::offset_of!(Browser, query_active_shell_view) == 15 * p);
    assert!(std::mem::offset_of!(View, get_item_object) == 15 * p);
    assert!(std::mem::offset_of!(Folder, get_application) == 7 * p);
    assert!(std::mem::offset_of!(Shell, toggle_desktop) == 41 * p);
};

// Each value owns exactly one interface reference on the caller's STA.
struct Interface<T>(*mut *const T);

impl<T> Interface<T> {
    fn ptr(&self) -> Ptr {
        self.0.cast()
    }

    fn table(&self) -> &T {
        // SAFETY: acquire pairs the output with its precise vtable prefix.
        unsafe { &**self.0 }
    }

    /// The callback must return an owned interface of type T on success.
    unsafe fn acquire(
        stage: &'static str,
        call: impl FnOnce(Out) -> HRESULT,
    ) -> Result<Self, Error> {
        let mut raw = null_mut();
        let hr = call(&mut raw);
        if hr != S_OK || raw.is_null() {
            return Err(Error::Explorer(stage, hr));
        }
        Ok(Self(raw.cast()))
    }
}

impl<T> Drop for Interface<T> {
    fn drop(&mut self) {
        // SAFETY: every COM vtable starts with IUnknown, including IDispatch.
        unsafe {
            ((**self.0.cast::<*const IUnknown_Vtbl>()).Release)(self.ptr());
        }
    }
}

pub(super) struct Automation(Interface<Shell>);

impl Automation {
    /// The caller keeps the STA alive through Drop. No folder items, names
    /// or other applications' windows are enumerated.
    pub(super) fn bind() -> Result<Self, Error> {
        // SAFETY: each SDK call specifies its output IID or has a fixed
        // return interface. Both input variants contain only scalar data.
        unsafe {
            let windows = Interface::<Windows>::acquire("ShellWindows", |out| {
                CoCreateInstance(
                    &ShellWindows,
                    null_mut(),
                    CLSCTX_LOCAL_SERVER,
                    &WINDOWS,
                    out,
                )
            })?;
            let mut location = VARIANT::default();
            location.Anonymous.Anonymous.vt = VT_I4;
            location.Anonymous.Anonymous.Anonymous.lVal = CSIDL_DESKTOP as i32;
            let mut empty = VARIANT::default();
            let mut hwnd = 0;
            let dispatch = Interface::<IUnknown_Vtbl>::acquire("FindWindowSW", |out| {
                (windows.table().find_window_sw)(
                    windows.ptr(),
                    &mut location,
                    &mut empty,
                    SWC_DESKTOP,
                    &mut hwnd,
                    SWFO_NEEDDISPATCH,
                    out,
                )
            })?;
            let browser = Interface::<Browser>::acquire("ShellBrowser", |out| {
                IUnknown_QueryService(dispatch.ptr(), &SID_STopLevelBrowser, &BROWSER, out)
            })?;
            let view = Interface::<View>::acquire("ActiveView", |out| {
                (browser.table().query_active_shell_view)(browser.ptr(), out)
            })?;
            let background = Interface::<IUnknown_Vtbl>::acquire("Background", |out| {
                (view.table().get_item_object)(view.ptr(), SVGIO_BACKGROUND as u32, &DISPATCH, out)
            })?;
            let folder = Interface::<Folder>::acquire("FolderView", |out| {
                (background.table().QueryInterface)(background.ptr(), &FOLDER, out)
            })?;
            let app = Interface::<IUnknown_Vtbl>::acquire("Application", |out| {
                (folder.table().get_application)(folder.ptr(), out)
            })?;
            Interface::<Shell>::acquire("ShellDispatch4", |out| {
                (app.table().QueryInterface)(app.ptr(), &SHELL, out)
            })
            .map(Self)
        }
    }

    pub(super) fn toggle(&self) -> HRESULT {
        // SAFETY: this is the IShellDispatch4 returned by QueryInterface.
        unsafe { (self.0.table().toggle_desktop)(self.0.ptr()) }
    }
}

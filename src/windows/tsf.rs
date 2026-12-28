//! Read two compartments and the focused edit thread's own TSF mode item.
//! No activation, subscriptions or writes. Only the DLL handle spans samples.
use super::{ime_guide::Indicator, ime_icon};
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE, S_OK, SysFreeString, SysStringLen},
        System::{
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Variant::{VARIANT, VT_I4, VariantClear},
        },
        UI::{
            TextServices::{
                GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION,
                GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, GUID_LBI_INPUTMODE,
            },
            WindowsAndMessaging::{DestroyIcon, HICON},
        },
    },
    core::{BSTR, GUID, HRESULT, IUnknown_Vtbl},
    w,
};

type GetThreadMgr = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
const IID_COMPARTMENT_MGR: GUID = GUID::from_u128(0x7dcf57ac_18ad_438b_824d_979bffb74b7c);
const IID_ITEM_MGR: GUID = GUID::from_u128(0xba468c55_9956_4fb1_a59d_52a7dd7cc6aa);
const IID_ITEM_BUTTON: GUID = GUID::from_u128(0x28c7f1d0_de25_11d2_afdd_00105a2799b5);

// windows-sys exposes the GUIDs but not the COM interfaces. These are
// the msctf.h and ctfutb.h vtable prefixes up to the last method used.
#[repr(C)]
struct CompartmentMgr {
    base: IUnknown_Vtbl,
    get_compartment:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct Compartment {
    base: IUnknown_Vtbl,
    _set_value: unsafe extern "system" fn(*mut c_void, u32, *const VARIANT) -> HRESULT,
    get_value: unsafe extern "system" fn(*mut c_void, *mut VARIANT) -> HRESULT,
}

#[repr(C)]
struct ItemMgr {
    base: IUnknown_Vtbl,
    _enum_items: usize,
    get_item: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct ItemButton {
    base: IUnknown_Vtbl,
    // Pointer-sized slots for unused methods, including all mutating calls.
    _item: [usize; 4],   // GetInfo, GetStatus, Show, GetTooltipString
    _button: [usize; 3], // OnClick, InitMenu, OnMenuSelect
    get_icon: unsafe extern "system" fn(*mut c_void, *mut HICON) -> HRESULT,
    get_text: unsafe extern "system" fn(*mut c_void, *mut BSTR) -> HRESULT,
}

// One owned interface pointer. V denotes its vtable prefix.
struct Com<V>(*mut *const V);

impl<V> Com<V> {
    /// SAFETY: on S_OK, get must yield null or one owned reference with
    /// vtable prefix V starting with IUnknown. The DLL must outlive the ref.
    unsafe fn acquire(get: impl FnOnce(*mut *mut c_void) -> HRESULT) -> Option<Self> {
        let mut ptr = null_mut();
        if get(&mut ptr) == S_OK && !ptr.is_null() {
            Some(Self(ptr.cast()))
        } else {
            None
        }
    }

    fn table(&self) -> &V {
        // SAFETY: acquire established the vtable type and owns the reference.
        unsafe { &**self.0 }
    }
}

impl<V> Drop for Com<V> {
    fn drop(&mut self) {
        // SAFETY: all vtables start with IUnknown. Release once.
        unsafe { ((**self.0.cast::<*const IUnknown_Vtbl>()).Release)(self.0.cast()) };
    }
}

impl Com<IUnknown_Vtbl> {
    /// SAFETY: V must match the requested IID's vtable prefix.
    unsafe fn query<V>(&self, iid: &GUID) -> Option<Com<V>> {
        // SAFETY: QueryInterface returns one owned reference on success.
        unsafe { Com::acquire(|out| (self.table().QueryInterface)(self.0.cast(), iid, out)) }
    }
}

struct ButtonOutput {
    icon: HICON,
    text: BSTR,
}

impl Drop for ButtonOutput {
    fn drop(&mut self) {
        // SAFETY: GetIcon and GetText transfer these handles to the caller.
        unsafe {
            if !self.icon.is_null() {
                DestroyIcon(self.icon);
            }
            SysFreeString(self.text); // A null BSTR is allowed.
        }
    }
}

impl Com<ItemButton> {
    fn sample(&self) -> Indicator {
        let mut output = ButtonOutput {
            icon: null_mut(),
            text: null(),
        };
        // SAFETY: the item is queried on its own thread. Borrow each output
        // only on success and only while the owning guard is alive.
        unsafe {
            let icon = if (self.table().get_icon)(self.0.cast(), &mut output.icon) == S_OK
                && !output.icon.is_null()
            {
                ime_icon::fingerprint(output.icon)
            } else {
                None
            };
            let text = if (self.table().get_text)(self.0.cast(), &mut output.text) == S_OK
                && !output.text.is_null()
                && let len @ 1..=32 = SysStringLen(output.text)
            {
                std::slice::from_raw_parts(output.text, len as usize)
            } else {
                &[]
            };
            Indicator::button(text, icon)
        }
    }
}

impl Com<CompartmentMgr> {
    fn compartment(&self, id: &GUID) -> Option<Com<Compartment>> {
        // SAFETY: GetCompartment returns ITfCompartment on this UI thread.
        unsafe { Com::acquire(|out| (self.table().get_compartment)(self.0.cast(), id, out)) }
    }
}

impl Com<Compartment> {
    fn value(&self) -> Option<u32> {
        let mut value = VARIANT::default();
        // SAFETY: start with VT_EMPTY, inspect only a successful VT_I4
        // result and clear any returned value, even for an unexpected type.
        unsafe {
            let hr = (self.table().get_value)(self.0.cast(), &mut value);
            let data = if hr == S_OK && value.Anonymous.Anonymous.vt == VT_I4 {
                Some(value.Anonymous.Anonymous.Anonymous.lVal as u32)
            } else {
                None
            };
            if VariantClear(&mut value) == S_OK {
                data
            } else {
                None
            }
        }
    }
}

pub(super) struct Reader {
    module: HMODULE,
    get_manager: GetThreadMgr,
}

impl Reader {
    pub(super) fn new() -> Option<Self> {
        // SAFETY: resolve the documented TF_GetThreadMgr export only from
        // system msctf.dll. The module stays loaded through the last call.
        unsafe {
            let module = LoadLibraryExW(w!("msctf.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if module.is_null() {
                return None;
            }
            let Some(export) = GetProcAddress(module, c"TF_GetThreadMgr".as_ptr().cast()) else {
                FreeLibrary(module);
                return None;
            };
            let get_manager =
                std::mem::transmute::<unsafe extern "system" fn() -> isize, GetThreadMgr>(export);
            Some(Self {
                module,
                get_manager,
            })
        }
    }

    fn thread(&self) -> Option<Com<IUnknown_Vtbl>> {
        // SAFETY: TF_GetThreadMgr can return S_OK with a null manager.
        // Reacquire on each refresh in case TSF attached after focus.
        unsafe { Com::acquire(|out| (self.get_manager)(out)) }
    }

    pub(super) fn indicator(&self) -> Indicator {
        // SAFETY: each IID matches its vtable prefix. GetItem returns the
        // ITfLangBarItem IUnknown prefix. Never enumerate unrelated items.
        let item = unsafe {
            self.thread()
                .and_then(|thread| thread.query::<ItemMgr>(&IID_ITEM_MGR))
                .and_then(|mgr| {
                    Com::<IUnknown_Vtbl>::acquire(|out| {
                        (mgr.table().get_item)(mgr.0.cast(), &GUID_LBI_INPUTMODE, out)
                    })
                })
        };
        let Some(item) = item else {
            return Indicator::missing();
        };
        // SAFETY: only an ITfLangBarItemButton supports GetIcon and GetText.
        unsafe { item.query::<ItemButton>(&IID_ITEM_BUTTON) }
            .map_or_else(Indicator::item, |button| button.sample())
    }

    pub(super) fn read(&self) -> (Option<bool>, Option<u32>) {
        let Some(thread) = self.thread() else {
            return (None, None);
        };
        // SAFETY: query for exactly the interface whose prefix is above.
        let manager = unsafe { thread.query::<CompartmentMgr>(&IID_COMPARTMENT_MGR) };
        let Some(manager) = manager else {
            return (None, None);
        };
        let open = manager.compartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE);
        let mode = manager.compartment(&GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION);
        let sample = || {
            (
                open.as_ref().and_then(Com::value).map(|v| v != 0),
                mode.as_ref().and_then(Com::value),
            )
        };
        // The flags can change separately. Require two matching observations
        // without spinning or interpreting an empty compartment as zero.
        let mut previous = sample();
        for _ in 0..2 {
            let current = sample();
            if previous == current {
                return current;
            }
            previous = current;
        }
        (None, None)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: all COM references are scoped to individual samples.
        unsafe { FreeLibrary(self.module) };
    }
}

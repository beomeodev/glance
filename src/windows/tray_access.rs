//! Scoped UI Automation queries. Only the user-pointed tray icon reads labels.
//! The Terminal probe reads focus and selection. The standalone desktop trial
//! and the pilot look up a single button by class within the taskbar.
use crate::lights::Language;
use std::{
    hash::{BuildHasher, RandomState},
    sync::OnceLock,
};

#[cfg(windows)]
mod notify;
#[cfg(windows)]
pub(super) use native::pane::PaneProbe;
#[cfg(windows)]
pub(super) use native::show_desktop::{DesktopButton, invoke_desktop};
#[cfg(windows)]
pub(super) use native::{Failure, Info, Subscription, inspect, subscribe};

// This ID is shared by several notification icons. A match alone says
// nothing about the input language. Never search all matching siblings.
fn tray_id(id: &[u16]) -> bool {
    id.iter().copied().eq("SystemTrayIcon".encode_utf16())
}

fn label(text: &[u16]) -> Language {
    // Later lines often contain instructions for switching to another
    // language. Layout or provider names are not a statement of mode.
    let first = text
        .split(|c| matches!(c, 10 | 13))
        .next()
        .unwrap_or_default();
    let matches = |expected: &str| first.iter().copied().eq(expected.encode_utf16());
    if [
        "한",
        "가",
        "한글",
        "한글 모드",
        "Hangul",
        "Hangul mode",
        "Hangul Mode",
    ]
    .into_iter()
    .any(matches)
    {
        Language::Korean
    } else if [
        "A",
        "영문",
        "영문 모드",
        "영어",
        "영어 모드",
        "English",
        "Alphanumeric",
        "Alphanumeric mode",
        "Alphanumeric Mode",
    ]
    .into_iter()
    .any(matches)
    {
        Language::English
    } else {
        Language::Unknown
    }
}

fn metadata(name: &[u16], help: &[u16]) -> (Language, Option<u64>) {
    use Language::Unknown;
    let language = match (label(name), label(help)) {
        (Unknown, other) | (other, Unknown) => other,
        (a, b) if a == b => a,
        _ => return (Unknown, None),
    };
    // A process-local comparison only. No stable identifier across runs.
    static SEED: OnceLock<RandomState> = OnceLock::new();
    let token = (!name.is_empty() || !help.is_empty())
        .then(|| SEED.get_or_init(RandomState::new).hash_one((name, help)));
    (language, token)
}

fn contains([left, top, right, bottom]: [i32; 4], [x, y]: [i32; 2]) -> bool {
    (8..=192).contains(&right.saturating_sub(left))
        && (8..=208).contains(&bottom.saturating_sub(top))
        && (left..right).contains(&x)
        && (top..bottom).contains(&y)
}

#[cfg(windows)]
#[path = "tray_access"]
mod native {
    pub(super) mod pane;
    pub(super) mod show_desktop;

    use super::{Language, contains, metadata, notify, tray_id};
    use std::{
        ffi::c_void,
        ptr::{null, null_mut},
        sync::mpsc::SyncSender,
        time::Instant,
    };
    use windows_sys::{
        Win32::{
            Foundation::{HWND, POINT, RECT, S_OK, SysFreeString, SysStringByteLen},
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            System::Variant::VARIANT,
        },
        core::{BSTR, GUID, HRESULT, IUnknown_Vtbl},
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Failure {
        Apartment,
        Automation,
        Element,
        Process,
        NotTrayIcon,
        Offscreen,
        Bounds,
    }

    #[derive(Clone, Copy)]
    pub(in crate::windows) struct Info {
        pub(in crate::windows) bounds: RECT,
        pub(in crate::windows) label: Language,
        pub(in crate::windows) token: Option<u64>,
    }

    // uiautomationclient.h, including the three initial IUnknown slots.
    // windows-sys has no typed bindings for these COM vtables.
    const CLSID_CLIENT: GUID = GUID::from_u128(0xff48dba4_60ef_4201_aa87_54103eef594e);
    const IID_CLIENT: GUID = GUID::from_u128(0x30cbe57d_d9d0_452a_ab13_7ac5ac4825ee);
    type Ptr = *mut c_void;
    type TextGetter = unsafe extern "system" fn(Ptr, *mut BSTR) -> HRESULT;

    #[repr(C)]
    struct Client {
        base: IUnknown_Vtbl,
        compare: unsafe extern "system" fn(Ptr, Ptr, Ptr, *mut i32) -> HRESULT,
        _skip4: [usize; 2],
        handle: unsafe extern "system" fn(Ptr, HWND, *mut Ptr) -> HRESULT,
        point: unsafe extern "system" fn(Ptr, POINT, *mut Ptr) -> HRESULT,
        focused: unsafe extern "system" fn(Ptr, *mut Ptr) -> HRESULT,
        _skip9: [usize; 7],
        raw_walker: unsafe extern "system" fn(Ptr, *mut Ptr) -> HRESULT,
        _skip17: [usize; 6],
        condition: unsafe extern "system" fn(Ptr, i32, VARIANT, *mut Ptr) -> HRESULT,
        _skip24: [usize; 10],
        // Slots 34 and 36. NativeArray takes PROPERTYID*, not a SAFEARRAY.
        add: unsafe extern "system" fn(Ptr, Ptr, i32, Ptr, Ptr, *mut i32, i32) -> HRESULT,
        _safe_array: usize,
        remove: unsafe extern "system" fn(Ptr, Ptr, Ptr) -> HRESULT,
    }

    const _: () = {
        let slot = size_of::<usize>();
        assert!(std::mem::offset_of!(Client, compare) == 3 * slot);
        assert!(std::mem::offset_of!(Client, handle) == 6 * slot);
        assert!(std::mem::offset_of!(Client, focused) == 8 * slot);
        assert!(std::mem::offset_of!(Client, raw_walker) == 16 * slot);
        assert!(std::mem::offset_of!(Client, condition) == 23 * slot);
        assert!(std::mem::offset_of!(Client, add) == 34 * slot);
        assert!(std::mem::offset_of!(Client, remove) == 36 * slot);
        assert!(std::mem::offset_of!(Element, find_all) == 6 * slot);
        assert!(std::mem::offset_of!(Element, pattern_as) == 14 * slot);
        assert!(std::mem::offset_of!(Element, pid) == 20 * slot);
        assert!(std::mem::offset_of!(Element, control_type) == 21 * slot);
        assert!(std::mem::offset_of!(Element, has_focus) == 26 * slot);
        assert!(std::mem::offset_of!(Element, enabled) == 28 * slot);
        assert!(std::mem::offset_of!(Element, id) == 29 * slot);
        assert!(std::mem::offset_of!(Element, class) == 30 * slot);
        assert!(std::mem::offset_of!(Element, offscreen) == 38 * slot);
        assert!(std::mem::offset_of!(Element, rect) == 43 * slot);
    };

    #[repr(C)]
    struct Walker {
        base: IUnknown_Vtbl,
        parent: unsafe extern "system" fn(Ptr, Ptr, *mut Ptr) -> HRESULT,
        first_child: unsafe extern "system" fn(Ptr, Ptr, *mut Ptr) -> HRESULT,
        _last_child: usize,
        next_sibling: unsafe extern "system" fn(Ptr, Ptr, *mut Ptr) -> HRESULT,
    }

    const _: () = {
        let slot = size_of::<usize>();
        assert!(std::mem::offset_of!(Walker, first_child) == 4 * slot);
        assert!(std::mem::offset_of!(Walker, next_sibling) == 6 * slot);
    };

    #[repr(C)]
    struct Element {
        base: IUnknown_Vtbl,
        _skip3: [usize; 3],
        find_all: unsafe extern "system" fn(Ptr, i32, Ptr, *mut Ptr) -> HRESULT,
        _skip7: [usize; 7],
        pattern_as: unsafe extern "system" fn(Ptr, i32, *const GUID, *mut Ptr) -> HRESULT,
        _skip15: [usize; 5],
        pid: unsafe extern "system" fn(Ptr, *mut i32) -> HRESULT,
        control_type: unsafe extern "system" fn(Ptr, *mut i32) -> HRESULT,
        _localized_type: usize,
        name: TextGetter,
        _skip24: [usize; 2],
        has_focus: unsafe extern "system" fn(Ptr, *mut i32) -> HRESULT,
        _focusable: usize,
        enabled: unsafe extern "system" fn(Ptr, *mut i32) -> HRESULT,
        id: TextGetter,
        class: TextGetter,
        help: TextGetter,
        _skip32: [usize; 6],
        offscreen: unsafe extern "system" fn(Ptr, *mut i32) -> HRESULT,
        _skip39: [usize; 4],
        rect: unsafe extern "system" fn(Ptr, *mut RECT) -> HRESULT,
    }

    struct Com<T>(*mut *const T);

    impl<T> Com<T> {
        /// SAFETY: success must transfer one owned COM interface with
        /// vtable prefix T and IUnknown at offset zero.
        unsafe fn get(call: impl FnOnce(*mut Ptr) -> HRESULT) -> Option<Self> {
            let mut result = null_mut();
            (call(&mut result) == S_OK && !result.is_null()).then(|| Self(result.cast()))
        }

        fn table(&self) -> &T {
            // SAFETY: the owned interface keeps this vtable alive.
            unsafe { &**self.0 }
        }
    }

    impl<T> Drop for Com<T> {
        fn drop(&mut self) {
            // SAFETY: all COM interfaces begin with IUnknown.
            unsafe { ((**self.0.cast::<*const IUnknown_Vtbl>()).Release)(self.0.cast()) };
        }
    }

    struct Text(BSTR);
    impl Drop for Text {
        fn drop(&mut self) {
            // SAFETY: the getter transferred the BSTR, or it is null.
            unsafe { SysFreeString(self.0) }
        }
    }

    impl Text {
        fn units(&self) -> Option<&[u16]> {
            // SAFETY: inspect only the returned BSTR before Drop. Null
            // represents an empty string. Ignore oversized or odd lengths.
            unsafe {
                let bytes = SysStringByteLen(self.0);
                let data = match bytes {
                    0 => &[],
                    2..=1024 if bytes % 2 == 0 => {
                        std::slice::from_raw_parts(self.0, (bytes / 2) as usize)
                    }
                    _ => return None,
                };
                (!data.contains(&0)).then_some(data)
            }
        }
    }

    impl Com<Element> {
        fn text(&self, get: TextGetter) -> Option<Text> {
            let mut text = Text(null());
            // SAFETY: only BSTR getters from this Element's vtable are used.
            (unsafe { get(self.0.cast(), &mut text.0) } == S_OK).then_some(text)
        }

        fn verify_pid(&self, expected: u32) -> Result<(), Failure> {
            let mut pid = 0;
            // SAFETY: local output, live element from the current MTA.
            if unsafe { (self.table().pid)(self.0.cast(), &mut pid) } != S_OK
                || pid == 0
                || pid as u32 != expected
            {
                return Err(Failure::Process);
            }
            Ok(())
        }

        fn visible_bounds(&self) -> Result<RECT, Failure> {
            let mut offscreen = 1;
            let mut bounds = RECT::default();
            // SAFETY: current properties have out parameters of type BOOL and RECT.
            unsafe {
                if (self.table().offscreen)(self.0.cast(), &mut offscreen) != S_OK || offscreen != 0
                {
                    return Err(Failure::Offscreen);
                }
                if (self.table().rect)(self.0.cast(), &mut bounds) != S_OK
                    || bounds.right <= bounds.left
                    || bounds.bottom <= bounds.top
                {
                    return Err(Failure::Bounds);
                }
            }
            Ok(bounds)
        }

        fn bounds(&self, point: POINT) -> Result<RECT, Failure> {
            let bounds = self.visible_bounds()?;
            contains(
                [bounds.left, bounds.top, bounds.right, bounds.bottom],
                [point.x, point.y],
            )
            .then_some(bounds)
            .ok_or(Failure::Bounds)
        }

        fn info(&self, bounds: RECT) -> Info {
            let name = self.text(self.table().name);
            let help = self.text(self.table().help);
            let (label, token) = match (
                name.as_ref().and_then(Text::units),
                help.as_ref().and_then(Text::units),
            ) {
                (Some(name), Some(help)) => metadata(name, help),
                _ => (Language::Unknown, None),
            };
            Info {
                bounds,
                label,
                token,
            }
        }
    }

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: balance S_OK or S_FALSE after all interfaces are released.
            unsafe { CoUninitialize() }
        }
    }

    // Keep this exact element and client through unregistration. Raw COM
    // pointers prevent moving them to another thread. Drop the apartment last.
    struct Selection {
        element: Com<Element>,
        client: Com<Client>,
        bounds: RECT,
        _apartment: Apartment,
    }

    fn automation() -> Result<(Apartment, Com<Client>), Failure> {
        // SAFETY: this worker owns the apartment guard until the last release.
        if unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED as u32) } < 0 {
            return Err(Failure::Apartment);
        }
        let apartment = Apartment;
        // SAFETY: CoCreateInstance requests the IUIAutomation interface.
        let client = unsafe {
            Com::<Client>::get(|out| {
                CoCreateInstance(
                    &CLSID_CLIENT,
                    null_mut(),
                    CLSCTX_INPROC_SERVER,
                    &IID_CLIENT,
                    out,
                )
            })
            .ok_or(Failure::Automation)?
        };
        Ok((apartment, client))
    }

    /// The caller has checked the physical point is in the visible Explorer
    /// taskbar. Run on a worker with no windows. UIA may block its caller.
    fn select(point: POINT, explorer_pid: u32) -> Result<Selection, Failure> {
        let (apartment, client) = automation()?;
        // SAFETY: ElementFromPoint returns an owned IUIAutomationElement.
        let mut element = unsafe {
            Com::<Element>::get(|out| (client.table().point)(client.0.cast(), point, out))
                .ok_or(Failure::Element)?
        };
        let mut walker = None;
        for depth in 0..=4 {
            element.verify_pid(explorer_pid)?;
            if element
                .text(element.table().id)
                .as_ref()
                .and_then(Text::units)
                .is_some_and(tray_id)
            {
                let bounds = element.bounds(point)?;
                return Ok(Selection {
                    element,
                    client,
                    bounds,
                    _apartment: apartment,
                });
            }
            if depth == 4 {
                break;
            }
            // SAFETY: the walker and current element belong to this apartment.
            // Only ascend a bounded path. No siblings or desktop tree search.
            unsafe {
                if walker.is_none() {
                    walker =
                        Com::<Walker>::get(|out| (client.table().raw_walker)(client.0.cast(), out));
                }
                let walker = walker.as_ref().ok_or(Failure::Automation)?;
                element =
                    Com::get(|out| (walker.table().parent)(walker.0.cast(), element.0.cast(), out))
                        .ok_or(Failure::NotTrayIcon)?;
            }
        }
        Err(Failure::NotTrayIcon)
    }

    pub(in crate::windows) fn inspect(point: POINT, explorer_pid: u32) -> Result<Info, Failure> {
        let selected = select(point, explorer_pid)?;
        let info = selected.element.info(selected.bounds);
        selected.element.verify_pid(explorer_pid)?;
        Ok(info)
    }

    #[must_use = "dropping this guard removes the property listener"]
    pub(in crate::windows) struct Subscription {
        sink: notify::Sink,
        selected: Selection,
    }

    pub(in crate::windows) fn subscribe(
        point: POINT,
        explorer_pid: u32,
        wake: SyncSender<Instant>,
    ) -> Option<Subscription> {
        const TREE_SCOPE_ELEMENT: i32 = 1;
        let selected = select(point, explorer_pid).ok()?;
        selected.element.verify_pid(explorer_pid).ok()?;
        let sink = notify::Sink::new(wake);
        let mut properties = notify::PROPERTIES;
        let client = &selected.client;
        // SAFETY: use this one validated tray icon with no descendants or
        // cache request. The input array is valid for the registration call.
        let status = unsafe {
            (client.table().add)(
                client.0.cast(),
                selected.element.0.cast(),
                TREE_SCOPE_ELEMENT,
                null_mut(),
                sink.ptr(),
                properties.as_mut_ptr(),
                properties.len() as i32,
            )
        };
        if status != S_OK {
            return None;
        }
        sink.enable(true);
        Some(Subscription { sink, selected })
    }

    impl Drop for Subscription {
        fn drop(&mut self) {
            self.sink.enable(false);
            let client = &self.selected.client;
            // SAFETY: same MTA worker, same live client, element and sink.
            // Even if removal fails, outstanding UIA references own an
            // inert handler until their last Release. Never block HID here.
            unsafe {
                (client.table().remove)(
                    client.0.cast(),
                    self.selected.element.0.cast(),
                    self.sink.ptr(),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn only_exact_mode_labels_count_and_conflicts_discard_the_token() {
        use Language::{English, Korean, Unknown};
        for (text, expected) in [
            ("한", Korean),
            ("가", Korean),
            ("A", English),
            ("한글 모드\r\n영문으로 전환", Korean),
            ("Alphanumeric", English),
            ("한국어", Unknown),
            ("한국어 - 날개셋", Unknown),
            ("한/영 전환", Unknown),
            ("입력기\nA", Unknown),
            ("Alpha", Unknown),
        ] {
            assert_eq!(metadata(&utf(text), &[]).0, expected);
        }
        assert_eq!(metadata(&[], &utf("한")).0, Korean);
        assert_eq!(metadata(&utf("한"), &utf("A")), (Unknown, None));
        assert_eq!(metadata(&[], &[]), (Unknown, None));
    }

    #[test]
    fn opaque_metadata_is_for_equality_only() {
        let a = metadata(&utf("mode 1"), &utf("help"));
        assert_eq!(a.0, Language::Unknown);
        assert!(a.1.is_some());
        assert_eq!(a, metadata(&utf("mode 1"), &utf("help")));
        assert_ne!(a, metadata(&utf("mode 2"), &utf("help")));
        assert_ne!(a, metadata(&utf("mode 1"), &utf("other help")));
    }

    #[test]
    fn reject_partial_ids_and_off_point_or_oversized_elements() {
        assert!(tray_id(&utf("SystemTrayIcon")));
        assert!(!tray_id(&utf("SystemTrayIcon2")));
        assert!(!tray_id(&utf("SystemTray.IconView")));
        assert!(contains([-48, 10, -16, 60], [-48, 10]));
        assert!(!contains([-48, 10, -16, 60], [-16, 40]));
        assert!(!contains([10, 10, 42, 60], [30, 60]));
        assert!(!contains([10, 10, 11, 60], [10, 10]));
        assert!(!contains([i32::MIN, 10, i32::MAX, 60], [0, 20]));
    }
}

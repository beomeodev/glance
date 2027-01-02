//! Windows 11 exposes Show Desktop as an Explorer XAML button. Its class
//! is a convention, so an absent or changed button ends the request.
use super::{
    Apartment, Client, Com, Element, Failure, GUID, HRESULT, HWND, IUnknown_Vtbl, Ptr, S_OK, Text,
    VARIANT, automation,
};
use windows_sys::{
    Win32::{
        Foundation::SysAllocString,
        System::Variant::VT_BSTR,
        UI::Accessibility::{
            TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_ClassNamePropertyId,
            UIA_InvokePatternId, UIA_TogglePatternId,
        },
    },
    w,
};

// uiautomationclient.h. Query Toggle support only for diagnostics.
const IID_INVOKE: GUID = GUID::from_u128(0xfb377fbe_8ea6_46d5_9c73_6499642d3059);
const IID_TOGGLE: GUID = GUID::from_u128(0x94cf8058_9b8d_4ab9_8bfd_4cd0a33c8c70);

#[repr(C)]
struct Elements {
    base: IUnknown_Vtbl,
    length: unsafe extern "system" fn(Ptr, *mut i32) -> HRESULT,
    at: unsafe extern "system" fn(Ptr, i32, *mut Ptr) -> HRESULT,
}

#[repr(C)]
struct Invoke {
    base: IUnknown_Vtbl,
    invoke: unsafe extern "system" fn(Ptr) -> HRESULT,
}

const _: () = {
    let slot = size_of::<usize>();
    assert!(std::mem::offset_of!(Elements, length) == 3 * slot);
    assert!(std::mem::offset_of!(Elements, at) == 4 * slot);
    assert!(std::mem::offset_of!(Invoke, invoke) == 3 * slot);
};

fn find_button(client: &Com<Client>, root: &Com<Element>) -> Result<Com<Element>, &'static str> {
    // SAFETY: SysAllocString copies the terminated literal. Text owns the
    // BSTR through creation of the condition. The input VARIANT borrows it.
    let class = Text(unsafe { SysAllocString(w!("SystemTray.ShowDesktopButton")) });
    if class.0.is_null() {
        return Err("ClassAlloc");
    }
    let mut value = VARIANT::default();
    // SAFETY: FindAll returns an IUIAutomationElementArray scoped to the
    // taskbar. GetElement transfers one owned IUIAutomationElement.
    let button = unsafe {
        value.Anonymous.Anonymous.vt = VT_BSTR;
        value.Anonymous.Anonymous.Anonymous.bstrVal = class.0;
        let condition = Com::<IUnknown_Vtbl>::get(|out| {
            (client.table().condition)(client.0.cast(), UIA_ClassNamePropertyId, value, out)
        })
        .ok_or("ClassCondition")?;
        let results = Com::<Elements>::get(|out| {
            (root.table().find_all)(
                root.0.cast(),
                TreeScope_Descendants,
                condition.0.cast(),
                out,
            )
        })
        .ok_or("FindButton")?;
        let mut count = -1;
        if (results.table().length)(results.0.cast(), &mut count) != S_OK || count < 0 {
            return Err("ButtonCount");
        }
        match count {
            0 => return Err("NoButton"),
            1 => Com::<Element>::get(|out| (results.table().at)(results.0.cast(), 0, out))
                .ok_or("Button")?,
            _ => return Err("MultipleButtons"),
        }
    };
    let current = button.text(button.table().class).ok_or("ButtonClass")?;
    if current.units().ok_or("ButtonClass")? != class.units().ok_or("ClassAlloc")? {
        return Err("ButtonClass");
    }
    Ok(button)
}

fn invoke_pattern(button: &Com<Element>) -> Result<Com<Invoke>, &'static str> {
    // SAFETY: request the exact pattern IID. The Toggle probe uses only
    // IUnknown::Release and never changes the button's state.
    unsafe {
        let get = button.table().pattern_as;
        let ptr = button.0.cast();
        if let Some(pattern) = Com::get(|out| get(ptr, UIA_InvokePatternId, &IID_INVOKE, out)) {
            Ok(pattern)
        } else if Com::<IUnknown_Vtbl>::get(|out| get(ptr, UIA_TogglePatternId, &IID_TOGGLE, out))
            .is_some()
        {
            Err("ToggleOnly")
        } else {
            Err("NoInvoke")
        }
    }
}

/// Keep only a UIA client and the original taskbar identity on the windowless
/// worker. The raw interface is thread-bound. Drop it before leaving the MTA.
pub(in crate::windows) struct DesktopButton {
    client: Com<Client>,
    taskbar: HWND,
    pid: u32,
    _apartment: Apartment,
}

impl DesktopButton {
    fn connect(taskbar: HWND, pid: u32) -> Result<Self, &'static str> {
        if taskbar.is_null() || pid == 0 {
            return Err("Taskbar");
        }
        let (apartment, client) = automation().map_err(|failure| match failure {
            Failure::Apartment => "Apartment",
            _ => "Automation",
        })?;
        Ok(Self {
            client,
            taskbar,
            pid,
            _apartment: apartment,
        })
    }

    /// Verify availability before pilot device control. Discard the pattern
    /// without invoking it, even when a matching button is found.
    pub(in crate::windows) fn open(taskbar: HWND, pid: u32) -> Result<Self, &'static str> {
        let button = Self::connect(taskbar, pid)?;
        button.resolve()?;
        Ok(button)
    }

    fn resolve(&self) -> Result<Com<Invoke>, &'static str> {
        let client = &self.client;
        let taskbar = self.taskbar;
        let pid = self.pid;
        // SAFETY: ElementFromHandle returns an owned IUIAutomationElement.
        let root = unsafe {
            Com::<Element>::get(|out| (client.table().handle)(client.0.cast(), taskbar, out))
        }
        .ok_or("TaskbarElement")?;
        root.verify_pid(pid).map_err(|_| "TaskbarProcess")?;
        let button = find_button(client, &root)?;
        button.verify_pid(pid).map_err(|_| "ButtonProcess")?;
        let mut kind = 0;
        let mut enabled = 0;
        // SAFETY: current property getters write CONTROLTYPEID and BOOL.
        unsafe {
            if (button.table().control_type)(button.0.cast(), &mut kind) != S_OK
                || kind != UIA_ButtonControlTypeId
            {
                return Err("ButtonType");
            }
            if (button.table().enabled)(button.0.cast(), &mut enabled) != S_OK || enabled == 0 {
                return Err("Disabled");
            }
        }
        button.visible_bounds().map_err(|failure| match failure {
            Failure::Offscreen => "Offscreen",
            _ => "Bounds",
        })?;
        invoke_pattern(&button)
    }

    /// Resolve anew for every request. Recheck cancellation, shell identity
    /// and foreground in live after all UIA queries. Ok carries the HRESULT
    /// of the single invocation, regardless of its effect.
    pub(in crate::windows) fn invoke(
        &self,
        live: impl FnOnce() -> bool,
    ) -> Result<i32, &'static str> {
        let pattern = self.resolve()?;
        if !live() {
            return Err("Cancelled");
        }
        // SAFETY: the owned IUIAutomationInvokePattern is still in its MTA.
        Ok(unsafe { (pattern.table().invoke)(pattern.0.cast()) })
    }
}

/// The standalone trial performs exactly one lookup on each new worker.
pub(in crate::windows) fn invoke_desktop(
    taskbar: HWND,
    pid: u32,
    live: impl FnOnce() -> bool,
) -> Result<i32, &'static str> {
    DesktopButton::connect(taskbar, pid)?.invoke(live)
}

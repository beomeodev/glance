//! One MTA worker, three explicit samples. Compare opaque UIA elements only.
//! A matching group is a diagnostic observation and cannot authorize a shell.
use super::{Apartment, Client, Com, Element, HWND, S_OK, Walker, automation};

pub(in crate::windows) struct PaneProbe {
    bound: Option<(HWND, u32)>,
    groups: Vec<Com<Element>>,
    walker: Com<Walker>,
    client: Com<Client>,
    // All interface references must be released before CoUninitialize.
    _apartment: Apartment,
}

impl PaneProbe {
    pub(in crate::windows) fn new() -> Option<Self> {
        let (apartment, client) = automation().ok()?;
        // SAFETY: get_RawViewWalker transfers an IUIAutomationTreeWalker.
        let walker = unsafe { Com::get(|out| (client.table().raw_walker)(client.0.cast(), out))? };
        Some(Self {
            bound: None,
            groups: Vec::with_capacity(3),
            walker,
            client,
            _apartment: apartment,
        })
    }

    fn focused(&self, pid: u32) -> Result<Com<Element>, &'static str> {
        let client = &self.client;
        // SAFETY: GetFocusedElement returns an owned IUIAutomationElement.
        let element =
            unsafe { Com::<Element>::get(|out| (client.table().focused)(client.0.cast(), out)) }
                .ok_or("Focus")?;
        element.verify_pid(pid).map_err(|_| "Process")?;
        let mut focused = 0;
        // SAFETY: get_CurrentHasKeyboardFocus takes a writable BOOL.
        if unsafe { (element.table().has_focus)(element.0.cast(), &mut focused) } != S_OK {
            return Err("FocusProperty");
        }
        if focused == 0 {
            return Err("NoFocus");
        }
        Ok(element)
    }

    fn same(&self, a: &Com<Element>, b: &Com<Element>) -> Result<bool, &'static str> {
        let mut equal = 0;
        // SAFETY: both elements are live on this MTA. CompareElements writes a BOOL.
        let hr = unsafe {
            (self.client.table().compare)(self.client.0.cast(), a.0.cast(), b.0.cast(), &mut equal)
        };
        (hr == S_OK).then_some(equal != 0).ok_or("Compare")
    }

    fn verify_root(&self, focus: &Com<Element>, root: HWND, pid: u32) -> Result<(), &'static str> {
        let client = &self.client;
        // SAFETY: ElementFromHandle returns an owned IUIAutomationElement.
        let window = unsafe {
            Com::<Element>::get(|out| (client.table().handle)(client.0.cast(), root, out))
        }
        .ok_or("Root")?;
        window.verify_pid(pid).map_err(|_| "RootProcess")?;
        let mut ancestor = None;
        for _ in 0..32 {
            let child = ancestor.as_ref().unwrap_or(focus);
            if self.same(child, &window)? {
                return Ok(());
            }
            // SAFETY: only walk parents of the current element on this MTA.
            // Stop at the requested window or the first foreign process.
            let parent = unsafe {
                Com::<Element>::get(|out| {
                    (self.walker.table().parent)(self.walker.0.cast(), child.0.cast(), out)
                })
            }
            .ok_or("Parent")?;
            parent.verify_pid(pid).map_err(|_| "ParentProcess")?;
            ancestor = Some(parent);
        }
        Err("Depth")
    }

    pub(in crate::windows) fn sample(
        &mut self,
        root: HWND,
        pid: u32,
    ) -> Result<(i32, u8), &'static str> {
        if root.is_null() || pid == 0 || self.bound.is_some_and(|b| b != (root, pid)) {
            return Err("Window");
        }
        let element = self.focused(pid)?;
        self.verify_root(&element, root, pid)?;
        let mut kind = 0;
        // SAFETY: get_CurrentControlType writes a numeric CONTROLTYPEID.
        if unsafe { (element.table().control_type)(element.0.cast(), &mut kind) } != S_OK
            || kind <= 0
        {
            return Err("ControlType");
        }
        let mut group = None;
        for (index, other) in self.groups.iter().enumerate() {
            if self.same(&element, other)? {
                group = Some(index + 1);
                break;
            }
        }
        if !self.same(&element, &self.focused(pid)?)? {
            return Err("FocusChanged");
        }
        let group = match group {
            Some(id) => id,
            None if self.groups.len() < 3 => {
                self.groups.push(element);
                self.groups.len()
            }
            None => return Err("Groups"),
        };
        self.bound = Some((root, pid));
        Ok((kind, group as u8))
    }
}

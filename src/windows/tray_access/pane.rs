//! One MTA worker, three explicit samples. Compare UIA focus and tab selection.
//! A matching group is a diagnostic observation and cannot authorize a shell.
use super::{
    Apartment, Client, Com, Element, GUID, HRESULT, HWND, IUnknown_Vtbl, Ptr, S_OK, VARIANT,
    Walker, automation,
};
use crate::pane_trial::{Scan, Tabs, selection};
mod scan;
use scan::{Binding, Candidate, Node};
use std::rc::Rc;
use windows_sys::Win32::{
    System::Variant::VT_I4,
    UI::Accessibility::{
        TreeScope_Descendants, UIA_ControlTypePropertyId, UIA_SelectionItemPatternId,
        UIA_SelectionPatternId, UIA_TabControlTypeId, UIA_TabItemControlTypeId,
    },
};

// uiautomationclient.h. Leave all methods that could modify the selection opaque.
const IID_ITEM: GUID = GUID::from_u128(0xa8efa66a_0fda_421a_9194_38021f3578ea);
const IID_SELECTION: GUID = GUID::from_u128(0x5ed5202e_b2ac_47a6_b638_4b0bf140d78e);

#[repr(C)]
struct Item {
    base: IUnknown_Vtbl,
    _skip3: [usize; 3],
    selected: unsafe extern "system" fn(Ptr, *mut i32) -> HRESULT,
}

#[repr(C)]
struct Container {
    base: IUnknown_Vtbl,
    selection: unsafe extern "system" fn(Ptr, *mut Ptr) -> HRESULT,
}

#[repr(C)]
struct Elements {
    base: IUnknown_Vtbl,
    length: unsafe extern "system" fn(Ptr, *mut i32) -> HRESULT,
    at: unsafe extern "system" fn(Ptr, i32, *mut Ptr) -> HRESULT,
}

const _: () = {
    let slot = size_of::<usize>();
    assert!(std::mem::offset_of!(Item, selected) == 6 * slot);
    assert!(std::mem::offset_of!(Container, selection) == 3 * slot);
    assert!(std::mem::offset_of!(Elements, length) == 3 * slot);
    assert!(std::mem::offset_of!(Elements, at) == 4 * slot);
};

impl Com<Elements> {
    fn length(&self) -> Result<i32, &'static str> {
        let mut count = -1;
        // SAFETY: get_Length writes a signed int.
        let hr = unsafe { (self.table().length)(self.0.cast(), &mut count) };
        (hr == S_OK && count >= 0).then_some(count).ok_or("Length")
    }

    fn at(&self, index: i32, pid: u32, kind: i32) -> Result<Com<Element>, &'static str> {
        // SAFETY: GetElement returns an owned IUIAutomationElement.
        let element =
            unsafe { Com::<Element>::get(|out| (self.table().at)(self.0.cast(), index, out)) }
                .ok_or("TabElement")?;
        element.verify_pid(pid).map_err(|_| "TabProcess")?;
        if element.kind()? != kind {
            return Err("TabType");
        }
        Ok(element)
    }
}

impl Com<Element> {
    fn kind(&self) -> Result<i32, &'static str> {
        let mut kind = 0;
        // SAFETY: get_CurrentControlType writes a numeric CONTROLTYPEID.
        let hr = unsafe { (self.table().control_type)(self.0.cast(), &mut kind) };
        (hr == S_OK && kind > 0)
            .then_some(kind)
            .ok_or("ControlType")
    }

    fn selected(&self) -> Option<bool> {
        // SAFETY: GetCurrentPatternAs requests IUIAutomationSelectionItemPattern.
        let item = unsafe {
            Com::<Item>::get(|out| {
                (self.table().pattern_as)(self.0.cast(), UIA_SelectionItemPatternId, &IID_ITEM, out)
            })?
        };
        let mut yes = 0;
        // SAFETY: get_CurrentIsSelected writes a BOOL.
        let hr = unsafe { (item.table().selected)(item.0.cast(), &mut yes) };
        (hr == S_OK).then_some(yes != 0)
    }
}

pub(in crate::windows) struct PaneProbe {
    bound: Option<(HWND, u32)>,
    groups: Vec<Com<Element>>,
    baseline: Vec<Rc<Com<Element>>>,
    tab_groups: Vec<Rc<Com<Element>>>,
    strip: Option<Binding>,
    selections: Vec<Node>,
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
            baseline: Vec::new(),
            tab_groups: Vec::new(),
            strip: None,
            selections: Vec::new(),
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

    fn window(&self, root: HWND, pid: u32) -> Result<Com<Element>, &'static str> {
        if root.is_null() || pid == 0 || self.bound.is_some_and(|b| b != (root, pid)) {
            return Err("Window");
        }
        self.element(root, pid)
    }

    fn element(&self, root: HWND, pid: u32) -> Result<Com<Element>, &'static str> {
        let client = &self.client;
        // SAFETY: ElementFromHandle returns an owned IUIAutomationElement.
        let window = unsafe {
            Com::<Element>::get(|out| (client.table().handle)(client.0.cast(), root, out))
        }
        .ok_or("Root")?;
        window.verify_pid(pid).map_err(|_| "RootProcess")?;
        Ok(window)
    }

    fn verify_root(&self, focus: &Com<Element>, root: HWND, pid: u32) -> Result<(), &'static str> {
        let window = self.window(root, pid)?;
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
        let kind = element.kind()?;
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

    /// Numeric control types only. Never search the desktop.
    fn find(
        &self,
        root: &Com<Element>,
        scope: i32,
        kind: i32,
    ) -> Result<Com<Elements>, &'static str> {
        let mut value = VARIANT::default();
        let client = &self.client;
        // SAFETY: VT_I4 selects lVal. The VARIANT owns no resources.
        // The condition uses only IUnknown::Release. FindAll transfers
        // an IUIAutomationElementArray into this apartment.
        unsafe {
            value.Anonymous.Anonymous.vt = VT_I4;
            value.Anonymous.Anonymous.Anonymous.lVal = kind;
            let condition = Com::<IUnknown_Vtbl>::get(|out| {
                (client.table().condition)(client.0.cast(), UIA_ControlTypePropertyId, value, out)
            })
            .ok_or("TabCondition")?;
            Com::get(|out| (root.table().find_all)(root.0.cast(), scope, condition.0.cast(), out))
                .ok_or("TabFind")
        }
    }

    fn container_selection(
        &self,
        tab: &Com<Element>,
        pid: u32,
    ) -> Result<Option<Com<Element>>, &'static str> {
        // SAFETY: request IUIAutomationSelectionPattern and its owned
        // IUIAutomationElementArray. A missing pattern yields no evidence.
        let selected = unsafe {
            let Some(pattern) = Com::<Container>::get(|out| {
                (tab.table().pattern_as)(tab.0.cast(), UIA_SelectionPatternId, &IID_SELECTION, out)
            }) else {
                return Ok(None);
            };
            Com::<Elements>::get(|out| (pattern.table().selection)(pattern.0.cast(), out))
                .ok_or("TabSelection")?
        };
        match selected.length()? {
            0 => Err("NoSelection"),
            1 => selected.at(0, pid, UIA_TabItemControlTypeId).map(Some),
            _ => Err("MultipleTabs"),
        }
    }

    pub(in crate::windows) fn tabs(
        &mut self,
        root: HWND,
        pid: u32,
        focus: HWND,
    ) -> (Result<Tabs, &'static str>, Scan) {
        let mut scan = Scan::default();
        let result = self
            .discover(root, pid, focus, &mut scan)
            .and_then(|candidate| self.evaluate(candidate, &mut scan));
        if let Err(reason) = result
            && (reason == "ContainerChanged" || scan.selection == Err("Unavailable"))
        {
            scan.selection = Err(reason);
        }
        (result, scan)
    }

    fn evaluate(&mut self, candidate: Candidate, scan: &mut Scan) -> Result<Tabs, &'static str> {
        let Candidate {
            binding,
            selected,
            items,
        } = candidate;
        if let Some(old) = &self.strip {
            if !self.same_binding(old, &binding)? {
                return Err("ContainerChanged");
            }
        } else if binding.tab.is_some() || !items.is_empty() {
            self.strip = Some(binding);
        }
        let container = match selected {
            Err(reason) => {
                scan.selection = Err(reason);
                return Err(reason);
            }
            Ok(Some(item)) => {
                if item.selected() == Some(false) {
                    scan.selection = Err("SelectionConflict");
                    return Err("SelectionConflict");
                }
                let group = self.group(&self.selections, &item)?;
                scan.selection = Ok(group);
                if group as usize > self.selections.len() {
                    self.selections.push(Rc::clone(&item));
                }
                Some(item)
            }
            Ok(None) => {
                scan.selection = Err(if scan.containers == 0 {
                    "NoContainer"
                } else {
                    "NoPattern"
                });
                None
            }
        };
        if items.is_empty() {
            return Err("NoTabs");
        }
        let count = items.len();
        let mut stable = self.baseline.is_empty() || self.baseline.len() == count;
        let mut flags = Vec::with_capacity(count);
        let mut matches = container.as_ref().map(|_| Vec::with_capacity(count));
        for (i, item) in items.iter().enumerate() {
            // Establish distinctness once. Later samples must match this
            // exact ordered list, requiring just one comparison per item.
            if self.baseline.is_empty() {
                for prev in &items[..i] {
                    if self.same(prev, item)? {
                        return Err("DuplicateTab");
                    }
                }
            } else if let Some(old) = self.baseline.get(i) {
                stable &= self.same(old, item)?;
            }
            flags.push(item.selected());
            if let (Some(current), Some(matched)) = (&container, &mut matches) {
                matched.push(self.same(current, item)?);
            }
        }
        let (index, source) = selection(&flags, matches.as_deref())?;
        let current = items.get(index).ok_or("TabIndex")?;
        let group = self.group(&self.tab_groups, current)?;
        if group as usize > self.tab_groups.len() {
            self.tab_groups.push(Rc::clone(current));
        }
        if self.baseline.is_empty() {
            self.baseline = items;
        }
        Ok(Tabs {
            count: count as u8,
            selected: index as u8 + 1,
            group,
            source,
            stable,
        })
    }

    fn group(&self, groups: &[Node], current: &Node) -> Result<u8, &'static str> {
        for (i, old) in groups.iter().enumerate() {
            if self.same(current, old)? {
                return Ok(i as u8 + 1);
            }
        }
        if groups.len() >= 3 {
            return Err("TabGroups");
        }
        Ok(groups.len() as u8 + 1)
    }
}

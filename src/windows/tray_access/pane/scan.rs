//! Search only numeric control types in a verified Terminal window. A Tab
//! can expose a selected item even when its children are virtualized.
use super::{
    Com, Element, HRESULT, HWND, PaneProbe, Ptr, Rc, S_OK, Scan, TreeScope_Descendants,
    UIA_TabControlTypeId as TAB, UIA_TabItemControlTypeId as ITEM,
};
use crate::windows::pane_test::{child_valid, children};
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Accessibility::{
    TreeScope_Element, UIA_DocumentControlTypeId as DOCUMENT, UIA_EditControlTypeId as EDIT,
    UIA_ListControlTypeId as LIST, UIA_ListItemControlTypeId as LIST_ITEM,
    UIA_PaneControlTypeId as PANE, UIA_TextControlTypeId as TEXT,
};

pub(super) type Node = Rc<Com<Element>>;
type Result<T> = std::result::Result<T, &'static str>;

pub(super) struct Binding {
    hwnd: HWND,
    anchor: Node,
    path: &'static str,
    pub(super) tab: Option<Node>,
}

pub(super) struct Candidate {
    pub(super) binding: Binding,
    pub(super) selected: Result<Option<Node>>,
    pub(super) items: Vec<Node>,
}

impl Candidate {
    fn new(hwnd: HWND, anchor: Node, path: &'static str) -> Self {
        Self {
            binding: Binding {
                hwnd,
                anchor,
                path,
                tab: None,
            },
            selected: Ok(None),
            items: Vec::new(),
        }
    }

    fn empty(&self) -> bool {
        self.binding.tab.is_none() && self.items.is_empty()
    }
}

impl PaneProbe {
    fn same_optional(&self, a: &Option<Node>, b: &Option<Node>) -> Result<bool> {
        match (a, b) {
            (Some(a), Some(b)) => self.same(a, b),
            (None, None) => Ok(true),
            _ => Ok(false),
        }
    }

    pub(super) fn same_binding(&self, a: &Binding, b: &Binding) -> Result<bool> {
        Ok(a.path == b.path
            && a.hwnd == b.hwnd
            && self.same(&a.anchor, &b.anchor)?
            && self.same_optional(&a.tab, &b.tab)?)
    }

    fn filtered(&self, mut c: Candidate, pid: u32, scan: &mut Scan) -> Result<Candidate> {
        scan.path = c.binding.path;
        let anchor = &c.binding.anchor;
        let tabs = self.find(anchor, TreeScope_Descendants, TAB)?;
        let n = tabs.length()?;
        scan.containers = n.min(u16::MAX as i32) as u16;
        if n > 1 {
            return Err("TabContainers");
        }
        if n == 1 {
            let tab = tabs.at(0, pid, TAB)?;
            c.selected = self.container_selection(&tab, pid).map(|v| v.map(Rc::new));
            c.binding.tab = Some(Rc::new(tab));
        }
        let items = self.find(anchor, TreeScope_Descendants, ITEM)?;
        let n = items.length()?;
        scan.items = n.min(u16::MAX as i32) as u16;
        if n > 32 {
            return Err("TooManyTabs");
        }
        for i in 0..n {
            c.items.push(Rc::new(items.at(i, pid, ITEM)?));
        }
        Ok(c)
    }

    // Descendants of the same HWND can point into a shared UIA subtree.
    // Never combine two different tab strips or infer a tab count from selection.
    fn reconcile(&self, best: &mut Candidate, other: Candidate) -> Result<()> {
        if other.empty() {
            return Ok(());
        }
        if !best.empty() {
            if !self.same_optional(&best.binding.tab, &other.binding.tab)? {
                return Err("TabPaths");
            }
            if !self.same_optional(&best.selected.clone()?, &other.selected.clone()?)? {
                return Err("SelectionConflict");
            }
            if !best.items.is_empty() && !other.items.is_empty() {
                if best.items.len() != other.items.len() {
                    return Err("TabPaths");
                }
                for (a, b) in best.items.iter().zip(&other.items) {
                    if !self.same(a, b)? {
                        return Err("TabPaths");
                    }
                }
            }
        }
        if best.empty() || best.items.is_empty() && !other.items.is_empty() {
            *best = other;
        }
        Ok(())
    }

    pub(super) fn discover(
        &mut self,
        root: HWND,
        pid: u32,
        focus: HWND,
        scan: &mut Scan,
    ) -> Result<Candidate> {
        let window = Rc::new(self.window(root, pid)?);
        self.bound = Some((root, pid));
        let mut best = self.filtered(Candidate::new(root, window, "Root"), pid, scan)?;
        if best.items.is_empty()
            && let Err(reason) = self.fallback(pid, focus, scan, &mut best)
        {
            // Preserve a separately observed container for diagnosis. Never
            // promote incomplete or conflicting enumeration to a tab match.
            if best.binding.tab.is_some() && best.items.is_empty() {
                scan.path = best.binding.path;
                scan.containers = scan.containers.max(1);
                if let Err("ContainerChanged") = self.evaluate(best, scan) {
                    return Err("ContainerChanged");
                }
            }
            return Err(reason);
        }
        Ok(best)
    }

    fn fallback(&self, pid: u32, focus: HWND, scan: &mut Scan, best: &mut Candidate) -> Result<()> {
        let root = best.binding.hwnd;
        let window = best.binding.anchor.clone();
        let deadline = Instant::now() + Duration::from_millis(2500);
        // A positive control for the numeric filter. Providers that cannot
        // search themselves can still expose the strip via their children.
        let check = window
            .kind()
            .and_then(|kind| self.find(&window, TreeScope_Element, kind))
            .and_then(|a| a.length())
            == Ok(1);
        let children = children(root, pid, focus)?;
        scan.children = children.len() as u8;
        let mut anchors = vec![(root, window)];
        for child in children {
            if !child_valid(root, pid, child) {
                return Err("StaleChild");
            }
            let path = if child == focus { "Focus" } else { "Child" };
            // Some Win32 child HWNDs have no separate provider. Do not
            // skip an element returned with the wrong process identity.
            let element = match self.element(child, pid) {
                Err("Root") => continue,
                other => Rc::new(other?),
            };
            let c = self.filtered(Candidate::new(child, element.clone(), path), pid, scan)?;
            self.reconcile(best, c)?;
            anchors.push((child, element));
        }
        if best.items.is_empty() {
            scan.path = "Raw";
            scan.containers = 0;
            scan.items = 0;
            let mut seen = vec![false; anchors.len()];
            for (i, (hwnd, anchor)) in anchors.iter().enumerate() {
                if seen[i] {
                    continue;
                }
                seen[i] = true;
                if *hwnd != root && !child_valid(root, pid, *hwnd) {
                    return Err("StaleChild");
                }
                let mut c = Candidate::new(*hwnd, anchor.clone(), "Raw");
                self.raw(&mut c, pid, scan, deadline, &anchors, &mut seen)?;
                self.reconcile(best, c)?;
            }
        }
        if anchors
            .iter()
            .skip(1)
            .any(|(hwnd, _)| !child_valid(root, pid, *hwnd))
        {
            return Err("StaleChild");
        }
        if !best.empty() {
            scan.path = best.binding.path;
            scan.containers = u16::from(best.binding.tab.is_some());
            scan.items = best.items.len() as u16;
        } else if !check {
            return Err("SelfFilter");
        }
        Ok(())
    }

    // A successful null pointer means end-of-list. A failed call cannot
    // be used as evidence that all children were visited.
    fn navigate(
        &self,
        node: &Com<Element>,
        next: unsafe extern "system" fn(Ptr, Ptr, *mut Ptr) -> HRESULT,
    ) -> Result<Option<Com<Element>>> {
        let mut hr = S_OK;
        // SAFETY: both navigation slots return owned IUIAutomationElement
        // references in the worker's apartment.
        let child = unsafe {
            Com::get(|out| {
                hr = next(self.walker.0.cast(), node.0.cast(), out);
                hr
            })
        };
        (hr == S_OK).then_some(child).ok_or("RawWalk")
    }

    fn raw(
        &self,
        c: &mut Candidate,
        pid: u32,
        scan: &mut Scan,
        deadline: Instant,
        anchors: &[(HWND, Node)],
        seen: &mut [bool],
    ) -> Result<()> {
        let walker = self.walker.table();
        let mut stack = Vec::new();
        if let Some(first) = self.navigate(&c.binding.anchor, walker.first_child)? {
            stack.push((first, 1));
        }
        while let Some((node, depth)) = stack.pop() {
            if scan.raw >= 128 || depth > 20 || Instant::now() >= deadline {
                return Err("RawLimit");
            }
            node.verify_pid(pid).map_err(|_| "RawProcess")?;
            let kind = node.kind()?;
            scan.raw += 1;
            for ((_, anchor), visited) in anchors.iter().zip(seen.iter_mut()).skip(1) {
                if !*visited && self.same(&node, anchor)? {
                    *visited = true;
                }
            }
            if let Some(next) = self.navigate(&node, walker.next_sibling)? {
                stack.push((next, depth));
            }
            if !matches!(kind, TEXT | EDIT | DOCUMENT)
                && let Some(first) = self.navigate(&node, walker.first_child)?
            {
                stack.push((first, depth + 1));
            }
            match kind {
                PANE => scan.panes += 1,
                LIST => scan.lists += 1,
                LIST_ITEM => scan.list_items += 1,
                TAB => {
                    scan.containers += 1;
                    if c.binding.tab.is_some() {
                        return Err("TabContainers");
                    }
                    c.selected = self.container_selection(&node, pid).map(|v| v.map(Rc::new));
                    c.binding.tab = Some(Rc::new(node));
                }
                ITEM => {
                    scan.items += 1;
                    if c.items.len() >= 32 {
                        return Err("TooManyTabs");
                    }
                    c.items.push(Rc::new(node));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

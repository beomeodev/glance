//! Join independent BLE devnodes and HID collections by container for this
//! invocation only. Hints guide metadata reads, never protocol requests.
use super::{
    Cache, Descriptor, Evidence, LOGITECH, LONG, MX_3S_BLE, Observation, Report, Status, identity,
    inspect,
};
use crate::devices::device_container;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

#[derive(Default)]
pub(crate) struct Hints {
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    pub page: Option<u16>,
    pub usage: Option<u16>,
}

#[derive(Default)]
pub(super) struct Diagnostics {
    inventory_error: Option<u32>,
    named: usize,
    ble_groups: usize,
    b034_ids: usize,
    hid: usize,
    logitech: usize,
    ble: usize,
    ff43: usize,
    reads: usize,
    failures: usize,
    first_error: Option<u32>,
    // Numeric product/usage hints only. Never include unique identifiers.
    unlinked: BTreeSet<u16>,
    other: BTreeSet<(u16, u16, u16, u16, u16)>,
}

pub(crate) struct Discovery {
    nodes: BTreeMap<u128, Evidence>,
    observations: Vec<Observation>,
    diagnostics: Diagnostics,
}

impl Discovery {
    pub(crate) fn new(nodes: Result<BTreeMap<u128, Evidence>, u32>) -> Self {
        let mut scan = Self {
            nodes: BTreeMap::new(),
            observations: Vec::new(),
            diagnostics: Diagnostics::default(),
        };
        scan.include(nodes);
        scan
    }

    pub(crate) fn include(&mut self, nodes: Result<BTreeMap<u128, Evidence>, u32>) {
        match nodes {
            Ok(nodes) => {
                for (id, evidence) in nodes {
                    if device_container(id) && evidence.ble {
                        self.nodes.entry(id).or_default().merge(evidence);
                    }
                }
            }
            Err(code) => {
                self.diagnostics.inventory_error.get_or_insert(code);
            }
        }
    }

    pub(crate) fn visit(
        &mut self,
        ids: &[u16],
        hints: Hints,
        container: Option<u128>,
        parents: impl FnOnce(u128) -> Evidence,
        read: impl FnOnce() -> Result<(u16, u16, Descriptor), u32>,
    ) {
        let diag = &mut self.diagnostics;
        diag.hid += 1;
        let legacy = identity(ids);
        let mut service = false;
        let mut logitech = hints.vid == Some(LOGITECH) || legacy.is_some();
        let mut ff43 = hints.page == Some(LONG.0);
        let mut mouse = (hints.page, hints.usage) == (Some(1), Some(2));
        // Some stacks give service-based IDs instead of VID/PID fields.
        // A service GUID or usage alone does not establish the product.
        for id in ids.split(|v| *v == 0).take_while(|part| !part.is_empty()) {
            let id = String::from_utf16_lossy(id).to_ascii_uppercase();
            service |= id.starts_with(r"HID\{00001812-0000-1000-8000-00805F9B34FB}");
            ff43 |= id == "HID_DEVICE_UP:FF43_U:0202";
            mouse |= id == "HID_DEVICE_UP:0001_U:0002";
            if id.starts_with(r"HID\") {
                logitech |= id.split(['&', '\\']).any(|field| field == "VID_046D")
                    || id.contains("_VID&02046D_PID&")
                    || id.contains("_VID&0002046D_PID&");
            }
        }
        diag.logitech += usize::from(logitech);
        diag.ff43 += usize::from(ff43);
        let Some(container) = container.filter(|&c| device_container(c)) else {
            if ff43 || legacy.is_some() || (service && logitech) {
                diag.failures += 1;
            }
            return;
        };
        let mut evidence = self.nodes.get(&container).copied().unwrap_or_default();
        if logitech || service || ff43 || mouse || evidence.model_match {
            evidence.merge(parents(container));
        }
        if evidence.ble {
            self.nodes.insert(container, evidence);
        }
        diag.b034_ids += usize::from(legacy.is_some_and(|id| id.ble(evidence.ble)));
        if !service && !evidence.ble {
            if logitech
                && (ff43 || mouse || legacy.is_some())
                && let Some(pid) = hints.pid
            {
                diag.unlinked.insert(pid);
            }
            return;
        }
        diag.ble += 1;
        if !(logitech || ff43 || evidence.model_match || (mouse && hints.vid.is_none())) {
            return;
        }
        diag.reads += 1;
        let (vid, pid, descriptor) = match read() {
            Ok(values) => values,
            Err(code) => {
                diag.failures += 1;
                diag.first_error.get_or_insert(code);
                return;
            }
        };
        if vid != LOGITECH {
            if logitech || evidence.model_match {
                diag.failures += 1;
            }
            return;
        }
        if hints.vid.is_some_and(|v| v != vid)
            || hints.pid.is_some_and(|p| p != pid)
            || hints.page.is_some_and(|p| p != descriptor.page)
            || hints.usage.is_some_and(|u| u != descriptor.usage)
        {
            diag.failures += 1;
            return;
        }
        if pid != MX_3S_BLE {
            if evidence.model_match
                || descriptor.page == LONG.0
                || (descriptor.page, descriptor.usage) == (1, 2)
            {
                diag.other.insert((
                    pid,
                    descriptor.page,
                    descriptor.usage,
                    descriptor.input,
                    descriptor.output,
                ));
            }
            return;
        }
        self.observations.push(Observation {
            container,
            descriptor,
            evidence,
        });
    }

    pub(crate) fn finish(mut self) -> Report {
        // A sibling seen later can supply a name or invalidate a cache
        // reading. Keep the result independent of collection order.
        for item in &mut self.observations {
            if let Some(evidence) = self.nodes.get(&item.container) {
                item.evidence = *evidence;
            }
        }
        let mut report = inspect(&self.observations);
        let diag = &mut self.diagnostics;
        diag.ble_groups = self.nodes.len();
        let mut names = self.nodes.iter().filter(|(_, e)| e.model_match);
        let named = names.next();
        diag.named = usize::from(named.is_some()) + names.count();
        if diag.named > 1
            || named.is_some_and(|(&id, _)| self.observations.iter().any(|o| o.container != id))
        {
            report.status = Status::Ambiguous;
            report.descriptors.clear();
            report.cached_percent = None;
            report.model_match = false;
        } else if report.status == Status::NotFound {
            if let Some((_, node)) = named {
                report.status = Status::BleOnly;
                report.model_match = true;
                if let Cache::Level(level @ 0..=100) = node.battery {
                    report.cached_percent = Some(level);
                }
            }
            if !diag.other.is_empty() {
                report.status = Status::ReviewPid;
            }
        }
        if (diag.failures != 0 || diag.inventory_error.is_some())
            && report.status != Status::Ambiguous
        {
            report.status = Status::Incomplete;
        }
        report.diagnostics = self.diagnostics;
        report
    }
}

impl fmt::Display for Diagnostics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Scan HID={} Logitech={} BLE={} FF43={} B034-IDs={}\nBLE groups={} MX-names={} metadata={} incomplete={}",
            self.hid,
            self.logitech,
            self.ble,
            self.ff43,
            self.b034_ids,
            self.ble_groups,
            self.named,
            self.reads,
            self.failures
        )?;
        if let Some(code) = self.inventory_error {
            writeln!(f, "BLE inventory error={code}")?;
        }
        if let Some(code) = self.first_error {
            writeln!(f, "Metadata error={code}")?;
        }
        for pid in &self.unlinked {
            writeln!(f, "No BLE link for Logitech PID={pid:04X}")?;
        }
        for (pid, page, usage, input, output) in &self.other {
            writeln!(
                f,
                "Review only 046D:{pid:04X} usage={page:04X}:{usage:04X} in={input} out={output}"
            )?;
        }
        Ok(())
    }
}

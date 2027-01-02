//! Conservative controller checks. A name match can block a probe, but a clean
//! snapshot alone cannot prove that no other program owns the interface.
use crate::properties::Clearance;

/// Check for K100 controllers independently of the mouse.
pub fn classify(image: &[u16]) -> Clearance {
    classify_with(
        image,
        &[
            "icue",
            "icue launcher",
            "icuedevicepluginhost",
            "corsair.service",
            "corsairservice",
            "corsairdevicelisterservice",
            "ckb-next-daemon",
            "openrgb",
            "openlinkhub",
            "signalrgb",
            "signalrgblauncher",
        ],
    )
}

// Only fixed labels from this table can enter diagnostics. An Options+
// updater alone is not evidence of active device control.
const BOLT_NAMES: [&str; 11] = [
    "logioptionsplus",
    "logioptionsplus_agent",
    "logioptionsplus_app",
    "logioptionsplus_appbroker",
    "logioptions",
    "logioptionsmgr",
    "solaar",
    "logiops",
    "logid",
    "quietmouse",
    "mouser",
];

pub fn classify_bolt(image: &[u16]) -> Clearance {
    classify_with(image, &BOLT_NAMES)
}

/// One process snapshot, with no raw process names, paths or PIDs.
#[derive(Debug, Default)]
pub struct BoltControllers {
    found: [bool; BOLT_NAMES.len()],
    incomplete: bool,
}

impl BoltControllers {
    pub fn observe(&mut self, image: &[u16]) {
        match basename(image) {
            Ok(base) => self.observe_name(&base),
            Err(()) => self.mark_incomplete(),
        }
    }

    fn observe_name(&mut self, base: &str) {
        if let Some(index) = BOLT_NAMES.iter().position(|&label| label == base) {
            self.found[index] = true;
        }
    }

    pub fn mark_incomplete(&mut self) {
        self.incomplete = true;
    }

    pub fn status(&self) -> Clearance {
        if self.incomplete {
            Clearance::Unknown
        } else if self.found.contains(&true) {
            Clearance::Conflict
        } else {
            Clearance::Clear
        }
    }

    pub fn require_clear(self) -> Result<(), Self> {
        if self.status() == Clearance::Clear {
            Ok(())
        } else {
            Err(self)
        }
    }

    /// Only a user-requested recheck can repeat this preflight. The caller
    /// must still obtain separate consent for GETs after a complete clear scan.
    pub fn before_prompt(
        mut scan: impl FnMut() -> Self,
        mut retry: impl FnMut(&Self) -> bool,
    ) -> Result<(), Self> {
        loop {
            let snapshot = scan();
            if snapshot.status() != Clearance::Conflict || !retry(&snapshot) {
                return snapshot.require_clear();
            }
        }
    }
}

impl std::fmt::Display for BoltControllers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut separator = "";
        for (label, present) in BOLT_NAMES.iter().zip(self.found) {
            if present {
                write!(f, "{separator}{label}.exe")?;
                separator = ", ";
            }
        }
        if self.incomplete {
            write!(f, "{separator}incomplete scan")?;
        }
        Ok(())
    }
}

// Only for explaining a failed exclusive open. None of these additional
// names can block a trial or establish which process holds a device.
#[cfg(any(windows, test))]
#[derive(Default)]
pub(crate) struct BoltBusyContext {
    controllers: BoltControllers,
    also_running: std::collections::BTreeSet<&'static str>,
}

#[cfg(any(windows, test))]
impl BoltBusyContext {
    pub(crate) fn observe(&mut self, image: &[u16], current: bool) {
        if current {
            return;
        }
        let Ok(name) = basename(image) else {
            self.controllers.mark_incomplete();
            return;
        };
        self.controllers.observe_name(&name);
        let label = match name.as_str() {
            "lghub" | "lghub_agent" => "G HUB",
            "logibolt" => "Logi Bolt",
            "logioptionsplus_updater" => "Options+ Updater",
            "glance" => "other Glance",
            _ => return,
        };
        self.also_running.insert(label);
    }

    pub(crate) fn summary(mut self, complete: bool) -> String {
        if !complete {
            self.controllers.mark_incomplete();
        }
        let controllers = match self.controllers.status() {
            Clearance::Clear => "none".into(),
            _ => self.controllers.to_string(),
        };
        let others = if self.also_running.is_empty() {
            if self.controllers.incomplete {
                "unknown"
            } else {
                "none"
            }
            .into()
        } else {
            self.also_running.into_iter().collect::<Vec<_>>().join(", ")
        };
        format!("controllers={controllers} | also running={others}")
    }
}

fn classify_with(image: &[u16], controllers: &[&str]) -> Clearance {
    match basename(image) {
        Ok(name) if controllers.contains(&name.as_str()) => Clearance::Conflict,
        Ok(_) => Clearance::Clear,
        Err(()) => Clearance::Unknown,
    }
}

/// Inspect one NUL-terminated Toolhelp image name without retaining it.
/// Only exact basenames match.
fn basename(image: &[u16]) -> Result<String, ()> {
    let Some(end) = image.iter().position(|&unit| unit == 0) else {
        return Err(());
    };
    let Ok(mut name) = String::from_utf16(&image[..end]) else {
        return Err(());
    };
    if name.trim().is_empty() || name.contains(['/', '\\']) {
        return Err(());
    }
    name.make_ascii_lowercase();
    if name.ends_with(".exe") {
        name.truncate(name.len() - 4);
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(name: &str) -> Vec<u16> {
        name.encode_utf16().chain([0]).collect()
    }

    #[test]
    fn busy_context_groups_exact_names_without_changing_controller_policy() {
        let mut context = BoltBusyContext::default();
        for app in [
            "LogiBolt.exe",
            "LGHUB_AGENT.EXE",
            "lghub.exe",
            "logioptionsplus_updater.exe",
            "Glance.exe",
        ] {
            assert_eq!(classify_bolt(&image(app)), Clearance::Clear);
            context.observe(&image(app), false);
        }
        context.observe(&image("LOGIOPTIONSPLUS_AGENT.exe"), false);
        context.observe(&image("logioptionsplus_agent.exe"), false);
        assert_eq!(
            context.summary(true),
            "controllers=logioptionsplus_agent.exe | also running=G HUB, Logi Bolt, Options+ Updater, other Glance"
        );
    }

    #[test]
    fn busy_context_skips_self_unknown_names_and_trailing_buffer_data() {
        let mut context = BoltBusyContext::default();
        context.observe(&image("glance.exe"), true);
        for name in [
            "private.exe",
            "notlghub.exe",
            "logibolt.exe.bak",
            "app\0logid",
        ] {
            context.observe(&image(name), false);
        }
        assert_eq!(
            context.summary(true),
            "controllers=none | also running=none"
        );
    }

    #[test]
    fn busy_context_distinguishes_partial_scans_without_disclosing_input() {
        let mut context = BoltBusyContext::default();
        context.observe(&image(r"C:\private\glance.exe"), false);
        context.observe(&image("lghub_agent.exe"), false);
        assert_eq!(
            context.summary(true),
            "controllers=incomplete scan | also running=G HUB"
        );
        assert_eq!(
            BoltBusyContext::default().summary(false),
            "controllers=incomplete scan | also running=unknown"
        );
    }
}

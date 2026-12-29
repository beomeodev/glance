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
        match match_index(image, &BOLT_NAMES) {
            Ok(Some(index)) => self.found[index] = true,
            Ok(None) => {}
            Err(()) => self.incomplete = true,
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

fn classify_with(image: &[u16], controllers: &[&str]) -> Clearance {
    match match_index(image, controllers) {
        Ok(Some(_)) => Clearance::Conflict,
        Ok(None) => Clearance::Clear,
        Err(()) => Clearance::Unknown,
    }
}

/// Inspect one NUL-terminated Toolhelp image name without retaining it.
/// Only exact basenames match.
fn match_index(image: &[u16], controllers: &[&str]) -> Result<Option<usize>, ()> {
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
    let base = name.strip_suffix(".exe").unwrap_or(&name);
    Ok(controllers.iter().position(|&label| label == base))
}

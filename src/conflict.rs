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

/// Check for Bolt controllers before receiver GETs. An Options+ updater
/// alone is not evidence of active device control.
pub fn classify_bolt(image: &[u16]) -> Clearance {
    classify_with(
        image,
        &[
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
        ],
    )
}

/// Inspect one NUL-terminated Toolhelp image name without retaining it.
/// Only exact basenames match.
fn classify_with(image: &[u16], controllers: &[&str]) -> Clearance {
    let Some(end) = image.iter().position(|&unit| unit == 0) else {
        return Clearance::Unknown;
    };
    let Ok(mut name) = String::from_utf16(&image[..end]) else {
        return Clearance::Unknown;
    };
    if name.trim().is_empty() || name.contains(['/', '\\']) {
        return Clearance::Unknown;
    }
    name.make_ascii_lowercase();
    if controllers.contains(&name.strip_suffix(".exe").unwrap_or(&name)) {
        Clearance::Conflict
    } else {
        Clearance::Clear
    }
}

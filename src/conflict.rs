//! Conservative K100 preflight. A name match can block a probe, but a clean
//! snapshot alone cannot prove that no other program owns the interface.
use crate::properties::Clearance;

/// Inspect one NUL-terminated Toolhelp image name without retaining it.
/// Use exact basenames so unrelated apps containing "rgb" are unaffected.
pub fn classify(image: &[u16]) -> Clearance {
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
    match name.strip_suffix(".exe").unwrap_or(&name) {
        "icue"
        | "icue launcher"
        | "icuedevicepluginhost"
        | "corsair.service"
        | "corsairservice"
        | "corsairdevicelisterservice"
        | "ckb-next-daemon"
        | "openrgb"
        | "openlinkhub"
        | "signalrgb"
        | "signalrgblauncher" => Clearance::Conflict,
        _ => Clearance::Clear,
    }
}

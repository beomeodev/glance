use glance::{
    conflict::{classify, classify_bolt},
    properties::Clearance,
};

fn image(name: &str) -> Vec<u16> {
    name.encode_utf16().chain([0]).collect()
}

#[test]
fn controller_or_service_alone_blocks_the_probe() {
    for name in [
        "iCUE.exe",
        "ICUE",
        "iCUE Launcher.exe",
        "iCUEDevicePluginHost.exe",
        "Corsair.Service.EXE",
        "CorsairService.exe",
        "CorsairDeviceListerService.exe",
        "ckb-next-daemon",
        "ckb-next-daemon.exe",
        "OpenRGB",
        "openrgb.exe",
        "OpenLinkHub.exe",
        "SignalRGB.exe",
        "SignalRgbLauncher.exe",
    ] {
        assert_eq!(classify(&image(name)), Clearance::Conflict);
    }
    // Toolhelp may reuse the part of the buffer beyond the terminating NUL.
    let mut reused = image("icue.exe");
    reused.extend(image("other.exe"));
    assert_eq!(classify(&reused), Clearance::Conflict);
}

#[test]
fn no_substring_or_unrelated_mouse_matches() {
    for name in [
        "noticue.exe",
        "openrgb.txt",
        "openrgb.exe.bak",
        "glance.exe",
        "logioptionsplus_agent.exe",
        "메모장.exe",
        "[System Process]",
    ] {
        assert_eq!(classify(&image(name)), Clearance::Clear);
    }
}

#[test]
fn mouse_controllers_block_only_bolt() {
    for name in [
        "LogiOptionsPlus.exe",
        "logioptionsplus_agent.exe",
        "LOGIOPTIONSPLUS_APP",
        "logioptionsplus_appbroker.EXE",
        "LogiOptions.exe",
        "LogiOptionsMgr.exe",
        "Solaar.exe",
        "logiops",
        "logid",
        "quietmouse.exe",
        "Mouser.exe",
    ] {
        assert_eq!(classify_bolt(&image(name)), Clearance::Conflict, "{name}");
        assert_eq!(classify(&image(name)), Clearance::Clear, "{name}");
    }
}

#[test]
fn bolt_ignores_updater_keyboard_and_partial_names() {
    for name in [
        "logioptionsplus_updater.exe",
        "iCUE.exe",
        "OpenRGB.exe",
        "glance.exe",
        "notmouser.exe",
        "logioptionsplus_agent.exe.bak",
        "메모장.exe",
        "[System Process]",
    ] {
        assert_eq!(classify_bolt(&image(name)), Clearance::Clear, "{name}");
    }
    let mut reused = image("logioptionsplus_updater.exe");
    reused.extend(image("logioptionsplus_agent.exe"));
    assert_eq!(classify_bolt(&reused), Clearance::Clear);
}

#[test]
fn missing_or_unusable_image_is_never_clear() {
    for check in [classify, classify_bolt] {
        assert_eq!(check(&[]), Clearance::Unknown);
        assert_eq!(check(&[0xd800, 0]), Clearance::Unknown);
        assert_eq!(check(&[65; 260]), Clearance::Unknown);
        for name in ["", " ", r"C:\test\icue.exe", "dir/agent.exe"] {
            assert_eq!(check(&image(name)), Clearance::Unknown);
        }
    }
}

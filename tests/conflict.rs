use glance::{conflict::classify, properties::Clearance};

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
fn missing_or_unusable_image_is_never_clear() {
    assert_eq!(classify(&[]), Clearance::Unknown);
    assert_eq!(classify(&[0xd800, 0]), Clearance::Unknown);
    assert_eq!(classify(&[65; 260]), Clearance::Unknown);
    for name in ["", " ", r"C:\test\icue.exe", "dir/agent.exe"] {
        assert_eq!(classify(&image(name)), Clearance::Unknown);
    }
}

use glance::{
    conflict::{BoltControllers, classify, classify_bolt},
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

fn snapshot(images: &[&str]) -> BoltControllers {
    let mut controllers = BoltControllers::default();
    for name in images {
        controllers.observe(&image(name));
    }
    controllers
}

#[test]
fn bolt_blockers_are_fixed_labels_once_each_without_unrelated_names() {
    let mut report = snapshot(&[
        "LogiOptionsPlus_AppBroker.EXE",
        "private-program.exe",
        "logioptionsplus_updater.exe",
        "LOGIOPTIONSPLUS_AGENT",
        "logioptionsplus_agent.exe",
        "Mouser.exe.bak",
    ]);
    let mut reused = image("unrelated.exe");
    reused.extend(image("Solaar.exe"));
    report.observe(&reused);
    assert_eq!(report.status(), Clearance::Conflict);
    assert_eq!(
        report.to_string(),
        "logioptionsplus_agent.exe, logioptionsplus_appbroker.exe"
    );
    assert!(report.require_clear().is_err());
}

#[test]
fn cancelling_bolt_conflict_never_advances_to_get_prompt() {
    let mut scans = 0;
    let mut prompts = 0;
    let err = BoltControllers::before_prompt(
        || {
            scans += 1;
            assert_eq!(scans, 1);
            snapshot(&["logioptionsplus_agent.exe"])
        },
        |blockers| {
            prompts += 1;
            assert_eq!(blockers.to_string(), "logioptionsplus_agent.exe");
            false
        },
    )
    .unwrap_err();
    assert_eq!((scans, prompts), (1, 1));
    assert_eq!(err.status(), Clearance::Conflict);
}

#[test]
fn each_explicit_retry_checks_a_fresh_snapshot_until_clear() {
    let mut scans = [
        snapshot(&["logioptionsplus_agent.exe", "logioptionsplus_appbroker.exe"]),
        snapshot(&["logioptionsplus_appbroker.exe"]),
        snapshot(&["logioptionsplus_updater.exe"]),
    ]
    .into_iter();
    let mut prompts = Vec::new();
    BoltControllers::before_prompt(
        || scans.next().unwrap(),
        |blockers| {
            prompts.push(blockers.to_string());
            true
        },
    )
    .unwrap();
    assert_eq!(
        prompts,
        [
            "logioptionsplus_agent.exe, logioptionsplus_appbroker.exe",
            "logioptionsplus_appbroker.exe",
        ]
    );
    assert_eq!(scans.len(), 0);
    // Reappearance after confirmation is a hard stop without another dialog.
    assert!(
        snapshot(&["logioptionsplus_agent.exe"])
            .require_clear()
            .is_err()
    );
}

#[test]
fn incomplete_scans_cannot_be_retried_as_clear_or_leak_paths() {
    let mut enumeration_error = snapshot(&["Solaar.exe"]);
    enumeration_error.mark_incomplete();
    for report in [
        snapshot(&[r"C:\private\agent.exe"]),
        snapshot(&["logid", ""]),
        enumeration_error,
    ] {
        let mut scans = std::iter::once(report);
        let err = BoltControllers::before_prompt(
            || scans.next().unwrap(),
            |_| panic!("incomplete snapshot must stop"),
        )
        .unwrap_err();
        assert_eq!(err.status(), Clearance::Unknown);
        assert!(!err.to_string().contains("private"));
    }
}

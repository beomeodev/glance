use std::process::Command;

#[test]
fn mock_is_explicit_and_replays_the_demo_without_io() {
    let output = Command::new(env!("CARGO_BIN_EXE_glance"))
        .arg("mock")
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "MOCK 1B1C:1B7C UnverifiedPair",
        "enumeration sends=0",
        "SSH probes=0",
        "static writes=1",
        "Normal(Chatgpt)",
        "volume 10 -> 14",
        "repeat=None",
        "next=None",
        "mock writes after wake=6",
    ] {
        assert!(text.contains(expected), "{text}");
    }
}

#[test]
fn no_implicit_mode_or_arbitrary_arguments() {
    for args in [
        vec![],
        vec!["enumerate", "private"],
        vec!["mx-enumerate", "private"],
        vec!["bolt-enumerate", "private"],
        vec!["bolt-enumerate", "--confirm-1b7c"],
        vec!["mx-buttons-test"],
        vec!["mx-buttons-test", "--confirm-1bc5"],
        vec!["mx-buttons-test", "--confirm-1b7c", "private"],
        vec!["mx-actions-test"],
        vec!["mx-actions-test", "--confirm-1bc5"],
        vec!["mx-actions-test", "--confirm-1b7c", "private"],
        vec!["mx-repeat-test"],
        vec!["mx-repeat-test", "--confirm-1bc5"],
        vec!["mx-repeat-test", "--confirm-1b7c", "private"],
        vec!["mx-input-test"],
        vec!["mx-wheel-test"],
        vec!["mx-input-test", "--confirm-1bc5"],
        vec!["mx-wheel-test", "--confirm-1bc5"],
        vec!["mx-input-test", "--confirm-1b7c", "private"],
        vec!["mx-wheel-test", "--confirm-1b7c", "private"],
        vec!["mx-scroll-test"],
        vec!["mx-scroll-test", "--confirm-1bc5"],
        vec!["mx-scroll-test", "--confirm-1b7c", "private"],
        vec!["mx-batch-test"],
        vec!["mx-cycle-test"],
        vec!["mx-temp-test"],
        vec!["status-test"],
        vec!["live-test"],
        vec!["focus-test"],
        vec!["mx-batch-test", "--confirm-1bc5"],
        vec!["mx-cycle-test", "--confirm-1bc5"],
        vec!["mx-temp-test", "--confirm-1bc5"],
        vec!["status-test", "--confirm-1bc5"],
        vec!["live-test", "--confirm-1bc5"],
        vec!["focus-test", "--confirm-1bc5"],
        vec!["mx-batch-test", "--confirm-1b7c", "private"],
        vec!["mx-cycle-test", "--confirm-1b7c", "private"],
        vec!["mx-temp-test", "--confirm-1b7c", "private"],
        vec!["status-test", "--confirm-1b7c", "private"],
        vec!["live-test", "--confirm-1b7c", "private"],
        vec!["focus-test", "--confirm-1b7c", "private"],
        vec!["mx-live-test"],
        vec!["mx-live-test", "--confirm-1bc5"],
        vec!["mx-live-test", "--confirm-1b7c", "private"],
        vec!["bolt-test"],
        vec!["bolt-test", "--confirm-1bc5"],
        vec!["bolt-test", "--confirm-1b7c", "private"],
        vec!["mx-test"],
        vec!["mx-test", "--confirm-1bc5"],
        vec!["mx-test", "--confirm-1b7c", "private"],
        vec!["private"],
        vec!["mock", "private"],
        vec!["preflight", "--confirm-1b7c"],
        vec!["properties"],
        vec!["properties", "--confirm-1bc5"],
        vec!["properties", "--confirm-1b7c", "private"],
        vec!["mode-test"],
        vec!["mode-test", "--confirm-1bc5"],
        vec!["mode-test", "--confirm-1b7c", "private"],
        vec!["light-test"],
        vec!["light-test", "--confirm-1bc5"],
        vec!["light-test", "--confirm-1b7c", "private"],
        vec!["hold-test"],
        vec!["hold-test", "--confirm-1bc5"],
        vec!["hold-test", "--confirm-1b7c", "private"],
        vec!["hold-test", "--check-mode"],
        vec!["hold-test", "--confirm-1bc5", "--check-mode"],
        vec!["hold-test", "--confirm-1b7c", "--check-mode", "private"],
        vec!["light-test", "--confirm-1b7c", "--check-mode"],
        vec!["shortcuts-test"],
        vec!["shortcuts-test", "--confirm-1bc5"],
        vec!["shortcuts-test", "--confirm-1b7c", "private"],
        vec!["instance-test"],
        vec!["instance-test", "--confirm-1bc5"],
        vec!["instance-test", "--confirm-1b7c", "private"],
        vec!["instance-request", "--confirm-1b7c"],
        vec!["instance-request", "private"],
        vec!["settings-cycle-test"],
        vec!["settings-cycle-test", "--confirm-1bc5"],
        vec!["settings-cycle-test", "--confirm-1b7c", "private"],
        vec!["settings-cycle-request", "--confirm-1b7c"],
        vec!["settings-cycle-request", "private"],
        vec!["settings-test"],
        vec!["settings-test", "--confirm-1bc5"],
        vec!["settings-test", "--confirm-1b7c", "private"],
        vec!["apply-test"],
        vec!["apply-test", "--confirm-1bc5"],
        vec!["apply-test", "--confirm-1b7c", "private"],
        vec!["tune-test"],
        vec!["tune-test", "--confirm-1bc5"],
        vec!["tune-test", "--confirm-1b7c", "private"],
        vec!["desk-test"],
        vec!["desk-test", "--confirm-1bc5"],
        vec!["desk-test", "--confirm-1b7c", "private"],
        vec!["mix-test"],
        vec!["mix-test", "--confirm-1bc5"],
        vec!["mix-test", "--confirm-1b7c", "private"],
        vec!["desktop-test"],
        vec!["desktop-test", "--confirm-1bc5"],
        vec!["desktop-test", "--confirm-1b7c", "private"],
        vec!["resident-test"],
        vec!["resident-test", "--confirm-1bc5"],
        vec!["resident-test", "--confirm-1b7c", "extra"],
        vec!["resident-login", "extra"],
        vec!["resident-login-run", "extra"],
        vec!["resident-run", "extra"],
        vec!["resident-disable-login", "extra"],
        vec!["stability-test"],
        vec!["stability-test", "--confirm-1bc5"],
        vec!["stability-test", "--confirm-1b7c", "extra"],
        vec!["startup-check-request", "extra"],
        vec!["pilot-test"],
        vec!["pilot-test", "--confirm-1bc5"],
        vec!["pilot-test", "--confirm-1b7c", "private"],
        vec!["tray-test"],
        vec!["tray-test", "--confirm-1bc5"],
        vec!["tray-test", "--confirm-1b7c", "private"],
        vec!["pane-test"],
        vec!["pane-test", "--confirm-1bc5"],
        vec!["pane-test", "--confirm-1b7c", "private"],
        vec!["terminal-test"],
        vec!["terminal-test", "--confirm-1bc5"],
        vec!["terminal-test", "--confirm-1b7c", "private"],
        vec!["apps-test"],
        vec!["apps-test", "--confirm-1bc5"],
        vec!["apps-test", "--confirm-1b7c", "private"],
        vec!["keys-test"],
        vec!["keys-test", "--confirm-1bc5"],
        vec!["keys-test", "--confirm-1b7c", "private"],
        vec!["event-test"],
        vec!["event-test", "--confirm-1bc5"],
        vec!["event-test", "--confirm-1b7c", "private"],
        vec!["ime-test"],
        vec!["ime-test", "--confirm-1bc5"],
        vec!["ime-test", "--confirm-1b7c", "private"],
        vec!["ime-test", "--confirm-1b7c", "--check-mode"],
        vec!["recover"],
        vec!["recover", "--confirm-1bc5"],
        vec!["recover", "--confirm-1b7c", "private"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_glance"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        let usage = String::from_utf8(out.stderr).unwrap();
        assert!(usage.contains("settings-cycle-test"));
        assert!(!usage.contains("settings-cycle-request"));
        assert!(!usage.contains("private"));
    }
}

#[cfg(not(windows))]
#[test]
fn windows_diagnostics_do_not_substitute_fixtures() {
    for args in [
        vec!["enumerate"],
        vec!["mx-enumerate"],
        vec!["bolt-enumerate"],
        vec!["bolt-test", "--confirm-1b7c"],
        vec!["mx-buttons-test", "--confirm-1b7c"],
        vec!["mx-actions-test", "--confirm-1b7c"],
        vec!["mx-repeat-test", "--confirm-1b7c"],
        vec!["mx-input-test", "--confirm-1b7c"],
        vec!["mx-wheel-test", "--confirm-1b7c"],
        vec!["mx-scroll-test", "--confirm-1b7c"],
        vec!["mx-batch-test", "--confirm-1b7c"],
        vec!["mx-cycle-test", "--confirm-1b7c"],
        vec!["mx-temp-test", "--confirm-1b7c"],
        vec!["status-test", "--confirm-1b7c"],
        vec!["live-test", "--confirm-1b7c"],
        vec!["focus-test", "--confirm-1b7c"],
        vec!["mx-live-test", "--confirm-1b7c"],
        vec!["mx-test", "--confirm-1b7c"],
        vec!["preflight"],
        vec!["properties", "--confirm-1b7c"],
        vec!["mode-test", "--confirm-1b7c"],
        vec!["light-test", "--confirm-1b7c"],
        vec!["hold-test", "--confirm-1b7c"],
        vec!["hold-test", "--confirm-1b7c", "--check-mode"],
        vec!["instance-test", "--confirm-1b7c"],
        vec!["instance-request"],
        vec!["settings-cycle-test", "--confirm-1b7c"],
        vec!["settings-cycle-request"],
        vec!["settings-test", "--confirm-1b7c"],
        vec!["apply-test", "--confirm-1b7c"],
        vec!["tune-test", "--confirm-1b7c"],
        vec!["desk-test", "--confirm-1b7c"],
        vec!["mix-test", "--confirm-1b7c"],
        vec!["desktop-test", "--confirm-1b7c"],
        vec!["resident-test", "--confirm-1b7c"],
        vec!["stability-test", "--confirm-1b7c"],
        vec!["startup-check-request"],
        vec!["pilot-test", "--confirm-1b7c"],
        vec!["tray-test", "--confirm-1b7c"],
        vec!["pane-test", "--confirm-1b7c"],
        vec!["terminal-test", "--confirm-1b7c"],
        vec!["shortcuts-test", "--confirm-1b7c"],
        vec!["apps-test", "--confirm-1b7c"],
        vec!["keys-test", "--confirm-1b7c"],
        vec!["event-test", "--confirm-1b7c"],
        vec!["ime-test", "--confirm-1b7c"],
        vec!["recover", "--confirm-1b7c"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_glance"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8(out.stderr)
                .unwrap()
                .contains("Windows only")
        );
    }
}

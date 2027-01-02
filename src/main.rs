#![forbid(unsafe_code)]

use glance::{
    bolt::Trial as BoltTest,
    config::Config,
    devices,
    events::KeyTrial,
    input::{Action, Foreground, Keyboard, Keys, Mouse, MouseButtons, volume},
    lights::{Charge, Dashboard, Focus, Key, Language, Locks, Reading, Source},
    mocks::{Clock, Recorder},
    output::Output,
    reachability::Reachability,
};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    match (args.next().as_deref().and_then(|s| s.to_str()), args.next()) {
        (Some("mock"), None) => {
            simulate(&Config::default());
            ExitCode::SUCCESS
        }
        (Some("enumerate"), None) => enumerate(),
        (Some("mx-enumerate"), None) => mx_scan(false),
        // The published launcher appends its fixed K100 argument to every
        // *-test. The MX path still gets its own prompt and no report I/O.
        (Some("mx-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            mx_scan(true)
        }
        (Some("bolt-enumerate"), None) => bolt_scan(BoltTest::Metadata),
        // The K100 flag is only launcher syntax. Reading the pairing table
        // requires a separate, receiver-specific, default-No Windows dialog.
        (Some("bolt-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            bolt_scan(BoltTest::Pairing)
        }
        (Some("mx-live-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            bolt_scan(BoltTest::Mouse)
        }
        (Some("mx-buttons-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            bolt_scan(BoltTest::Buttons)
        }
        (Some("mx-actions-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            bolt_scan(BoltTest::Actions)
        }
        (Some("mx-repeat-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            bolt_scan(BoltTest::Repeat)
        }
        (Some("mx-input-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            bolt_scan(BoltTest::Input)
        }
        (Some("mx-wheel-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            bolt_scan(BoltTest::Wheel)
        }
        (Some("mx-scroll-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            bolt_scan(BoltTest::Scroll)
        }
        (Some("mx-batch-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            mx_batch()
        }
        (Some("mx-cycle-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            mx_cycle()
        }
        (Some("mx-temp-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            mx_temp()
        }
        (Some("preflight"), None) => preflight(),
        (Some("properties"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            properties()
        }
        (Some("mode-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            mode_test()
        }
        (Some("light-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            light_test()
        }
        (Some("hold-test"), Some(flag)) if flag == "--confirm-1b7c" => match args.next() {
            None => hold_test(false),
            Some(arg) if arg == "--check-mode" && args.next().is_none() => hold_test(true),
            _ => usage(),
        },
        (Some("keys-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            keys_test(KeyTrial::Keys)
        }
        (Some("apps-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            keys_test(KeyTrial::Apps)
        }
        (Some("instance-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            instance_test()
        }
        (Some("instance-request"), None) => instance_request(),
        (Some("settings-cycle-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            settings_cycle_test()
        }
        (Some("settings-cycle-request"), None) => settings_cycle_request(),
        (Some("settings-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            settings_test()
        }
        (Some("apply-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            apply_test()
        }
        (Some("tune-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            tune_test()
        }
        (Some("desk-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            desk_test()
        }
        (Some("mix-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            mix_test()
        }
        (Some("desktop-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            desktop_test()
        }
        (Some("resident-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            install_resident()
        }
        #[cfg(windows)]
        (None, None) if std::env::args_os().len() == 1 && glance::windows::resident_installed() => {
            glance::windows::resident_entry(false, false)
        }
        #[cfg(windows)]
        (Some("resident-login"), None) => glance::windows::resident_entry(true, false),
        #[cfg(windows)]
        (Some("resident-login-run"), None) => glance::windows::resident_entry(true, true),
        #[cfg(windows)]
        (Some("resident-run"), None) => glance::windows::resident_entry(false, true),
        #[cfg(windows)]
        (Some("resident-disable-login"), None) => glance::windows::resident_disable_login(),
        (Some("stability-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            stability_test()
        }
        (Some("startup-check-request"), None) => startup_check_request(),
        (Some("pilot-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            pilot_test()
        }
        (Some("tray-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            tray_test()
        }
        // Fixed launcher syntax only. No HID operations in the focus probe.
        (Some("pane-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            pane_test()
        }
        (Some("terminal-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            keys_test(KeyTrial::Terminal)
        }
        (Some("shortcuts-test"), Some(flag))
            if flag == "--confirm-1b7c" && args.next().is_none() =>
        {
            keys_test(KeyTrial::Shortcuts)
        }
        (Some("event-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            event_test()
        }
        (Some("focus-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            focus_test()
        }
        (Some("live-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            live_test()
        }
        (Some("status-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            status_test()
        }
        (Some("ime-test"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            ime_test()
        }
        (Some("recover"), Some(flag)) if flag == "--confirm-1b7c" && args.next().is_none() => {
            recover()
        }
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: glance mock | enumerate | mx-enumerate | bolt-enumerate | preflight | (properties | mode-test | light-test | event-test | keys-test | apps-test | shortcuts-test | terminal-test | instance-test | settings-cycle-test | settings-test | apply-test | tune-test | desk-test | mix-test | pilot-test | resident-test | stability-test | desktop-test | tray-test | pane-test | ime-test | status-test | live-test | focus-test | mx-test | bolt-test | mx-live-test | mx-buttons-test | mx-actions-test | mx-repeat-test | mx-input-test | mx-wheel-test | mx-scroll-test | mx-batch-test | mx-cycle-test | mx-temp-test | recover) --confirm-1b7c | hold-test --confirm-1b7c [--check-mode]"
    );
    ExitCode::from(2)
}

#[cfg(not(windows))]
use windows_only as enumerate;
#[cfg(not(windows))]
use windows_only as preflight;
#[cfg(not(windows))]
use windows_only as properties;
#[cfg(not(windows))]
use windows_only as mode_test;
#[cfg(not(windows))]
use windows_only as light_test;
#[cfg(not(windows))]
use windows_only as event_test;
#[cfg(not(windows))]
fn keys_test(_: KeyTrial) -> ExitCode {
    windows_only()
}
#[cfg(windows)]
use glance::windows::install_resident;
#[cfg(not(windows))]
use windows_only as pane_test;
#[cfg(not(windows))]
use windows_only as tray_test;
#[cfg(not(windows))]
use windows_only as instance_test;
#[cfg(not(windows))]
use windows_only as instance_request;
#[cfg(not(windows))]
use windows_only as settings_cycle_test;
#[cfg(not(windows))]
use windows_only as settings_cycle_request;
#[cfg(not(windows))]
use windows_only as settings_test;
#[cfg(not(windows))]
use windows_only as apply_test;
#[cfg(not(windows))]
use windows_only as tune_test;
#[cfg(not(windows))]
use windows_only as desk_test;
#[cfg(not(windows))]
use windows_only as mix_test;
#[cfg(not(windows))]
use windows_only as pilot_test;
#[cfg(not(windows))]
use windows_only as stability_test;
#[cfg(not(windows))]
use windows_only as install_resident;
#[cfg(not(windows))]
use windows_only as startup_check_request;
#[cfg(not(windows))]
use windows_only as desktop_test;

#[cfg(windows)]
fn desktop_test() -> ExitCode {
    use glance::windows::{desktop_test, report_write_attempts};
    println!(
        "P6 desktop | taskbar Show Desktop button | no HID reports, volume or input injection"
    );
    let result = desktop_test();
    if !check_attempts(report_write_attempts(), 0) {
        return ExitCode::FAILURE;
    }
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(3),
        Err(reason) => {
            eprintln!("Desktop stopped | {reason}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn instance_request() -> ExitCode {
    if glance::windows::instance_request() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(windows)]
fn instance_test() -> ExitCode {
    println!(
        "P6 instance | open and reuse one settings window | no HID reports, input, saves or autostart"
    );
    settings_window_result("Instance", glance::windows::instance_test())
}

#[cfg(windows)]
fn settings_cycle_request() -> ExitCode {
    if glance::windows::settings_cycle_request() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(windows)]
fn settings_cycle_test() -> ExitCode {
    println!(
        "P6 settings cycle | 20 automatic open/close and draft reuse checks | up to 90s | no HID reports, input, saves or autostart"
    );
    settings_window_result("Settings cycle", glance::windows::settings_cycle_test())
}

#[cfg(windows)]
fn settings_window_result(name: &str, result: Result<bool, String>) -> ExitCode {
    if !check_attempts(glance::windows::report_write_attempts(), 0) {
        return ExitCode::FAILURE;
    }
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(3),
        Err(error) => {
            eprintln!("{name} stopped | {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn settings_test() -> ExitCode {
    use glance::windows::{report_write_attempts, settings_test};
    println!("P6 settings | preview only | save, reopen, cancel, exit | up to 5 min");
    let result = settings_test();
    if !check_attempts(report_write_attempts(), 0) {
        return ExitCode::FAILURE;
    }
    match result {
        Ok(None) => {
            println!("Existing instance | settings request sent");
            ExitCode::SUCCESS
        }
        Ok(Some(report)) => {
            println!("{report}");
            println!("Preview file only. Device control and autostart unchanged.");
            if report.passed() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            }
        }
        Err(error) => {
            if let glance::settings_trial::Error::File(reason) = error {
                eprintln!("시험 설정 파일 오류 · {reason}");
            }
            eprintln!("Stopped: {error:?}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn apply_test() -> ExitCode {
    println!(
        "P6 apply | K100 1B7C | saved preview lights | 3s sample + 15s simulated IME and idle"
    );
    let result = glance::windows::apply_trial();
    let showed_guide = result.is_ok();
    let code = dashboard_result(result, |s| {
        (s.expected_attempts(), s.already_hardware, s.passed())
    });
    if showed_guide {
        println!("Check the visible brightness, language colors and original profile.");
    }
    code
}

#[cfg(windows)]
fn tune_test() -> ExitCode {
    println!("P6 tune | K100 1B7C | change brightness, save and exit via tray G | up to 3 min");
    tray_lights_result(
        glance::windows::tune_trial(),
        |s| (s.expected_attempts(), s.passed()),
        "Check the brightness after saving and the original profile after exit.",
    )
}

#[cfg(windows)]
fn desk_test() -> ExitCode {
    println!("P6 desk | K100 1B7C + Bolt C548 MX B034 | live gauges and battery | up to 45s");
    tray_lights_result(
        glance::windows::desk_trial(),
        |s| (s.expected_attempts(), s.passed()),
        "Check the F-key gauges, keypad battery light and original profile after exit.",
    )
}

#[cfg(windows)]
fn mix_test() -> ExitCode {
    println!(
        "P6 mix | K100 1B7C + Bolt C548 MX B034 | gauges, battery and Windows volume | primary display | up to 45s"
    );
    let code = tray_lights_result(
        glance::windows::mix_trial(),
        |s| (s.expected_attempts(), s.passed()),
        "Check the Glance volume bar on the primary display, F-key gauges, keypad battery and original profile.",
    );
    if code != ExitCode::SUCCESS {
        eprintln!(
            "Check the volume and original keyboard profile. Restore the volume manually if needed."
        );
    }
    code
}

#[cfg(windows)]
fn startup_check_request() -> ExitCode {
    if glance::windows::startup_check_request() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(windows)]
fn stability_test() -> ExitCode {
    println!(
        "P6 stability | isolated startup check, K100 + MX | 10 automatic releases and reacquisitions, 2 min warmup + 10 min sampling | no input actions | up to 18 min"
    );
    tray_lights_result(
        glance::windows::stability_trial(),
        |s| (s.expected_attempts(), s.passed()),
        "Check normal typing, lighting and mouse controls after exit. No repeat needed.",
    )
}

#[cfg(windows)]
fn pilot_test() -> ExitCode {
    println!(
        "P6 pilot | K100 1B1C:1B7C + Bolt C548 MX B034 | tray G > change brightness > Apply > Exit | session only, no settings save | temporary buttons, volume and taskbar Show Desktop per thumb click, no key injection | up to 120s including pauses"
    );
    tray_lights_result(
        glance::windows::pilot_trial(),
        |s| (s.expected_attempts(), s.passed()),
        "Check the Temporary brightness result, normal typing and mouse controls. No repeat needed.",
    )
}

#[cfg(windows)]
fn tray_lights_result<T: std::fmt::Display>(
    result: Result<T, glance::windows::ProbeError>,
    outcome: impl FnOnce(&T) -> (usize, bool),
    visual_check: &str,
) -> ExitCode {
    use glance::windows::{ProbeError, report_write_attempts};
    let attempts = report_write_attempts();
    match result {
        Ok(report) => {
            let (expected, passed) = outcome(&report);
            println!("{report}");
            if !check_attempts(attempts, expected) {
                return ExitCode::FAILURE;
            }
            println!("{visual_check}");
            if passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            }
        }
        Err(ProbeError::Bolt(error)) => bolt_error(error),
        Err(error) => {
            println!("Glance HID write attempts={attempts}");
            match error {
                ProbeError::Settings(_) => {
                    eprintln!("시험 설정 파일 settings-preview.toml을 확인해 주세요.");
                    eprintln!("종료 후 키보드 조명과 입력이 원래대로 돌아왔는지 확인해 주세요.");
                }
                ProbeError::Mode(glance::mode::Error::IdleReadback(_)) => {
                    println!("Hardware return verified after readback failure.");
                    eprintln!("Stopped: {error:?}");
                }
                _ => eprintln!("Stopped: {error:?}"),
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn tray_test() -> ExitCode {
    use glance::windows::{report_write_attempts, tray_trial};
    println!("P6 tray | K100 1B7C | pause, resume, exit | up to 90s | keep this window open");
    let result = tray_trial();
    let attempts = report_write_attempts();
    match result {
        Ok(report) => {
            println!("Session mutex duplicate check passed (same process)");
            println!("{report}");
            if !check_attempts(attempts, report.expected_attempts()) {
                return ExitCode::FAILURE;
            }
            println!("Check G1 and the original profile after pause and exit.");
            if report.passed() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            }
        }
        Err(error) => {
            println!("Glance HID write attempts={attempts}");
            eprintln!("Stopped: {error:?}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn pane_test() -> ExitCode {
    println!(
        "P5 pane | Windows Terminal | tab discovery A-B-A in one window | mouse only | up to 90s"
    );
    let report = glance::windows::run_pane_test();
    if !check_attempts(glance::windows::report_write_attempts(), 0) {
        return ExitCode::FAILURE;
    }
    match report {
        Ok(result) => {
            println!("{result}");
            println!("Tab selection only. No keyboard control, text, clipboard, SSH or co access.");
            if result.matched() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            }
        }
        Err(error) => {
            eprintln!("Pane test stopped: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
use windows_only as ime_test;
#[cfg(not(windows))]
use windows_only as status_test;
#[cfg(not(windows))]
use windows_only as live_test;
#[cfg(not(windows))]
use windows_only as focus_test;
#[cfg(not(windows))]
use windows_only as mx_batch;
#[cfg(not(windows))]
use windows_only as mx_cycle;
#[cfg(not(windows))]
use windows_only as mx_temp;
#[cfg(not(windows))]
use windows_only as recover;

#[cfg(not(windows))]
fn bolt_scan(_: BoltTest) -> ExitCode {
    windows_only()
}

#[cfg(not(windows))]
fn mx_scan(_: bool) -> ExitCode {
    windows_only()
}

#[cfg(not(windows))]
fn hold_test(_: bool) -> ExitCode {
    windows_only()
}

#[cfg(not(windows))]
fn windows_only() -> ExitCode {
    eprintln!("Windows only. Use 'glance mock' for synthetic data.");
    ExitCode::FAILURE
}

#[cfg(any(windows, test))]
fn check_attempts(actual: usize, expected: usize) -> bool {
    println!("Glance HID write attempts={actual}");
    if actual != expected {
        eprintln!("Unexpected write count. Stop here.");
        return false;
    }
    true
}

#[cfg(windows)]
fn mx_scan(prompt: bool) -> ExitCode {
    println!("P4 A | MX Master 3S | BLE + HID metadata only | no button changes");
    if prompt && !glance::windows::confirm_mx() {
        eprintln!("Cancelled before mouse scan.");
        return ExitCode::FAILURE;
    }
    let result = glance::windows::enumerate_mx();
    if !check_attempts(glance::windows::report_write_attempts(), 0) {
        return ExitCode::FAILURE;
    }
    match result {
        Ok(report) => {
            println!("{report}");
            println!("No HID++ queries. Live connection, battery and button support unverified.");
            if report.candidate() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            }
        }
        Err(error) => {
            eprintln!("MX scan stopped: {error:?}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn mx_batch() -> ExitCode {
    println!("P4 MX batch | Bolt C548 | battery + settings | read-only");
    mx_trial_result(glance::windows::run_mx_batch())
}

#[cfg(windows)]
fn mx_cycle() -> ExitCode {
    println!(
        "P6 MX cycle | Bolt C548 MX B034 | settings before and after manual mouse power cycle | read-only"
    );
    mx_trial_result(glance::windows::run_mx_cycle())
}

#[cfg(windows)]
fn mx_temp() -> ExitCode {
    println!(
        "P6 MX temp | Bolt C548 MX B034 | temporarily change reporting on 3 buttons | 12s observation | restore and verify | no wheel changes"
    );
    mx_trial_result(glance::windows::run_mx_temp())
}

#[cfg(windows)]
fn mx_trial_result(result: Result<bool, glance::windows::BoltError>) -> ExitCode {
    let passed = match result {
        Ok(passed) => passed,
        Err(error) => return bolt_error(error),
    };
    println!(
        "Glance HID write attempts={}",
        glance::windows::report_write_attempts()
    );
    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(3)
    }
}

#[cfg(windows)]
fn bolt_scan(test: BoltTest) -> ExitCode {
    use glance::{bolt_device::Status, windows};
    let live = matches!(
        test,
        BoltTest::Mouse
            | BoltTest::Buttons
            | BoltTest::Actions
            | BoltTest::Repeat
            | BoltTest::Input
            | BoltTest::Wheel
            | BoltTest::Scroll
    );
    let prompt = test != BoltTest::Metadata;
    if test == BoltTest::Scroll {
        println!(
            "P4 MX scroll | Bolt C548 | 30s | real Windows horizontal scroll | local browser test"
        );
    } else if test == BoltTest::Wheel {
        println!("P4 MX wheel | Bolt C548 | 15s | guide only | no setting changes");
    } else if test == BoltTest::Input {
        println!("P4 MX input | Bolt C548 | passive 30s | guide window + receiver only");
    } else if test == BoltTest::Repeat {
        println!("P4 MX repeat | Bolt C548 | 20s | Windows volume only | no mouse remapping");
    } else if test == BoltTest::Actions {
        println!(
            "P4 MX actions | Bolt C548 | 24s | Glance volume bar + Shell desktop toggle | no mouse remapping"
        );
    } else if test == BoltTest::Buttons {
        println!("P4 MX buttons | Bolt C548 | passive 12s | no setting changes");
    } else if live {
        println!("P4 MX live | Bolt C548 | ping + battery + button queries | no changes");
    } else {
        println!("P4 Bolt | Logi Bolt USB | receiver metadata | no button changes");
    }
    if prompt && !windows::confirm_bolt() {
        return bolt_error(windows::BoltError::Cancelled);
    }
    let view = match windows::enumerate_bolt() {
        Ok(view) => view,
        Err(error) => return bolt_error(error),
    };
    println!("{}", view.report());
    if !prompt || view.report().status != Status::Ready {
        if !check_attempts(windows::report_write_attempts(), 0) {
            return ExitCode::FAILURE;
        }
        println!("No receiver requests. Mouse identity unverified.");
        return if view.report().status == Status::Ready {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(3)
        };
    }
    match view.query(test) {
        Ok(summary) => {
            if !check_attempts(windows::report_write_attempts(), summary.requests()) {
                return ExitCode::FAILURE;
            }
            println!("{summary}");
            let ok = if test == BoltTest::Scroll {
                match summary.scroll_passed() {
                    Some(passed) => {
                        println!(
                            "Check both directions and stopping on the test page. Close the test tab manually."
                        );
                        passed
                    }
                    None => {
                        println!(
                            "Scroll trial skipped. Check the B034 settings and the observed 2150 Diverted mode."
                        );
                        false
                    }
                }
            } else if test == BoltTest::Wheel {
                match summary.wheel_passed() {
                    Some(passed) => {
                        println!(
                            "Guide only. No wheel mode change or scrolling sent to other apps."
                        );
                        passed
                    }
                    None => {
                        println!(
                            "Wheel trial skipped. Check the B034 button settings and 2150 replies."
                        );
                        false
                    }
                }
            } else if test == BoltTest::Input {
                match summary.input_passed() {
                    Some(passed) => {
                        println!(
                            "Guide window and receiver only. Scrolling and navigation in other apps remain unverified."
                        );
                        passed
                    }
                    None => {
                        println!(
                            "Input test skipped. Check the B034 connection, button settings and feature queries."
                        );
                        false
                    }
                }
            } else if test == BoltTest::Repeat {
                match summary.repeat_passed() {
                    Some(passed) => {
                        println!(
                            "Check that volume stopped on release and returned to its starting level. Restore it manually if needed."
                        );
                        passed
                    }
                    None => {
                        println!(
                            "Repeat skipped. Requires the observed B034 button settings and starting volume of at least 2."
                        );
                        false
                    }
                }
            } else if test == BoltTest::Actions {
                match summary.actions_passed() {
                    Some(passed) => {
                        println!(
                            "Check the Glance volume bar and restored windows. No hold repeat in this trial."
                        );
                        passed
                    }
                    None => {
                        println!(
                            "Actions skipped. Expected the previously observed B034 mouse and button settings."
                        );
                        false
                    }
                }
            } else if test == BoltTest::Buttons {
                match summary.buttons_passed() {
                    Some(passed) => {
                        println!(
                            "Observation only. Glance did not remap buttons, change volume or send Win+D."
                        );
                        passed
                    }
                    None => {
                        println!(
                            "Guide skipped. Expected three already diverted MX buttons with original mappings."
                        );
                        false
                    }
                }
            } else if live {
                if let Some(mouse) = &summary.mouse {
                    println!("Read-only trial. Charging accuracy and button behavior unverified.");
                    mouse.complete()
                } else {
                    println!(
                        "No mouse requests. Expected one B034 mouse and five UnknownDevice replies."
                    );
                    false
                }
            } else {
                println!("Pairing records only. Live connection, battery and buttons unverified.");
                summary.pairing.candidate()
            };
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            }
        }
        Err(error) => {
            if test == BoltTest::Repeat && matches!(&error, windows::BoltError::Partial(..)) {
                println!("Check the volume. Restore the starting level manually if needed.");
            }
            bolt_error(error)
        }
    }
}

#[cfg(windows)]
fn bolt_error(error: glance::windows::BoltError) -> ExitCode {
    use glance::windows::{BoltError, report_write_attempts};
    println!("Glance HID write attempts={}", report_write_attempts());
    let cause = match error {
        BoltError::Partial(partial, cause) => {
            println!("{partial}");
            *cause
        }
        error => error,
    };
    if let BoltError::Controller(blockers) = cause {
        eprintln!("Bolt stopped: Controller({:?})", blockers.status());
        eprintln!("Bolt controller check: {blockers}");
        eprintln!("Do not stop services or force-close background processes.");
    } else {
        eprintln!("Bolt stopped: {cause:?}");
    }
    ExitCode::FAILURE
}

#[cfg(windows)]
fn preflight() -> ExitCode {
    println!("P2 B preflight | 1B1C:1B7C | HID metadata only");
    let result = glance::windows::preflight();
    if !check_attempts(glance::windows::report_write_attempts(), 0) {
        return ExitCode::FAILURE;
    }
    match result {
        Ok(()) => {
            println!(
                "No known controller detected. Exclusive access and device replies unverified."
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Blocked: {error:?}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn properties() -> ExitCode {
    println!("P2 B | 1B1C:1B7C | real HID | up to 3 GET requests");
    match glance::windows::properties() {
        Ok(info) => {
            if !check_attempts(glance::windows::report_write_attempts(), 3) {
                return ExitCode::FAILURE;
            }
            println!(
                "PID={:04X} firmware=0x{:08X} layout=0x{:08X}",
                info.pid, info.firmware, info.layout
            );
            println!("Numeric observations only. Control disabled.");
            ExitCode::SUCCESS
        }
        Err(error) => {
            println!(
                "Glance HID write attempts={}",
                glance::windows::report_write_attempts()
            );
            eprintln!("Stopped: {error:?}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn mode_test() -> ExitCode {
    println!("P2 C | 1B1C:1B7C | brief mode test | keep this window open");
    show_mode_result(glance::windows::mode_trial(), false)
}

#[cfg(windows)]
fn light_test() -> ExitCode {
    println!("P2 D | 1B1C:1B7C | 6 steps x 1.5s | keep this window open");
    println!("Top 3 RED > Pad 3 GREEN > G1 BLUE > G6 RED > Sides GREEN > Dial ring BLUE");
    let result = glance::windows::light_trial();
    let attempts = glance::windows::report_write_attempts();
    if let Err(error) = result {
        println!("Glance HID write attempts={attempts}");
        eprintln!("Stopped: {error:?}");
        return ExitCode::FAILURE;
    }
    if !check_attempts(attempts, 17) {
        return ExitCode::FAILURE;
    }
    println!("6 frame acknowledgements | Hardware -> Software -> Hardware");
    println!("Verify positions, colors, original profile and normal input.");
    ExitCode::SUCCESS
}

#[cfg(windows)]
fn hold_test(check_mode: bool) -> ExitCode {
    println!("P2 hold | 1B1C:1B7C | G1 blue once | keep this window open");
    if check_mode {
        println!("Mode checks at 24s, 48s, 72s | no RGB refresh");
    }
    let result = glance::windows::hold_trial(check_mode);
    let attempts = glance::windows::report_write_attempts();
    match result {
        Ok(hold) => show_hold(hold, attempts, check_mode),
        Err(error) => {
            println!("Glance HID write attempts={attempts}");
            if matches!(
                error,
                glance::windows::ProbeError::Lighting(_)
                    | glance::windows::ProbeError::Mode(glance::mode::Error::IdleReadback(_))
            ) {
                println!("Hardware return verified after error.");
            }
            eprintln!("Stopped: {error:?}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(any(windows, test))]
fn show_hold(hold: glance::light_trial::Hold, attempts: usize, check_mode: bool) -> ExitCode {
    if !check_attempts(attempts, hold.expected_attempts()) {
        return ExitCode::FAILURE;
    }
    println!(
        "G1 frame acknowledgements=1 | hold={}ms | stopped={}",
        hold.elapsed_ms, hold.stopped
    );
    if check_mode {
        println!("Intermediate Software replies={}/3", hold.software_checks);
    }
    if hold.already_hardware {
        println!("Mode before cleanup: Hardware | no new mode request");
    } else {
        println!("Mode before cleanup: Software | Hardware return verified");
    }
    println!("Check visible G1 duration, original profile and normal input.");
    let expected_checks = if check_mode {
        glance::light_trial::CHECKPOINTS_MS.len()
    } else {
        0
    };
    if hold.stopped
        || hold.already_hardware
        || hold.elapsed_ms < glance::light_trial::STATIC_MS
        || hold.software_checks != expected_checks
    {
        return ExitCode::from(3);
    }
    ExitCode::SUCCESS
}

#[test]
fn static_observation_requires_full_duration_and_software_before_cleanup() {
    use glance::light_trial::{Hold, STATIC_MS};
    let result = |elapsed_ms, stopped, already_hardware, attempts| {
        show_hold(
            Hold {
                elapsed_ms,
                stopped,
                already_hardware,
                software_checks: 0,
            },
            attempts,
            false,
        )
    };
    assert_eq!(result(STATIC_MS, false, false, 13), ExitCode::SUCCESS);
    assert_eq!(result(STATIC_MS, false, false, 14), ExitCode::FAILURE);
    assert_eq!(result(STATIC_MS, false, true, 10), ExitCode::from(3));
    assert_eq!(result(STATIC_MS, false, true, 11), ExitCode::FAILURE);
    assert_eq!(result(STATIC_MS, false, true, 13), ExitCode::FAILURE);
    assert_eq!(result(STATIC_MS, true, false, 13), ExitCode::from(3));
    assert_eq!(result(STATIC_MS - 1, false, false, 13), ExitCode::from(3));
}

#[test]
fn checked_hold_requires_three_intermediate_software_replies_and_final_software() {
    let result = |software_checks, already_hardware, attempts| {
        show_hold(
            glance::light_trial::Hold {
                elapsed_ms: 75_000,
                stopped: false,
                already_hardware,
                software_checks,
            },
            attempts,
            true,
        )
    };
    assert_eq!(result(3, false, 16), ExitCode::SUCCESS);
    assert_eq!(result(3, false, 15), ExitCode::FAILURE);
    assert_eq!(result(2, false, 15), ExitCode::from(3));
    for replies in 0..=3 {
        assert_eq!(result(replies, true, 10 + replies), ExitCode::from(3));
    }
}

#[cfg(windows)]
fn focus_test() -> ExitCode {
    println!(
        "P3 focus | K100 1B7C | self-paced tray icon | one round trip, Enter to finish | up to 50s"
    );
    let result = glance::windows::focus_trial();
    let code = dashboard_result(result, |s| {
        (s.expected_attempts(), s.already_hardware, s.passed())
    });
    println!(
        "Compare the IME indicator and lights. Check the original profile and close the test tab."
    );
    code
}

#[cfg(windows)]
fn live_test() -> ExitCode {
    println!("P3 live | K100 1B7C + Bolt MX | Caps Lock + real idle + usage | up to 35s");
    let result = glance::windows::live_trial();
    let code = dashboard_result(result, |s| {
        (s.expected_attempts(), s.already_hardware, s.passed())
    });
    println!("Verify the original profile and lock states. Restore changed toggles manually.");
    code
}

#[cfg(windows)]
fn status_test() -> ExitCode {
    println!("P3+P4 | K100 1B7C + Bolt MX | 3s sample + 15s lights | keep this window open");
    let result = glance::windows::status_trial();
    let code = dashboard_result(result, |s| {
        (s.expected_attempts(), s.already_hardware, s.passed())
    });
    println!("Verify visible positions, preview and original profile.");
    code
}

#[cfg(windows)]
fn dashboard_result<T: std::fmt::Display>(
    result: Result<T, glance::windows::ProbeError>,
    outcome: impl FnOnce(&T) -> (usize, bool, bool),
) -> ExitCode {
    use glance::windows::{self, ProbeError};
    let attempts = windows::report_write_attempts();
    let summary = match result {
        Ok(summary) => summary,
        Err(ProbeError::Bolt(error)) => return bolt_error(error),
        Err(ProbeError::Settings(_)) => {
            check_attempts(attempts, 0);
            eprintln!(
                "settings-preview.toml을 읽거나 검증할 수 없습니다. settings-test에서 시험 설정을 저장해 주세요."
            );
            return ExitCode::FAILURE;
        }
        Err(ProbeError::NoContrast) => {
            check_attempts(attempts, 0);
            eprintln!(
                "한글과 영문 조명을 구분하기 어렵습니다. 시험 설정의 밝기와 두 색상을 확인해 주세요."
            );
            return ExitCode::FAILURE;
        }
        Err(error) => {
            println!("Glance HID write attempts={attempts}");
            if matches!(
                error,
                ProbeError::Mode(glance::mode::Error::IdleReadback(_))
            ) {
                println!("Hardware return verified after readback failure.");
            }
            eprintln!("Stopped: {error:?}");
            return ExitCode::FAILURE;
        }
    };
    let (expected, already_hardware, passed) = outcome(&summary);
    if !check_attempts(attempts, expected) {
        return ExitCode::FAILURE;
    }
    println!("{summary}");
    if already_hardware {
        println!("Mode before cleanup: Hardware | no new mode request");
    } else {
        println!("Mode before cleanup: Software | Hardware return verified");
    }
    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(3)
    }
}

#[cfg(windows)]
fn ime_test() -> ExitCode {
    println!(
        "P3 IME | 1B1C:1B7C | 18s | Glance test field only | Nalgaeset A return | RGB peak={}/255",
        glance::rgb::IME_RGB_PEAK
    );
    let result = glance::windows::ime_trial();
    let attempts = glance::windows::report_write_attempts();
    let (summary, trace) = match result {
        Ok(summary) => summary,
        Err(error) => {
            println!("Glance HID write attempts={attempts}");
            eprintln!("Stopped: {error:?}");
            return ExitCode::FAILURE;
        }
    };
    if !check_attempts(attempts, summary.expected_attempts()) {
        return ExitCode::FAILURE;
    }
    println!(
        "IME states={:?} | frame acknowledgements={} | stopped={}",
        summary.states(),
        summary.states().len(),
        summary.stopped
    );
    println!("{trace}");
    if summary.already_hardware {
        println!("Mode before cleanup: Hardware | no new mode request");
    } else {
        println!("Mode before cleanup: Software | Hardware return verified");
    }
    println!("Compare with the Windows IME indicator, actual lights and original profile.");
    if summary.returned_to_english() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(3)
    }
}

#[cfg(windows)]
fn keys_test(kind: KeyTrial) -> ExitCode {
    let mode = match kind {
        KeyTrial::Apps => "apps | G1/G2/G6 only",
        KeyTrial::Keys => "keys | existing windows + guide scroll",
        KeyTrial::Terminal => {
            "terminal | Windows Terminal + guide G1 preview | no keyboard injection"
        }
        KeyTrial::Shortcuts => "shortcuts | G3/G4/G5 + left dial press | real Windows input",
    };
    println!(
        "P5 {mode} | K100 1B7C | up to {}s",
        glance::key_trial::SECONDS
    );
    let code = dashboard_result(glance::windows::key_trial(kind), |s| {
        (s.expected_attempts(), s.already_hardware, s.passed())
    });
    match kind {
        KeyTrial::Apps => println!(
            "Check ChatGPT, Terminal, Crown, typing and original profile. No simulated keys or terminal input."
        ),
        KeyTrial::Keys => println!(
            "Check the original profile and typing. No app launch, shortcut, media or terminal input."
        ),
        KeyTrial::Terminal => println!(
            "Check for unintended input, app launches and original profile. No SSH or copy connection."
        ),
        KeyTrial::Shortcuts => println!(
            "Close Windows panels and stop voice typing. Check playback, released keys, typing and original profile."
        ),
    }
    code
}

#[cfg(windows)]
fn event_test() -> ExitCode {
    println!("P2 E | 1B1C:1B7C | 18s input test | keep this window open");
    let result = glance::windows::event_trial();
    let attempts = glance::windows::report_write_attempts();
    let summary = match result {
        Ok(summary) => summary,
        Err(error) => {
            println!("Glance HID write attempts={attempts}");
            if matches!(error, glance::windows::ProbeError::Capture(_)) {
                println!("Mode readback: Hardware -> Software -> Hardware");
            }
            eprintln!("Stopped: {error:?}");
            return ExitCode::FAILURE;
        }
    };
    if !check_attempts(attempts, 9) {
        return ExitCode::FAILURE;
    }
    println!("Mode readback: Hardware -> Software -> Hardware");
    println!("{summary}");
    println!("Windows volume not measured. Verify original profile and normal input.");
    if summary.matches_sequence() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(3)
    }
}

#[cfg(windows)]
fn recover() -> ExitCode {
    println!("P2 C | 1B1C:1B7C | hardware recovery only");
    show_mode_result(glance::windows::recover(), true)
}

#[cfg(windows)]
fn show_mode_result(
    result: Result<glance::mode::Outcome, glance::windows::ProbeError>,
    recovery: bool,
) -> ExitCode {
    use glance::mode::Outcome;
    let attempts = glance::windows::report_write_attempts();
    let (expected, status) = match result {
        Ok(Outcome::RoundTrip) => (9, "Mode readback: Hardware -> Software -> Hardware"),
        Ok(Outcome::AlreadyHardware) => (2, "Mode readback: Hardware. No mode change requested."),
        Ok(Outcome::Recovered) => (4, "Mode readback: Software -> Hardware"),
        Err(error) => {
            println!("Glance HID write attempts={attempts}");
            eprintln!("Stopped: {error:?}");
            if recovery {
                eprintln!(
                    "If input is impaired, reconnect the keyboard USB. Do not retry in a loop."
                );
            }
            return ExitCode::FAILURE;
        }
    };
    if !check_attempts(attempts, expected) {
        return ExitCode::FAILURE;
    }
    println!("{status}");
    println!("Verify the original profile, typing, language switch, roller and media keys.");
    ExitCode::SUCCESS
}

#[cfg(windows)]
fn enumerate() -> ExitCode {
    println!("P2 A | 1B1C:1B7C | HID metadata only | control disabled");
    let result = glance::windows::enumerate();
    if !check_attempts(glance::windows::report_write_attempts(), 0) {
        return ExitCode::FAILURE;
    }
    let snapshot = match result {
        Ok(snapshot) => snapshot,
        Err((stage, code)) => {
            eprintln!("Incomplete enumeration at {stage:?} (0x{code:08X}). Stop at A.");
            return ExitCode::FAILURE;
        }
    };
    let reports = devices::inspect(&snapshot);
    for r in &reports {
        println!("{r}");
    }
    if reports.is_empty() {
        eprintln!("No matching device.");
    }
    if reports.len() == 1 && reports[0].status == devices::Status::UnverifiedPair {
        println!("Provisional match only. Review lengths and roles before any further test.");
        ExitCode::SUCCESS
    } else {
        eprintln!("No unique provisional match. Stop at A.");
        ExitCode::FAILURE
    }
}

#[test]
fn metadata_requires_zero_attempts_and_complete_query_requires_three() {
    for attempts in 0..=4 {
        assert_eq!(check_attempts(attempts, 0), attempts == 0);
        assert_eq!(check_attempts(attempts, 3), attempts == 3);
    }
}

fn simulate(cfg: &Config) {
    let bus = devices::mock_k100();
    for r in bus.inspect() {
        println!("MOCK {r}");
    }
    println!(
        "enumeration sends={} | real I/O disabled",
        bus.sent_reports()
    );

    let mut clock = Clock::default();
    let mut log = Recorder::default();
    let mut out = Output::default();
    let mut dashboard = Dashboard::default();
    let mut network = Reachability::default();
    network.configure(&cfg.ssh, clock.now());
    let probes = usize::from(network.tick(clock.now()).is_some());
    dashboard.ssh = network.status();
    let focus = dashboard.focus_changed();
    dashboard.ime(
        focus,
        clock.now(),
        Focus {
            language: Language::Korean,
            overwrite: None,
        },
    );
    dashboard.locks = Locks {
        caps: Some(false),
        num: Some(true),
        scroll: Some(false),
    };
    dashboard.metrics([Some(32.), Some(61.), Some(8.)]);
    let battery = dashboard.mouse_changed();
    let reading = |charge| Reading::Report {
        source: Source::Unified,
        percent: Some(84),
        charge,
    };
    dashboard.battery(battery, clock.now(), reading(Charge::Discharging));
    out.reset(true);
    let first = dashboard.frame(&cfg.lights, clock.now());
    log.submit(&mut out, first);
    log.submit(&mut out, first);
    println!(
        "SSH probes={probes} G1={:?} | top 3={:?} pad 8={:?} | static writes={}",
        first.color(Key::G(1)),
        first.color(Key::Character('3')),
        first.color(Key::Numpad(8)),
        log.attempts.len()
    );

    let mut k = Keyboard::default();
    let keyboard = k.connect();
    let foreground = Foreground::Normal(1);
    k.keys(keyboard, Keys::default(), foreground, &cfg.ssh);
    let mut keys = Keys::default();
    keys.g[0] = true;
    for edge in k.keys(keyboard, keys, foreground, &cfg.ssh) {
        log.actions.extend(k.resolve(edge, foreground, cfg));
    }
    let mut m = Mouse::default();
    let mouse = m.connect();
    m.buttons(mouse, MouseButtons::default(), clock.now(), &cfg.mouse);
    log.actions.extend(m.buttons(
        mouse,
        MouseButtons {
            front: true,
            ..Default::default()
        },
        clock.now(),
        &cfg.mouse,
    ));
    clock.advance(cfg.mouse.hold_delay_ms);
    log.actions.extend(m.tick(mouse, clock.now()));
    m.buttons(mouse, MouseButtons::default(), clock.now(), &cfg.mouse);
    let level = log.actions.iter().fold(10, |v, a| match a {
        Action::Volume(direction) => volume(v, *direction),
        _ => v,
    });
    println!(
        "effects={:?} | volume 10 -> {level} | repeat={:?}",
        log.actions,
        m.deadline_ms()
    );

    dashboard.activity(clock.now());
    dashboard.battery(battery, clock.now(), reading(Charge::Charging));
    for delta in [
        0,
        cfg.lights.charge_half_period_ms,
        cfg.lights.charge_half_period_ms,
        cfg.lights.off_after_seconds * 1000,
    ] {
        clock.advance(delta);
        let frame = dashboard.frame(&cfg.lights, clock.now());
        log.submit(&mut out, frame);
        println!(
            "t={}ms pad 8={:?} next={:?}",
            clock.now(),
            frame.color(Key::Numpad(8)),
            dashboard.wake_ms(&cfg.lights, clock.now())
        );
    }
    dashboard.activity(clock.now());
    log.submit(&mut out, dashboard.frame(&cfg.lights, clock.now()));
    println!("mock writes after wake={}", log.attempts.len());
}

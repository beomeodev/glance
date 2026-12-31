use glance::config::{Config, ConfigError, NormalAction::*};
use std::{env, fs};

const EXAMPLE: &str = include_str!("../config.example.toml");

#[test]
fn example_and_safe_defaults() {
    let config = Config::parse(EXAMPLE).unwrap();
    assert_eq!(config, Config::default());
    assert_eq!(config.devices.transport, "logi_bolt");
    assert!(!config.devices.enable_keyboard_control && !config.devices.enable_mouse_control);
    assert!(config.ssh.host.is_empty() && !config.ssh.allow_co);
    assert_eq!(config.ssh.port, 22);
    assert_eq!(config.ssh.failure_threshold, 2);
    assert_eq!(config.lights.colors.blue, [84, 164, 255]);
    assert_eq!(config.lights.colors.unknown, [199, 176, 255]);
    assert_eq!(config.lights.brightness_pct, 80);
    assert_eq!(config.lights.unassigned_white_pct, 15);
    assert_eq!(config.lights.charge_half_period_ms, 500);
    assert_eq!(config.lights.dim_after_seconds, 300);
    assert_eq!(config.lights.off_after_seconds, 900);
    assert_eq!(config.lights.dim_factor_pct, 25);
    assert_eq!(config.metrics.sample_seconds, 3);
    assert_eq!(config.mouse.battery_refresh_seconds, 600);
    assert_eq!(config.mouse.hold_delay_ms, 350);
    assert_eq!(config.mouse.repeat_ms, 95);
    assert_eq!(
        config.actions.normal,
        [Chatgpt, Terminal, Snip, ClipboardHistory, Dictation, Crown]
    );
    assert_eq!(config.actions.terminal[5], "none");
}

#[test]
fn explicit_unassigned_g6_survives_round_trip() {
    let previous = EXAMPLE.replace("\"crown\"", "\"none\"");
    let config = Config::parse(&previous).unwrap();
    assert_eq!(config.actions.normal[5], None);
    assert_eq!(config.actions.terminal[5], "none");
    let saved = toml::to_string_pretty(&config).unwrap();
    assert_eq!(Config::parse(&saved), Ok(config));
}

#[test]
fn existing_bluetooth_settings_keep_their_transport() {
    let previous = EXAMPLE.replace("\"logi_bolt\"", "\"bluetooth_le\"");
    let config = Config::parse(&previous).unwrap();
    assert_eq!(config.devices.transport, "bluetooth_le");
    let saved = toml::to_string_pretty(&config).unwrap();
    assert_eq!(Config::parse(&saved), Ok(config));
}

#[test]
fn rejects_invalid_settings_and_arbitrary_actions() {
    for bad in ["", "bad", "schema_version = 1", "[ssh]\nhost = 1"] {
        assert!(Config::parse(bad).is_err());
    }
    for (key, value) in [
        ("schema_version = 1", "schema_version = 2"),
        ("1B1C:1B7C", "1B1C:1BC5"),
        ("\"logi_bolt\"", "\"receiver\""),
        ("MX Master 3S", "mouse"),
        ("brightness_pct = 80", "brightness_pct = 101"),
        ("unassigned_white_pct = 15", "unassigned_white_pct = -1"),
        ("dim_factor_pct = 25", "dim_factor_pct = 120"),
        ("dim_after_seconds = 300", "dim_after_seconds = 900"),
        ("off_after_seconds = 900", "off_after_seconds = 86401"),
        ("charge_half_period_ms = 500", "charge_half_period_ms = 0"),
        ("sample_seconds = 3", "sample_seconds = 0"),
        ("#54A4FF", "#54A4FG"),
        ("#54A4FF", "#+4A4FF"),
        ("#54A4FF", "#한글"),
        ("#54A4FF", "54A4FF"),
        ("#54A4FF", "#54A4FF00"),
        ("port = 22", "port = 0"),
        ("port = 22", "port = 65536"),
        ("timeout_ms = 1500", "timeout_ms = 30000"),
        (
            "period_seconds = 30",
            "period_seconds = 18446744073709551615",
        ),
        ("failure_threshold = 2", "failure_threshold = 0"),
        (
            "battery_refresh_seconds = 600",
            "battery_refresh_seconds = 0",
        ),
        ("hold_delay_ms = 350", "hold_delay_ms = 1"),
        ("repeat_ms = 95", "repeat_ms = 0"),
        ("repeat_ms = 95", "repeat_ms = 29"),
        ("repeat_ms = 95", "repeat_ms = 2001"),
        ("repeat_ms = 95", "repeat_ms = \"95\""),
        ("repeat_ms", "unknown_field"),
        ("chatgpt", "co1"),
        ("\"co5\", \"none\"", "\"co5\", \"crown\""),
        ("\"crown\"", "\"crown --arg\""),
        ("snip", "shell"),
        ("\"snip\", ", ""),
        ("co1", "co3"),
        ("play_pause", "next"),
        ("dial_scroll_lines = 3", "dial_scroll_lines = 0"),
    ] {
        let invalid = EXAMPLE.replace(key, value);
        assert_ne!(invalid, EXAMPLE);
        assert!(Config::parse(&invalid).is_err(), "{key} => {value}");
    }
}

#[test]
fn accepts_limits_and_one_host_only() {
    let mut config = Config::default();
    config.ssh.port = 65535;
    config.lights.brightness_pct = 0;
    config.lights.unassigned_white_pct = 100;
    config.mouse.repeat_ms = 30;
    for host in ["", "localhost", "test.invalid.", "192.0.2.1", "::1"] {
        config.ssh.host = host.into();
        assert_eq!(config.validate(), Ok(()));
    }
    for host in [
        "bad host",
        "a,b",
        "user@host",
        "a:22",
        "a..b",
        "999.2.3.4",
        "https://host",
    ] {
        config.ssh.host = host.into();
        assert_eq!(config.validate(), Err(ConfigError::Invalid("ssh.host")));
    }
}

#[test]
fn diagnostics_do_not_echo_private_input() {
    let config =
        Config::parse(&EXAMPLE.replace("host = \"\"", "host = \"sensitive.invalid\"")).unwrap();
    assert!(!format!("{config:?}").contains("sensitive"));
    for bad in [
        EXAMPLE.replace("host = \"\"", "host = \"sensitive user\""),
        EXAMPLE.replace("host = \"\"", "host = \"sensitive"),
        EXAMPLE.replace("hold_delay_ms", "sensitive"),
        EXAMPLE.replace("chatgpt", "sensitive"),
    ] {
        let error = Config::parse(&bad).unwrap_err();
        assert!(!format!("{error:?} {error}").contains("sensitive"));
    }
}

#[test]
fn roundtrip_and_failures_preserve_last_good_settings() {
    let dir = env::temp_dir().join(format!("glance-config-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("sensitive.toml");
    let mut config = Config::default();
    config.save(&path).unwrap();
    config.actions.normal[5] = Snip;
    config.lights.colors.blue = [0, 9, 255];
    config.ssh.host = "test.invalid".into();
    config.save(&path).unwrap();
    assert_eq!(Config::load(&path), Ok(config.clone()));

    let mut invalid = config.clone();
    invalid.mouse.repeat_ms = 0;
    assert!(invalid.save(&path).is_err());
    // Force staging and rename errors regardless of the test account's privileges.
    assert_eq!(config.save(&path.join("bad.toml")), Err(ConfigError::Write));
    let blocked = dir.join("blocked");
    fs::create_dir(&blocked).unwrap();
    assert_eq!(config.save(&blocked), Err(ConfigError::Write));
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    assert_eq!(Config::load(&path), Ok(config.clone()));

    let mut active = Config::default();
    active.reload(&path).unwrap();
    for contents in [b"broken =".as_slice(), &[0xff]] {
        fs::write(&path, contents).unwrap();
        assert!(active.reload(&path).is_err());
        assert_eq!(active, config);
    }
    fs::remove_dir_all(&dir).unwrap();
    let err = active.reload(&path).unwrap_err();
    assert!(!format!("{err:?} {err}").contains("sensitive"));
    assert_eq!(active, config);
}

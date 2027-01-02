use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "glance-settings-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> PathBuf {
        self.0.join("settings-preview.toml")
    }
    fn start(&self) -> Session {
        Session::start(self.path()).unwrap()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn resident_first_start_and_cancel_are_read_only_then_saves_only_lighting() {
    let f = Folder::new();
    let path = f.0.join("settings.toml");
    let mut preview = Config::default();
    preview.lights.brightness_pct = 17;
    preview.save(&f.path()).unwrap();
    let mut app = Session::resident(path.clone()).unwrap();
    assert_eq!(app.initial_lights(), Ok(Config::default().lights));
    let defaults = app.open().unwrap();
    assert!(!defaults.start_at_login);
    let mut draft = Draft::from_config(&defaults);
    draft.brightness = "42".into();
    draft.white = "7".into();
    draft.idle = false;
    draft.dim_seconds = "5".into();
    draft.dim_factor = "20".into();
    draft.off_seconds = "30".into();
    app.cancel(true).unwrap();
    assert!(!path.exists());
    assert_eq!(app.open().unwrap(), defaults);
    let saved = draft.apply(&defaults).unwrap();
    app.save(saved.clone()).unwrap();
    let disk = fs::read_to_string(&path).unwrap();
    let parsed: toml::Table = toml::from_str(&disk).unwrap();
    assert_eq!(parsed.len(), 1);
    assert!(parsed.contains_key("lights"));
    assert_eq!(app.open().unwrap(), saved);
    app.cancel(true).unwrap();
    let mut reopened = Session::resident(path.clone()).unwrap();
    assert_eq!(reopened.initial_lights(), Ok(saved.lights));
    let mut second = reopened.open().unwrap();
    second.lights.brightness_pct = 80;
    reopened.save(second.clone()).unwrap();
    assert_eq!(
        Session::resident(path).unwrap().initial_lights(),
        Ok(second.lights)
    );
    assert_eq!(Config::load(&f.path()), Ok(preview));
}

#[test]
fn rejected_staged_lighting_never_replaces_the_live_file_or_leaves_a_temp() {
    let f = Folder::new();
    let path = f.0.join("settings.toml");
    let mut app = Session::resident(path.clone()).unwrap();
    let mut current = app.open().unwrap();
    current.lights.brightness_pct = 44;
    app.save(current.clone()).unwrap();
    let original = fs::read(&path).unwrap();
    let replacement = Lighting {
        lights: Config::default().lights,
    };
    let result = save_verified(&path, &replacement, |stage| {
        assert_ne!(stage, path);
        assert_eq!(
            read(stage, Format::Resident).unwrap().unwrap().lights,
            replacement.lights
        );
        false
    });
    assert_eq!(result, Err(ConfigError::Write));
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(app.open().unwrap(), current);
    assert_eq!(fs::read_dir(&f.0).unwrap().count(), 1);
}

#[test]
fn resident_cannot_save_hidden_options_or_replace_invalid_or_changed_files() {
    let f = Folder::new();
    let path = f.0.join("settings.toml");
    let mut app = Session::resident(path.clone()).unwrap();
    let base = app.open().unwrap();
    let mut edited = base.clone();
    edited.actions.normal[0] = NormalAction::None;
    assert!(app.save(edited).is_err());
    let mut edited = base.clone();
    edited.start_at_login = true;
    assert!(app.save(edited).is_err());
    let mut edited = base.clone();
    edited.lights.charge_half_period_ms += 1;
    assert!(app.save(edited).is_err());
    assert!(!path.exists());
    let mut bad_lights = base.lights;
    bad_lights.brightness_pct = 101;
    let good = toml::to_string(&Lighting {
        lights: base.lights,
    })
    .unwrap();
    for text in [
        toml::to_string(&base).unwrap(),
        format!("start_at_login = true\n{good}"),
        format!("{good}\n[devices]\nenable_mouse_control = false\n"),
        toml::to_string(&Lighting { lights: bad_lights }).unwrap(),
        "[lights]\nbrightness_pct = 30".into(),
    ] {
        fs::write(&path, &text).unwrap();
        assert!(matches!(
            Session::resident(path.clone()),
            Err(Error::File(_))
        ));
        assert!(app.save(base.clone()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    fs::write(&path, &good).unwrap();
    assert!(app.save(base).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), good);
}

#[test]
fn apply_reads_only_saved_lights_and_never_creates_or_repairs_a_preview() {
    let folder = Folder::new();
    let path = folder.path();
    assert_eq!(saved_lights(&path), Err(Error::Missing));
    assert_eq!(folder.start().initial_lights(), Err(Error::Missing));
    assert!(!path.exists());
    let mut initial = Config::default();
    initial.lights.colors.orange = [200, 90, 10];
    initial.save(&path).unwrap();
    let mut editor = folder.start();
    let mut config = editor.open().unwrap();
    config.lights.brightness_pct = 53;
    editor.save(config.clone()).unwrap();
    editor.open().unwrap();
    editor.cancel(true).unwrap();
    assert!(editor.finish(End::Exit).unwrap().passed());
    let saved = fs::read(&path).unwrap();
    assert_eq!(saved_lights(&path), Ok(config.lights));
    assert_eq!(folder.start().initial_lights(), Ok(config.lights));
    assert_eq!(fs::read(&path).unwrap(), saved);
    for invalid in [b"broken".to_vec(), vec![0; 65_537]] {
        fs::write(&path, &invalid).unwrap();
        assert!(matches!(saved_lights(&path), Err(Error::File(_))));
        assert_eq!(fs::read(&path).unwrap(), invalid);
    }
    assert!(matches!(saved_lights(&folder.0), Err(Error::File(_))));
}

#[test]
fn settings_3c9f5de_matches_saved_reopened_and_cancelled_edit() {
    // The Windows report contains no field names or values. Use a synthetic
    // edit and its inverse to replay the sequence in an isolated folder.
    let folder = Folder::new();
    let mut app = folder.start();
    let initial = app.open().unwrap();
    let mut form = Draft::from_config(&initial);
    form.idle = !form.idle;
    let saved = form.apply(&initial).unwrap();
    app.save(saved.clone()).unwrap();
    let reopened = app.open().unwrap();
    assert_eq!(reopened, saved);
    let original = Draft::from_config(&reopened);
    let mut edited = original.clone();
    edited.idle = !edited.idle;
    app.cancel(edited != original).unwrap();
    let report = app.finish(End::Exit).unwrap();
    assert!(report.passed());
    assert_eq!(Config::load(&folder.path()).unwrap(), saved);

    let mut lines = include_str!("../../tests/fixtures/settings-3c9f5de.txt").lines();
    // The HID counter is a separate observation from the Windows CLI.
    assert_eq!(lines.next(), Some("Glance HID write attempts=0"));
    assert_eq!(
        lines.by_ref().take(2).collect::<Vec<_>>().join("\n"),
        report.to_string()
    );
    assert_eq!(lines.next_back(), Some("ExitCode=0"));
}

#[test]
fn save_reopen_discard_and_restart_touch_only_preview() {
    let f = Folder::new();
    let real = f.0.join("config.toml");
    fs::write(&real, "existing").unwrap();
    let mut app = f.start();
    let initial = app.open().unwrap();
    assert!(!initial.start_at_login);
    let mut form = Draft::from_config(&initial);
    assert_eq!(form.normal, [0, 1, 2, 3, 4, 5]);
    form.brightness = "60".into();
    form.white = "20".into();
    form.idle = false;
    form.normal[5] = 6;
    let saved = form.apply(&initial).unwrap();
    app.save(saved.clone()).unwrap();
    let content = fs::read(f.path()).unwrap();
    let reopened = app.open().unwrap();
    assert_eq!(reopened, saved);
    let mut second = Draft::from_config(&reopened);
    second.brightness = "10".into();
    assert!(second != form);
    app.cancel(second != form).unwrap();
    let result = app.finish(End::Exit).unwrap();
    assert!(result.passed());
    assert!(
        result
            .to_string()
            .contains("opened=2 saved=1 reloaded=1 cancelled=1")
    );
    assert_eq!(fs::read(f.path()).unwrap(), content);
    assert_eq!(fs::read_to_string(real).unwrap(), "existing");
    assert_eq!(f.start().open().unwrap(), saved);
    assert_eq!(saved.actions.normal[5], NormalAction::None);
    assert_eq!(saved.actions.terminal, initial.actions.terminal);
}

#[test]
fn invalid_numbers_order_and_actions_never_change_the_base() {
    let cfg = Config::default();
    let mut form = Draft::from_config(&cfg);
    for text in [
        "", "1.2", "-1", "+1", " 10", "101", "65536", "1\n", "백", "９",
    ] {
        form.brightness = text.into();
        assert!(form.apply(&cfg).is_err());
        assert_eq!(form.preview(&cfg), None);
    }
    form.brightness = "100".into();
    form.white = "101".into();
    assert!(form.apply(&cfg).is_err());
    form.white = "0".into();
    form.dim_factor = "101".into();
    assert!(form.apply(&cfg).is_err());
    form.dim_factor = "0".into();
    for (dim, off) in [
        ("0", "3"),
        ("1", "1"),
        ("30", "29"),
        ("5", "86401"),
        ("86400", "86400"),
    ] {
        form.dim_seconds = dim.into();
        form.off_seconds = off.into();
        assert!(form.apply(&cfg).is_err());
    }
    form.dim_seconds = "86399".into();
    form.off_seconds = "86400".into();
    assert!(form.apply(&cfg).is_ok());
    for index in [ACTIONS.len(), usize::MAX] {
        form.normal[0] = index;
        assert!(form.apply(&cfg).is_err());
    }
    assert_eq!(cfg, Config::default());
}

#[test]
fn preview_is_scaled_by_the_same_logical_light_renderer() {
    let cfg = Config::default();
    let mut form = Draft::from_config(&cfg);
    assert_eq!(
        form.preview(&cfg),
        Some([[67, 131, 204], [204, 122, 50], [31; 3]])
    );
    form.brightness = "0".into();
    assert_eq!(form.preview(&cfg), Some([[0; 3]; 3]));
    form.brightness = "100".into();
    form.white = "100".into();
    assert_eq!(
        form.preview(&cfg),
        Some([cfg.lights.colors.blue, cfg.lights.colors.orange, [255; 3]])
    );
}

#[test]
fn all_allowlisted_actions_round_trip_without_enabling_other_features() {
    let mut cfg = Config::default();
    cfg.devices.transport = "bluetooth_le".to_string();
    cfg.ssh.host = "example.invalid".into();
    for (index, &choice) in CHOICES.iter().enumerate() {
        let mut form = Draft::from_config(&cfg);
        form.normal.fill(index);
        let next = form.apply(&cfg).unwrap();
        assert_eq!(next.actions.normal, [choice; 6]);
        assert!(Draft::from_config(&next) == form);
        assert_eq!(
            (next.ssh, next.devices),
            (cfg.ssh.clone(), cfg.devices.clone())
        );
    }
    let f = Folder::new();
    cfg.save(&f.path()).unwrap();
    let mut app = f.start();
    let mut forbidden = app.open().unwrap();
    forbidden.devices.enable_mouse_control = true;
    assert!(app.save(forbidden).is_err());
    app.cancel(true).unwrap();
    assert_eq!(cfg, f.start().open().unwrap());
}

#[test]
fn cancel_without_save_and_invalid_order_leave_no_file() {
    let f = Folder::new();
    let mut app = f.start();
    assert!(app.save(Config::default()).is_err());
    assert!(app.cancel(false).is_err());
    app.open().unwrap();
    assert!(app.open().is_err());
    app.cancel(true).unwrap();
    assert!(!app.finish(End::Exit).unwrap().passed());
    assert!(!f.path().exists());
}

#[test]
fn unchanged_save_or_clean_cancel_or_interruption_cannot_pass() {
    for (change, dirty, end) in [
        (false, true, End::Exit),
        (true, false, End::Exit),
        (true, true, End::Interrupted),
        (true, true, End::Deadline),
    ] {
        let f = Folder::new();
        let mut app = f.start();
        let mut first = app.open().unwrap();
        if change {
            first.lights.brightness_pct = 3;
        }
        app.save(first).unwrap();
        app.open().unwrap();
        app.cancel(dirty).unwrap();
        assert!(!app.finish(end).unwrap().passed());
    }
}

#[test]
fn stale_and_invalid_files_are_not_overwritten_or_echoed() {
    let f = Folder::new();
    let mut app = f.start();
    let cfg = app.open().unwrap();
    fs::write(f.path(), "sensitive-data").unwrap();
    let why = app.save(cfg).unwrap_err();
    assert!(!why.contains("sensitive"));
    assert!(app.cancel(true).is_err());
    assert!(matches!(
        Session::start(f.path()),
        Err(Error::File(ConfigError::Format { .. }))
    ));
    assert_eq!(fs::read_to_string(f.path()).unwrap(), "sensitive-data");
    Config::default().save(&f.path()).unwrap();
    let mut app = f.start();
    let cfg = app.open().unwrap();
    fs::remove_file(f.path()).unwrap();
    assert!(app.save(cfg).is_err());
    assert!(matches!(app.cancel(true), Err(Error::Changed)));
    assert!(!f.path().exists());
}

#[test]
fn repeated_open_cancel_and_final_check_do_not_mutate_settings() {
    let f = Folder::new();
    let mut app = f.start();
    let mut cfg = app.open().unwrap();
    cfg.lights.off_after_seconds += 1;
    app.save(cfg.clone()).unwrap();
    for _ in 0..20 {
        assert_eq!(app.open().unwrap(), cfg);
        app.cancel(true).unwrap();
    }
    assert_eq!(app.summary.reloads, 20);
    Config::default().save(&f.path()).unwrap();
    assert!(matches!(app.finish(End::Exit), Err(Error::Changed)));
}

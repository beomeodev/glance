//! Complete v1 files only. A truncated file must never silently reset user choices.
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::IpAddr;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub schema_version: u32,
    pub language: String,
    pub start_at_login: bool,
    pub error_log: bool,
    pub devices: Devices,
    pub lights: Lights,
    pub metrics: Metrics,
    pub ssh: Ssh,
    pub mouse: Mouse,
    pub actions: Actions,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Devices {
    pub keyboard: String,
    pub mouse: String,
    pub transport: String,
    pub enable_keyboard_control: bool,
    pub enable_mouse_control: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Lights {
    pub brightness_pct: u8,
    pub unassigned_white_pct: u8,
    pub idle_enabled: bool,
    pub dim_after_seconds: u64,
    pub dim_factor_pct: u8,
    pub off_after_seconds: u64,
    pub charge_half_period_ms: u64,
    pub colors: Colors,
}

pub type Rgb = [u8; 3];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Colors {
    #[serde(with = "hex")]
    pub blue: Rgb,
    #[serde(with = "hex")]
    pub orange: Rgb,
    #[serde(with = "hex")]
    pub green: Rgb,
    #[serde(with = "hex")]
    pub red: Rgb,
    #[serde(with = "hex")]
    pub yellow: Rgb,
    #[serde(with = "hex")]
    pub unknown: Rgb,
}

mod hex {
    use super::Rgb;
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>([r, g, b]: &Rgb, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("#{r:02X}{g:02X}{b:02X}"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Rgb, D::Error> {
        let value = String::deserialize(d)?;
        let digits = value
            .strip_prefix('#')
            .filter(|text| text.len() == 6 && text.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| D::Error::custom("expected #RRGGBB"))?;
        let [_, r, g, b] = u32::from_str_radix(digits, 16)
            .map_err(D::Error::custom)?
            .to_be_bytes();
        Ok([r, g, b])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Metrics {
    pub sample_seconds: u64,
    pub gpu_enabled: bool,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ssh {
    pub host: String,
    pub port: u16,
    pub period_seconds: u64,
    pub timeout_ms: u64,
    pub failure_threshold: u8,
    pub allow_co: bool,
}

impl fmt::Debug for Ssh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ssh").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mouse {
    pub battery_refresh_seconds: u64,
    pub hold_delay_ms: u64,
    pub repeat_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NormalAction {
    Chatgpt,
    Terminal,
    Snip,
    ClipboardHistory,
    Dictation,
    Crown,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Actions {
    pub normal: [NormalAction; 6],
    pub terminal: [String; 6],
    pub dial_scroll_lines: u8,
    pub dial_press: String,
}

/// Keep paths, source lines and TOML error messages out of diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    Read,
    Write,
    Format { line: usize },
    Invalid(&'static str),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read => write!(f, "설정을 읽지 못했습니다"),
            Self::Write => write!(f, "설정을 저장하지 못했습니다"),
            Self::Format { line } => write!(f, "설정 {line}행의 형식 또는 항목을 확인하세요"),
            Self::Invalid(field) => write!(f, "{field} 값을 확인하세요"),
        }
    }
}

impl std::error::Error for ConfigError {}

fn valid_host(host: &str) -> bool {
    if host.is_empty() || host.parse::<IpAddr>().is_ok() {
        return true;
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    name.len() <= 253
        && !name.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && name.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

impl Default for Config {
    fn default() -> Self {
        Self::parse(include_str!("../config.example.toml")).expect("checked-in v1 defaults")
    }
}

pub(crate) fn parse_toml<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, ConfigError> {
    toml::from_str(text).map_err(|err| {
        let offset = err.span().map_or(0, |span| span.start);
        let line = 1 + text.bytes().take(offset).filter(|&b| b == b'\n').count();
        ConfigError::Format { line }
    })
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let cfg: Self = parse_toml(text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        let lights = &self.lights;
        let ssh = &self.ssh;
        let mouse = &self.mouse;
        let actions = &self.actions;
        let checks = [
            ("schema_version", self.schema_version == 1),
            ("language", self.language == "ko-KR"),
            ("devices.keyboard", self.devices.keyboard == "1B1C:1B7C"),
            ("devices.mouse", self.devices.mouse == "MX Master 3S"),
            (
                "devices.transport",
                matches!(
                    self.devices.transport.as_str(),
                    "logi_bolt" | "bluetooth_le"
                ),
            ),
            ("lights.brightness_pct", lights.brightness_pct <= 100),
            (
                "lights.unassigned_white_pct",
                lights.unassigned_white_pct <= 100,
            ),
            ("lights.dim_factor_pct", lights.dim_factor_pct <= 100),
            (
                "lights.dim_after_seconds",
                (1..=86400).contains(&lights.dim_after_seconds),
            ),
            (
                "lights.off_after_seconds",
                lights.off_after_seconds > lights.dim_after_seconds
                    && lights.off_after_seconds <= 86400,
            ),
            (
                "lights.charge_half_period_ms",
                (100..=60000).contains(&lights.charge_half_period_ms),
            ),
            (
                "metrics.sample_seconds",
                (1..=3600).contains(&self.metrics.sample_seconds),
            ),
            ("ssh.host", valid_host(&ssh.host)),
            ("ssh.port", ssh.port != 0),
            (
                "ssh.period_seconds",
                (1..=86400).contains(&ssh.period_seconds),
            ),
            (
                "ssh.timeout_ms",
                (100..=60000).contains(&ssh.timeout_ms)
                    && ssh.timeout_ms < ssh.period_seconds.saturating_mul(1000),
            ),
            ("ssh.failure_threshold", ssh.failure_threshold != 0),
            (
                "mouse.battery_refresh_seconds",
                (1..=86400).contains(&mouse.battery_refresh_seconds),
            ),
            (
                "mouse.hold_delay_ms",
                (100..=5000).contains(&mouse.hold_delay_ms),
            ),
            ("mouse.repeat_ms", (30..=2000).contains(&mouse.repeat_ms)),
            (
                "actions.terminal",
                actions.terminal == ["co1", "co2", "co3", "co4", "co5", "none"],
            ),
            (
                "actions.dial_scroll_lines",
                (1..=100).contains(&actions.dial_scroll_lines),
            ),
            ("actions.dial_press", actions.dial_press == "play_pause"),
        ];
        for (field, valid) in checks {
            if !valid {
                return Err(ConfigError::Invalid(field));
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        Self::parse(&fs::read_to_string(path).map_err(|_| ConfigError::Read)?)
    }

    pub fn reload(&mut self, path: &Path) -> Result<(), ConfigError> {
        *self = Self::load(path)?;
        Ok(())
    }

    /// Caller chooses the local directory. Only replace after validating the staged file.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        save_verified(path, self, |temp| Self::load(temp).as_ref() == Ok(self))
    }
}

/// Full configs and standalone resident lighting settings both validate
/// their own schema on disk before replacing the destination.
pub(crate) fn save_verified(
    path: &Path,
    value: &impl Serialize,
    verify: impl FnOnce(&Path) -> bool,
) -> Result<(), ConfigError> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let text = toml::to_string_pretty(value).map_err(|_| ConfigError::Write)?;
    let dir = path.parent().ok_or(ConfigError::Write)?;
    let temp = dir.join(format!(
        ".glance-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp).map_err(|_| ConfigError::Write)?;
    let result = (|| {
        file.write_all(text.as_bytes())
            .map_err(|_| ConfigError::Write)?;
        file.sync_all().map_err(|_| ConfigError::Write)?;
        drop(file);
        if !verify(&temp) {
            return Err(ConfigError::Write);
        }
        fs::rename(&temp, path).map_err(|_| ConfigError::Write)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

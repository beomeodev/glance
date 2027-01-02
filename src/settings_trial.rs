//! Settings editor sessions. The preview uses the ordinary logical lighting
//! renderer. This module cannot create a device session or dispatch an action.
use crate::{
    config::{Config, ConfigError, Lights, NormalAction, Rgb, parse_toml, save_verified},
    lights::{Dashboard, Focus, Key, Language},
};
use std::{fmt, fs, io, path::PathBuf};

pub(crate) const ACTIONS: [&str; 7] = [
    "ChatGPT",
    "새 터미널",
    "영역 캡처",
    "클립보드 기록",
    "음성 입력",
    "Crown",
    "미할당",
];

const CHOICES: [NormalAction; ACTIONS.len()] = [
    NormalAction::Chatgpt,
    NormalAction::Terminal,
    NormalAction::Snip,
    NormalAction::ClipboardHistory,
    NormalAction::Dictation,
    NormalAction::Crown,
    NormalAction::None,
];

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Draft {
    pub brightness: String,
    pub white: String,
    pub idle: bool,
    pub dim_seconds: String,
    pub dim_factor: String,
    pub off_seconds: String,
    pub normal: [usize; 6],
}

fn number(text: &str, min: u64, max: u64, error: &'static str) -> Result<u64, &'static str> {
    if text.is_empty() || !text.bytes().all(|v| v.is_ascii_digit()) {
        return Err(error);
    }
    text.parse()
        .ok()
        .filter(|n| (min..=max).contains(n))
        .ok_or(error)
}

impl Draft {
    pub(crate) fn from_config(config: &Config) -> Self {
        let lights = &config.lights;
        Self {
            brightness: lights.brightness_pct.to_string(),
            white: lights.unassigned_white_pct.to_string(),
            idle: lights.idle_enabled,
            dim_seconds: lights.dim_after_seconds.to_string(),
            dim_factor: lights.dim_factor_pct.to_string(),
            off_seconds: lights.off_after_seconds.to_string(),
            normal: config.actions.normal.map(|item| {
                CHOICES
                    .iter()
                    .position(|&entry| entry == item)
                    .expect("all normal actions listed")
            }),
        }
    }

    pub(crate) fn apply(&self, base: &Config) -> Result<Config, &'static str> {
        let mut next = base.clone();
        let lights = &mut next.lights;
        lights.brightness_pct = number(
            &self.brightness,
            0,
            100,
            "전체 밝기는 0~100 사이의 정수로 입력하세요.",
        )? as u8;
        lights.unassigned_white_pct = number(
            &self.white,
            0,
            100,
            "미할당 백색은 0~100 사이의 정수로 입력하세요.",
        )? as u8;
        lights.idle_enabled = self.idle;
        lights.dim_after_seconds = number(
            &self.dim_seconds,
            1,
            86_399,
            "감광 시간은 1~86399초 사이의 정수로 입력하세요.",
        )?;
        lights.dim_factor_pct = number(
            &self.dim_factor,
            0,
            100,
            "감광 밝기는 0~100 사이의 정수로 입력하세요.",
        )? as u8;
        lights.off_after_seconds = number(
            &self.off_seconds,
            2,
            86_400,
            "소등 시간은 2~86400초 사이의 정수로 입력하세요.",
        )?;
        if lights.off_after_seconds <= lights.dim_after_seconds {
            return Err("소등 시간은 감광 시간보다 길어야 합니다.");
        }
        for (key, index) in next.actions.normal.iter_mut().zip(self.normal) {
            *key = *CHOICES
                .get(index)
                .ok_or("일반 G키 동작을 목록에서 선택하세요.")?;
        }
        next.validate().map_err(|_| "설정값을 확인하세요.")?;
        Ok(next)
    }

    pub(crate) fn preview(&self, base: &Config) -> Option<[Rgb; 3]> {
        let lights = self.apply(base).ok()?.lights;
        let mut board = Dashboard::default();
        let generation = board.focus_changed();
        let mut frame = |language| {
            board.ime(
                generation,
                0,
                Focus {
                    language,
                    overwrite: None,
                },
            );
            board.frame(&lights, 0)
        };
        let korean = frame(Language::Korean);
        let english = frame(Language::English);
        Some([
            korean.color(Key::Character('A')),
            english.color(Key::Character('A')),
            korean.color(Key::Other),
        ])
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Error {
    File(ConfigError),
    Missing,
    Changed,
    Location,
    Windows(u32),
    Cancelled,
    State,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum End {
    Exit,
    Interrupted,
    Deadline,
}

#[derive(Default)]
pub struct Summary {
    windows: usize,
    saves: usize,
    reloads: usize,
    cancellations: usize,
    changed_save: bool,
    reopened: bool,
    kept: bool,
    end: Option<End>,
}

impl Summary {
    pub fn passed(&self) -> bool {
        self.end == Some(End::Exit) && self.changed_save && self.reopened && self.kept
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Settings | opened={} saved={} reloaded={} cancelled={} | end={:?}",
            self.windows,
            self.saves,
            self.reloads,
            self.cancellations,
            self.end.unwrap_or(End::Interrupted)
        )?;
        write!(
            f,
            "Changed save={} reopened={} cancelled edit preserved={} | result={}",
            self.changed_save,
            self.reopened,
            self.kept,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

pub(crate) struct Session {
    file: PathBuf,
    format: Format,
    // None means the file did not exist. Never overwrite an
    // unreadable file or silently recreate one that vanished while editing.
    disk: Option<Config>,
    editing: bool,
    summary: Summary,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Preview,
    Resident,
}

/// The resident file carries lighting only. Device access and login are
/// separate consent decisions and cannot be configured through this file.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Lighting {
    lights: Lights,
}

fn read(file: &std::path::Path, format: Format) -> Result<Option<Config>, Error> {
    match fs::symlink_metadata(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.is_file() && meta.len() <= 65_536 => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    return Err(Error::Location);
                }
            }
            if format == Format::Preview {
                return Config::load(file).map(Some).map_err(Error::File);
            }
            let text = fs::read_to_string(file).map_err(|_| Error::File(ConfigError::Read))?;
            let Lighting { lights } = parse_toml(&text).map_err(Error::File)?;
            let config = Config {
                lights,
                start_at_login: false,
                ..Config::default()
            };
            config.validate().map_err(Error::File)?;
            Ok(Some(config))
        }
        _ => Err(Error::File(ConfigError::Read)),
    }
}

/// A separate process may only use a validated, previously saved preview.
/// Never substitute the editor's first-run defaults for a missing file.
pub(crate) fn saved_lights(file: &std::path::Path) -> Result<crate::config::Lights, Error> {
    Ok(read(file, Format::Preview)?.ok_or(Error::Missing)?.lights)
}

impl Session {
    pub(crate) fn start(file: PathBuf) -> Result<Self, Error> {
        Self::new(file, Format::Preview)
    }

    pub(crate) fn resident(file: PathBuf) -> Result<Self, Error> {
        Self::new(file, Format::Resident)
    }

    fn new(file: PathBuf, format: Format) -> Result<Self, Error> {
        Ok(Self {
            disk: read(&file, format)?,
            format,
            file,
            editing: false,
            summary: Summary::default(),
        })
    }

    pub(crate) fn initial_lights(&self) -> Result<Lights, Error> {
        match (&self.disk, self.format) {
            (Some(config), _) => Ok(config.lights),
            (None, Format::Resident) => Ok(self.current().lights),
            (None, Format::Preview) => Err(Error::Missing),
        }
    }

    fn current(&self) -> Config {
        self.disk.clone().unwrap_or_else(|| Config {
            start_at_login: false,
            ..Config::default()
        })
    }

    fn verify(&self) -> Result<(), Error> {
        if read(&self.file, self.format)? != self.disk {
            return Err(Error::Changed);
        }
        Ok(())
    }

    pub(crate) fn open(&mut self) -> Result<Config, Error> {
        if self.editing {
            return Err(Error::State);
        }
        self.verify()?;
        if self.summary.saves > 0 {
            self.summary.reloads += 1;
            self.summary.reopened = self.summary.changed_save;
        }
        self.summary.windows += 1;
        self.editing = true;
        Ok(self.current())
    }

    pub(crate) fn save(&mut self, next: Config) -> Result<(), &'static str> {
        let base = self.current();
        if !self.editing
            || self.format == Format::Resident && next.actions != base.actions
            || Draft::from_config(&next).apply(&base)? != next
        {
            return Err("편집할 수 있는 항목만 저장하세요.");
        }
        self.verify()
            .map_err(|_| "파일이 변경됐습니다. Glance를 다시 시작하세요.")?;
        match self.format {
            Format::Preview => next.save(&self.file),
            Format::Resident => save_verified(
                &self.file,
                &Lighting {
                    lights: next.lights,
                },
                |temp| read(temp, Format::Resident).ok().flatten().as_ref() == Some(&next),
            ),
        }
        .map_err(|_| "설정 파일을 저장하지 못했습니다.")?;
        if read(&self.file, self.format).ok().flatten().as_ref() != Some(&next) {
            return Err("저장된 설정을 다시 확인하지 못했습니다.");
        }
        self.summary.saves += 1;
        if base != next {
            self.summary.changed_save = true;
            self.summary.reopened = false;
            self.summary.kept = false;
        }
        self.disk = Some(next);
        self.editing = false;
        Ok(())
    }

    pub(crate) fn cancel(&mut self, changed: bool) -> Result<(), Error> {
        if !self.editing {
            return Err(Error::State);
        }
        self.verify()?;
        self.editing = false;
        self.summary.cancellations += 1;
        if changed && self.summary.reopened {
            self.summary.kept = true;
        }
        Ok(())
    }

    pub(crate) fn finish(mut self, end: End) -> Result<Summary, Error> {
        if end == End::Exit {
            if self.editing {
                return Err(Error::State);
            }
            self.verify()?;
        }
        self.summary.end = Some(end);
        Ok(self.summary)
    }
}

#[cfg(test)]
mod tests;

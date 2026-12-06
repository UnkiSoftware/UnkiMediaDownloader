//! Settings: stored in `%APPDATA%\UnkiMediaDownloader\settings.json`.
//! A missing or broken file silently falls back to defaults.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const APP_DIR_NAME: &str = "UnkiMediaDownloader";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    #[default]
    Best,
    #[serde(rename = "2160")]
    P2160,
    #[serde(rename = "1440")]
    P1440,
    #[serde(rename = "1080")]
    P1080,
    #[serde(rename = "720")]
    P720,
    #[serde(rename = "480")]
    P480,
    #[serde(rename = "360")]
    P360,
}

impl Quality {
    /// Maximum height, `None` for Best.
    pub fn height(self) -> Option<u32> {
        match self {
            Quality::Best => None,
            Quality::P2160 => Some(2160),
            Quality::P1440 => Some(1440),
            Quality::P1080 => Some(1080),
            Quality::P720 => Some(720),
            Quality::P480 => Some(480),
            Quality::P360 => Some(360),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Mp4,
    Mp3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Naming {
    /// `%(title).150B.%(ext)s`
    #[default]
    Original,
    /// `001.%(ext)s`
    Numbered,
    /// `001 - %(title).140B.%(ext)s`
    NumberedTitle,
}

impl Naming {
    /// Apply the "number with title" setting: Numbered becomes NumberedTitle.
    pub fn with_title(self, number_with_title: bool) -> Self {
        match self {
            Naming::Numbered if number_with_title => Naming::NumberedTitle,
            n => n,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Browser {
    Firefox,
    Edge,
    Chrome,
    Brave,
}

impl Browser {
    pub fn as_arg(self) -> &'static str {
        match self {
            Browser::Firefox => "firefox",
            Browser::Edge => "edge",
            Browser::Chrome => "chrome",
            Browser::Brave => "brave",
        }
    }
}

/// Options for one batch, sent by the UI with `start_batch`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadOptions {
    pub quality: Quality,
    pub format: Format,
    pub naming: Naming,
    pub out_dir: PathBuf,
    pub parallel: u8,
    pub cookies_from: Option<Browser>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub quality: Quality,
    pub format: Format,
    pub naming: Naming,
    /// With Numbered naming: `001 - Title.mp4` instead of `001.mp4`.
    pub number_with_title: bool,
    pub out_dir: PathBuf,
    pub parallel: u8,
    pub cookies_from: Option<Browser>,
    pub auto_update_ytdlp: bool,
    pub language: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            quality: Quality::Best,
            format: Format::Mp4,
            naming: Naming::Original,
            number_with_title: false,
            out_dir: default_out_dir(),
            parallel: 3,
            cookies_from: None,
            auto_update_ytdlp: true,
            language: "en".into(),
        }
    }
}

impl Settings {
    /// Clamp values a hand-edited file could break.
    pub fn sanitized(mut self) -> Self {
        self.parallel = self.parallel.clamp(1, 5);
        if self.naming == Naming::NumberedTitle {
            self.naming = Naming::Numbered;
            self.number_with_title = true;
        }
        if !self.out_dir.is_absolute() {
            self.out_dir = default_out_dir();
        }
        if !matches!(self.language.as_str(), "en" | "ru") {
            self.language = "en".into();
        }
        self
    }
}

/// `%APPDATA%\UnkiMediaDownloader` (roaming config).
pub fn config_dir() -> PathBuf {
    directories::BaseDirs::new()
        .map(|d| d.config_dir().join(APP_DIR_NAME))
        .unwrap_or_else(|| PathBuf::from(".").join(APP_DIR_NAME))
}

/// `%LOCALAPPDATA%\UnkiMediaDownloader` (tools, logs, deps.json).
pub fn local_data_dir() -> PathBuf {
    directories::BaseDirs::new()
        .map(|d| d.data_local_dir().join(APP_DIR_NAME))
        .unwrap_or_else(|| PathBuf::from(".").join(APP_DIR_NAME))
}

pub fn log_dir() -> PathBuf {
    local_data_dir().join("logs")
}

/// `Downloads\UnkiMediaDownloader`.
pub fn default_out_dir() -> PathBuf {
    let base = directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(Path::to_path_buf))
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(APP_DIR_NAME)
}

fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

pub fn load() -> Settings {
    load_from(&settings_path())
}

pub fn load_from(path: &Path) -> Settings {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Settings>(&bytes).ok())
        .unwrap_or_default()
        .sanitized()
}

pub fn save(settings: &Settings) -> std::io::Result<()> {
    save_to(&settings_path(), settings)
}

pub fn save_to(path: &Path, settings: &Settings) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let json = serde_json::to_vec_pretty(settings).map_err(std::io::Error::other)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(&json)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_file_falls_back_to_defaults() {
        let dir = std::env::temp_dir().join(format!("umd-settings-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("settings.json");
        fs::write(&p, b"{ not json").unwrap();
        let s = load_from(&p);
        assert_eq!(s.parallel, 3);
        assert_eq!(s.quality, Quality::Best);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_file_keeps_known_fields_and_clamps() {
        let dir = std::env::temp_dir().join(format!("umd-settings-p-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("settings.json");
        fs::write(&p, br#"{"format":"mp3","parallel":42,"quality":"720"}"#).unwrap();
        let s = load_from(&p);
        assert_eq!(s.format, Format::Mp3);
        assert_eq!(s.quality, Quality::P720);
        assert_eq!(s.parallel, 5);
        assert!(s.auto_update_ytdlp);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn number_with_title_upgrades_numbered_only() {
        assert_eq!(Naming::Numbered.with_title(true), Naming::NumberedTitle);
        assert_eq!(Naming::Numbered.with_title(false), Naming::Numbered);
        assert_eq!(Naming::Original.with_title(true), Naming::Original);
        assert_eq!(
            Naming::NumberedTitle.with_title(false),
            Naming::NumberedTitle
        );
    }

    #[test]
    fn round_trip_with_unicode_path() {
        let dir = std::env::temp_dir().join(format!("umd-settings-u-{}", std::process::id()));
        let mut s = Settings {
            out_dir: dir.join("Видео שלום 🎬"),
            naming: Naming::Numbered,
            number_with_title: true,
            ..Settings::default()
        };
        let p = dir.join("settings.json");
        save_to(&p, &s).unwrap();
        let back = load_from(&p);
        assert_eq!(back.out_dir, s.out_dir);
        assert_eq!(back.naming, Naming::Numbered);
        assert!(back.number_with_title);
        s.parallel = 5;
        save_to(&p, &s).unwrap();
        assert_eq!(load_from(&p).parallel, 5);
        let _ = fs::remove_dir_all(&dir);
    }
}

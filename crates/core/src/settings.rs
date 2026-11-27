//! The plain `settings.toml` file.
//!
//! Hard rule 5: this file may hold only settings with no machine data, such as the window
//! size and the auto-lock time. Never add a host, user, session name, location or anything
//! else about the user's machines here; that belongs in the vault.

use std::io;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Auto-lock time used when the user has not chosen one (spec F9).
pub const DEFAULT_AUTO_LOCK_MINUTES: u32 = 15;

/// The auto-lock times offered in Settings, in minutes. There is deliberately no "never".
pub const AUTO_LOCK_CHOICES: [u32; 9] = [1, 2, 5, 10, 15, 30, 60, 120, 240];

const MIN_AUTO_LOCK_MINUTES: u32 = 1;
const MAX_AUTO_LOCK_MINUTES: u32 = 240;

/// App settings that contain no machine data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Lock after this many minutes without keyboard or mouse input.
    pub auto_lock_minutes: u32,
    /// Main window size from the last run, if known.
    pub window: Option<WindowSize>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_lock_minutes: DEFAULT_AUTO_LOCK_MINUTES,
            window: None,
        }
    }
}

/// Main window size in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowSize {
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

/// Why a settings file could not be read.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("could not read the settings file: {0}")]
    Io(#[from] io::Error),
    #[error("the settings file is not valid: {0}")]
    Parse(String),
}

impl Settings {
    /// The auto-lock time, kept between 1 and 240 minutes whatever the file says.
    pub fn auto_lock_after(&self) -> Duration {
        let minutes = self
            .auto_lock_minutes
            .clamp(MIN_AUTO_LOCK_MINUTES, MAX_AUTO_LOCK_MINUTES);
        Duration::from_secs(u64::from(minutes) * 60)
    }

    /// Parses TOML text.
    pub fn from_toml(text: &str) -> Result<Self, SettingsError> {
        toml::from_str(text).map_err(|err| SettingsError::Parse(err.to_string()))
    }

    /// Writes TOML text.
    pub fn to_toml(&self) -> String {
        // Serializing this plain struct cannot fail; fall back to an empty file just in case.
        toml::to_string(self).unwrap_or_default()
    }

    /// Reads the settings file. A missing file gives the defaults.
    pub fn load(path: &Path) -> Result<Self, SettingsError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(SettingsError::Io(err)),
        }
    }

    /// Writes the settings file atomically: a temp file next to it, then a rename.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.to_toml())?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let settings = Settings::default();
        assert_eq!(settings.auto_lock_minutes, 15);
        assert_eq!(settings.auto_lock_after(), Duration::from_secs(15 * 60));
        assert!(AUTO_LOCK_CHOICES.contains(&DEFAULT_AUTO_LOCK_MINUTES));
    }

    #[test]
    fn auto_lock_is_clamped() {
        let zero = Settings {
            auto_lock_minutes: 0,
            ..Settings::default()
        };
        assert_eq!(zero.auto_lock_after(), Duration::from_secs(60));
        let huge = Settings {
            auto_lock_minutes: 100_000,
            ..Settings::default()
        };
        assert_eq!(huge.auto_lock_after(), Duration::from_secs(240 * 60));
    }

    #[test]
    fn toml_round_trip_and_partial_files() {
        let settings = Settings {
            auto_lock_minutes: 5,
            window: Some(WindowSize {
                width: 1200.0,
                height: 760.0,
                maximized: false,
            }),
        };
        assert_eq!(
            Settings::from_toml(&settings.to_toml()).expect("parse"),
            settings
        );
        // Unknown keys and missing keys are both fine.
        let partial = Settings::from_toml("future_option = true\n").expect("parse");
        assert_eq!(partial, Settings::default());
        assert!(Settings::from_toml("auto_lock_minutes = \"soon\"").is_err());
    }

    #[test]
    fn load_and_save() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        assert_eq!(
            Settings::load(&path).expect("missing file"),
            Settings::default()
        );
        let settings = Settings {
            auto_lock_minutes: 30,
            window: None,
        };
        settings.save(&path).expect("save");
        assert_eq!(Settings::load(&path).expect("load"), settings);
        assert!(!path.with_extension("toml.tmp").exists());
    }
}

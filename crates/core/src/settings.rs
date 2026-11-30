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
    /// Terminal options (spec F3).
    pub terminal: TerminalSettings,
    /// Close every SSH session when shellf locks. Off by default: sessions keep running
    /// while locked (spec F9 "Auto-lock").
    pub disconnect_on_lock: bool,
    /// Themes (spec F11). Theme names only.
    pub appearance: AppearanceSettings,
    /// The sessions sidebar (spec F1).
    pub sidebar: SidebarSettings,
    /// Keyword highlighting (spec F12). Set ids only, never names or patterns.
    pub highlight: HighlightSettings,
    /// Remote monitoring bar under each terminal (decision 141). The figures themselves are
    /// machine data and never stored.
    pub remote_monitoring: bool,
    /// The note that a macro recording keeps everything typed (passwords too) was shown.
    pub macro_record_notice_seen: bool,
    /// The user picked a window theme in Settings: Windows high-contrast mode no longer
    /// switches to the high-contrast window theme by itself.
    pub app_theme_chosen: bool,
}

/// Keyword highlighting switches that hold no machine data: which sets are on or off for
/// every session (folders and sessions can still change it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HighlightSettings {
    /// Highlighting as a whole; off draws every terminal as the program sent it.
    pub enabled: bool,
    pub sets: crate::highlight::HighlightChoice,
}

impl Default for HighlightSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            sets: Default::default(),
        }
    }
}

/// The built-in theme used when nothing else is chosen.
pub const DEFAULT_THEME: &str = "Campbell";

/// Themes (spec F11). No machine data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    /// Terminal theme for sessions whose session and folders set none.
    pub terminal_theme: String,
    /// Window theme (decision 150): [`WARM_WINDOW_THEME`], [`WARM_LIGHT_WINDOW_THEME`],
    /// [`FOLLOW_TERMINAL_THEME`] (spec F11 "App and terminal") or a terminal theme's name.
    pub app_theme: String,
    /// Interface size in percent (decision 152): every size of the window chrome is
    /// multiplied by it. The terminal font size is separate.
    pub interface_size: u16,
}

/// The built-in dark window theme, the default (decision 150).
pub const WARM_WINDOW_THEME: &str = "shellf Warm";
/// The built-in light window theme (decision 150).
pub const WARM_LIGHT_WINDOW_THEME: &str = "shellf Warm Light";
/// `app_theme` value meaning "derive the window colours from the terminal theme".
pub const FOLLOW_TERMINAL_THEME: &str = "follow-terminal";

/// Interface sizes offered in Settings → Appearance, in percent (decision 152).
pub const INTERFACE_SIZE_CHOICES: [u16; 5] = [85, 90, 100, 110, 125];
/// Interface size used when the user has not chosen one.
pub const DEFAULT_INTERFACE_SIZE: u16 = 90;
/// The smallest and largest interface size (the Settings slider's ends).
pub const INTERFACE_SIZE_RANGE: (u16, u16) = (75, 150);
/// One step of the slider and of Ctrl+= / Ctrl+- (decision 192).
pub const INTERFACE_SIZE_STEP: u16 = 5;

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            terminal_theme: DEFAULT_THEME.to_string(),
            app_theme: WARM_WINDOW_THEME.to_string(),
            interface_size: DEFAULT_INTERFACE_SIZE,
        }
    }
}

impl AppearanceSettings {
    /// True when the window colours follow the terminal theme.
    pub fn follows_terminal(&self) -> bool {
        self.app_theme == FOLLOW_TERMINAL_THEME || self.app_theme.trim().is_empty()
    }

    /// The interface size one step larger (`up`) or smaller, snapped to the step and kept
    /// in range.
    pub fn stepped_interface_size(&self, up: bool) -> u16 {
        let (min, max) = INTERFACE_SIZE_RANGE;
        let now = self.interface_size.clamp(min, max);
        let snapped = now / INTERFACE_SIZE_STEP * INTERFACE_SIZE_STEP;
        let next = if up {
            snapped + INTERFACE_SIZE_STEP
        } else if snapped < now {
            snapped
        } else {
            snapped.saturating_sub(INTERFACE_SIZE_STEP)
        };
        next.clamp(min, max)
    }

    /// The interface size as a factor (0.75 to 1.5), whatever the file says.
    pub fn interface_scale(&self) -> f32 {
        let percent = self
            .interface_size
            .clamp(INTERFACE_SIZE_RANGE.0, INTERFACE_SIZE_RANGE.1);
        f32::from(percent) / 100.0
    }
}

/// The sessions sidebar. No machine data (folder open/closed state lives in the vault).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarSettings {
    /// Open a saved session with one click instead of a double-click (decision 062).
    pub open_on_single_click: bool,
    /// Width of the left panel (sessions or SSH browser) in logical pixels at 100 %
    /// interface size; dragging its edge changes it (decision 153).
    pub width: f32,
}

/// Left panel width used when the user has not dragged it.
pub const DEFAULT_SIDEBAR_WIDTH: f32 = 250.0;
/// Narrowest and widest left panel.
pub const SIDEBAR_WIDTH_RANGE: (f32, f32) = (180.0, 520.0);

impl Default for SidebarSettings {
    fn default() -> Self {
        Self {
            open_on_single_click: false,
            width: DEFAULT_SIDEBAR_WIDTH,
        }
    }
}

impl SidebarSettings {
    /// The left panel width, kept within [`SIDEBAR_WIDTH_RANGE`] whatever the file says.
    pub fn width(&self) -> f32 {
        if self.width.is_finite() {
            self.width
                .clamp(SIDEBAR_WIDTH_RANGE.0, SIDEBAR_WIDTH_RANGE.1)
        } else {
            DEFAULT_SIDEBAR_WIDTH
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_lock_minutes: DEFAULT_AUTO_LOCK_MINUTES,
            window: None,
            terminal: TerminalSettings::default(),
            disconnect_on_lock: false,
            appearance: AppearanceSettings::default(),
            sidebar: SidebarSettings::default(),
            highlight: HighlightSettings::default(),
            remote_monitoring: true,
            macro_record_notice_seen: false,
            app_theme_chosen: false,
        }
    }
}

/// Terminal font size in points used when the user has not chosen one.
pub const DEFAULT_FONT_SIZE: f32 = 13.0;
/// Smallest and largest terminal font size (zoom limits).
pub const FONT_SIZE_RANGE: (f32, f32) = (6.0, 48.0);
/// Scrollback lines used when the user has not chosen a number (spec F3).
pub const DEFAULT_SCROLLBACK_LINES: u32 = 10_000;
/// The most scrollback lines allowed per terminal (memory budget, spec "Performance").
pub const MAX_SCROLLBACK_LINES: u32 = 100_000;

/// Terminal options (spec F3 and F2 "Keys"). No machine data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    /// Font size in points; Ctrl+= / Ctrl+- / Ctrl+scroll change it.
    pub font_size: f32,
    /// Lines kept above the visible screen.
    pub scrollback_lines: u32,
    /// Copy text as soon as it is selected.
    pub copy_on_select: bool,
    /// Right-click copies the selection, or pastes when nothing is selected.
    pub right_click_paste: bool,
    /// Ask before pasting text with more than one line.
    pub confirm_multiline_paste: bool,
    /// Backspace sends Ctrl+H (`^H`) instead of DEL (`^?`).
    pub backspace_sends_ctrl_h: bool,
    /// Command autocomplete at the shell prompt (decision 161): ghost text and Ctrl+Space.
    pub autocomplete: bool,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_size: DEFAULT_FONT_SIZE,
            scrollback_lines: DEFAULT_SCROLLBACK_LINES,
            copy_on_select: false,
            right_click_paste: true,
            confirm_multiline_paste: true,
            backspace_sends_ctrl_h: false,
            autocomplete: true,
        }
    }
}

impl TerminalSettings {
    /// The font size, kept within [`FONT_SIZE_RANGE`] whatever the file says.
    pub fn font_size(&self) -> f32 {
        if self.font_size.is_finite() {
            self.font_size.clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1)
        } else {
            DEFAULT_FONT_SIZE
        }
    }

    /// The scrollback length, at most [`MAX_SCROLLBACK_LINES`].
    pub fn scrollback_lines(&self) -> u32 {
        self.scrollback_lines.min(MAX_SCROLLBACK_LINES)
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
    fn appearance_and_panel_limits() {
        let mut a = AppearanceSettings::default();
        assert!(!a.follows_terminal());
        assert!(INTERFACE_SIZE_CHOICES.contains(&a.interface_size));
        assert!((a.interface_scale() - 0.9).abs() < 1e-6);
        a.interface_size = 1;
        assert!((a.interface_scale() - 0.75).abs() < 1e-6);
        assert_eq!(a.stepped_interface_size(false), 75);
        assert_eq!(a.stepped_interface_size(true), 80);
        a.interface_size = 92;
        assert_eq!(a.stepped_interface_size(true), 95);
        assert_eq!(a.stepped_interface_size(false), 90);
        a.interface_size = 150;
        assert_eq!(a.stepped_interface_size(true), 150);
        a.app_theme = FOLLOW_TERMINAL_THEME.into();
        assert!(a.follows_terminal());
        let mut s = SidebarSettings {
            width: f32::NAN,
            ..SidebarSettings::default()
        };
        assert_eq!(s.width(), DEFAULT_SIDEBAR_WIDTH);
        s.width = 5000.0;
        assert_eq!(s.width(), SIDEBAR_WIDTH_RANGE.1);
        // A file from before decision 150 (no window theme: it followed the terminal)
        // gets the new warm default.
        let old = Settings::from_toml("[appearance]\nterminal_theme = \"Nord\"\n").expect("parse");
        assert_eq!(old.appearance.app_theme, WARM_WINDOW_THEME);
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
            terminal: TerminalSettings {
                font_size: 15.5,
                scrollback_lines: 2_000,
                copy_on_select: true,
                right_click_paste: false,
                confirm_multiline_paste: false,
                backspace_sends_ctrl_h: true,
                autocomplete: false,
            },
            disconnect_on_lock: true,
            appearance: AppearanceSettings {
                terminal_theme: "Nord".into(),
                app_theme: "Solarized Light".into(),
                interface_size: 110,
            },
            sidebar: SidebarSettings {
                open_on_single_click: true,
                width: 300.0,
            },
            highlight: HighlightSettings {
                enabled: false,
                sets: crate::highlight::HighlightChoice {
                    on: vec!["numbers".into()],
                    off: vec!["errors".into()],
                },
            },
            remote_monitoring: false,
            macro_record_notice_seen: true,
            app_theme_chosen: true,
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
            ..Settings::default()
        };
        settings.save(&path).expect("save");
        assert_eq!(Settings::load(&path).expect("load"), settings);
        assert!(!path.with_extension("toml.tmp").exists());
    }

    #[test]
    fn terminal_defaults_and_limits() {
        let terminal = TerminalSettings::default();
        assert_eq!(terminal.font_size(), 13.0);
        assert_eq!(terminal.scrollback_lines(), 10_000);
        assert!(terminal.right_click_paste && terminal.confirm_multiline_paste);
        assert!(!terminal.copy_on_select && !terminal.backspace_sends_ctrl_h);
        let silly = TerminalSettings {
            font_size: 900.0,
            scrollback_lines: u32::MAX,
            ..TerminalSettings::default()
        };
        assert_eq!(silly.font_size(), 48.0);
        assert_eq!(silly.scrollback_lines(), MAX_SCROLLBACK_LINES);
        let nan = TerminalSettings {
            font_size: f32::NAN,
            ..TerminalSettings::default()
        };
        assert_eq!(nan.font_size(), DEFAULT_FONT_SIZE);
        // An M0 settings file (no terminal table) still loads with the defaults.
        let old = Settings::from_toml("auto_lock_minutes = 5\n").expect("parse");
        assert_eq!(old.terminal, TerminalSettings::default());
        assert!(!old.disconnect_on_lock);
    }
}

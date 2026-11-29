//! `shellf-themes`: terminal and app themes (spec F11).
//!
//! Built-in themes ship as TOML files in `assets/themes/`. Themes can be imported from and
//! exported to Windows Terminal JSON, iTerm2 `.itermcolors` and base16 YAML ([`format`]);
//! [`contrast`] warns in plain words when text would be hard to read; [`ui`] derives the
//! window colours from a terminal theme; [`store`] keeps the user's own themes as plain
//! files in `%APPDATA%\shellf\themes\`. Themes hold no machine data.

pub mod color;
pub mod contrast;
pub mod format;
mod json;
pub mod store;
pub mod ui;

use serde::{Deserialize, Serialize};
use shellf_core::RgbColor;
pub use shellf_core::settings::DEFAULT_THEME;

pub use format::{ExportFormat, ImportError};
pub use ui::{UiColors, WARM_DARK, WARM_LIGHT};

/// Credit lines for the About screen (hard rule 9; details in `assets/themes/LICENSES.md`).
pub const CREDIT: &str = "Themes: Campbell (Microsoft, MIT); One Half (Son A. Pham, MIT); \
Dracula (Dracula Theme, MIT); Solarized (Ethan Schoonover, MIT); gruvbox (Pavel Pertsev, MIT); \
Nord (Arctic Ice Studio and Sven Greb, MIT); Catppuccin (MIT); Tokyo Night (enkia, MIT; \
Folke Lemaitre, Apache-2.0); One Dark (GitHub, MIT).";

/// Names of the 16 ANSI colours in order, as used in our TOML files.
pub const ANSI_NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

/// The longest theme name accepted (the rest is cut off).
pub const MAX_NAME_CHARS: usize = 64;

/// One terminal colour scheme.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// Shown in the picker; unique, compared without regard to case.
    pub name: String,
    pub foreground: RgbColor,
    pub background: RgbColor,
    pub cursor: RgbColor,
    pub selection_background: RgbColor,
    /// Black, red, green, yellow, blue, magenta, cyan, white, then the bright versions.
    pub ansi: [RgbColor; 16],
}

impl Theme {
    /// Campbell, the Windows Terminal default (MIT).
    pub fn campbell() -> Self {
        builtin_themes()
            .into_iter()
            .next()
            .unwrap_or_else(campbell_fallback)
    }

    /// Reads our own TOML theme file.
    pub fn from_toml(text: &str) -> Result<Self, ImportError> {
        let file: ThemeFile = toml::from_str(text).map_err(|_| ImportError::NotATheme)?;
        file.into_theme()
    }

    /// Writes our own TOML theme file.
    pub fn to_toml(&self) -> String {
        let file = ThemeFile::from(self);
        // Serialising plain strings and colours cannot fail.
        toml::to_string(&file).unwrap_or_default()
    }

    /// The selection colour to draw. Some themes (Windows Terminal's) use a see-through
    /// white; drawn solid it would hide the text, so such a colour is blended into the
    /// background instead.
    pub fn effective_selection(&self) -> RgbColor {
        let sel = self.selection_background;
        let fg_ok = color::contrast(self.foreground, sel) >= 3.0;
        let visible = color::contrast(sel, self.background) >= 1.15;
        if fg_ok && visible {
            return sel;
        }
        let blended = color::mix(self.background, sel, 0.3);
        if color::contrast(self.foreground, blended) >= 3.0
            && color::contrast(blended, self.background) >= 1.15
        {
            blended
        } else {
            color::mix(self.background, self.foreground, 0.25)
        }
    }

    /// The name, trimmed, cut to [`MAX_NAME_CHARS`], "Untitled theme" when empty.
    pub fn clean_name(name: &str) -> String {
        let cleaned: String = name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_NAME_CHARS)
            .collect();
        let cleaned = cleaned.trim().to_string();
        if cleaned.is_empty() {
            "Untitled theme".to_string()
        } else {
            cleaned
        }
    }
}

fn campbell_fallback() -> Theme {
    let c = RgbColor::from_u32;
    Theme {
        name: DEFAULT_THEME.to_string(),
        foreground: c(0xcccccc),
        background: c(0x0c0c0c),
        cursor: c(0xffffff),
        selection_background: c(0xffffff),
        ansi: [
            0x0c0c0c, 0xc50f1f, 0x13a10e, 0xc19c00, 0x0037da, 0x881798, 0x3a96dd, 0xcccccc,
            0x767676, 0xe74856, 0x16c60c, 0xf9f1a5, 0x3b78ff, 0xb4009e, 0x61d6d6, 0xf2f2f2,
        ]
        .map(c),
    }
}

/// Our TOML layout: named ANSI colours, so the files are easy to edit by hand.
#[derive(Serialize, Deserialize)]
struct ThemeFile {
    name: String,
    foreground: RgbColor,
    background: RgbColor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cursor: Option<RgbColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selection_background: Option<RgbColor>,
    ansi: AnsiFile,
}

#[derive(Serialize, Deserialize)]
struct AnsiFile {
    black: RgbColor,
    red: RgbColor,
    green: RgbColor,
    yellow: RgbColor,
    blue: RgbColor,
    magenta: RgbColor,
    cyan: RgbColor,
    white: RgbColor,
    bright_black: RgbColor,
    bright_red: RgbColor,
    bright_green: RgbColor,
    bright_yellow: RgbColor,
    bright_blue: RgbColor,
    bright_magenta: RgbColor,
    bright_cyan: RgbColor,
    bright_white: RgbColor,
}

impl ThemeFile {
    fn into_theme(self) -> Result<Theme, ImportError> {
        let a = self.ansi;
        Ok(Theme {
            name: Theme::clean_name(&self.name),
            foreground: self.foreground,
            background: self.background,
            cursor: self.cursor.unwrap_or(self.foreground),
            selection_background: self
                .selection_background
                .unwrap_or_else(|| color::mix(self.background, self.foreground, 0.25)),
            ansi: [
                a.black,
                a.red,
                a.green,
                a.yellow,
                a.blue,
                a.magenta,
                a.cyan,
                a.white,
                a.bright_black,
                a.bright_red,
                a.bright_green,
                a.bright_yellow,
                a.bright_blue,
                a.bright_magenta,
                a.bright_cyan,
                a.bright_white,
            ],
        })
    }
}

impl From<&Theme> for ThemeFile {
    fn from(t: &Theme) -> Self {
        let a = t.ansi;
        Self {
            name: t.name.clone(),
            foreground: t.foreground,
            background: t.background,
            cursor: Some(t.cursor),
            selection_background: Some(t.selection_background),
            ansi: AnsiFile {
                black: a[0],
                red: a[1],
                green: a[2],
                yellow: a[3],
                blue: a[4],
                magenta: a[5],
                cyan: a[6],
                white: a[7],
                bright_black: a[8],
                bright_red: a[9],
                bright_green: a[10],
                bright_yellow: a[11],
                bright_blue: a[12],
                bright_magenta: a[13],
                bright_cyan: a[14],
                bright_white: a[15],
            },
        }
    }
}

/// The built-in theme files, Campbell first.
const BUILTIN_FILES: [&str; 13] = [
    include_str!("../../../assets/themes/campbell.toml"),
    include_str!("../../../assets/themes/one-half-dark.toml"),
    include_str!("../../../assets/themes/one-half-light.toml"),
    include_str!("../../../assets/themes/dracula.toml"),
    include_str!("../../../assets/themes/solarized-dark.toml"),
    include_str!("../../../assets/themes/solarized-light.toml"),
    include_str!("../../../assets/themes/gruvbox-dark.toml"),
    include_str!("../../../assets/themes/nord.toml"),
    include_str!("../../../assets/themes/catppuccin-mocha.toml"),
    include_str!("../../../assets/themes/catppuccin-latte.toml"),
    include_str!("../../../assets/themes/tokyo-night.toml"),
    include_str!("../../../assets/themes/one-dark.toml"),
    include_str!("../../../assets/themes/high-contrast.toml"),
];

/// Every built-in theme, Campbell first. (A file that fails to parse is a build mistake the
/// tests catch; it is skipped rather than crashing the app.)
pub fn builtin_themes() -> Vec<Theme> {
    BUILTIN_FILES
        .iter()
        .filter_map(|text| Theme::from_toml(text).ok())
        .collect()
}

/// Where a theme comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Builtin,
    User,
}

/// Every theme the app knows: built-ins first, then the user's own (sorted by name).
#[derive(Clone, Debug)]
pub struct ThemeRegistry {
    themes: Vec<(Theme, Origin)>,
}

impl Default for ThemeRegistry {
    fn default() -> Self {
        Self::builtin()
    }
}

impl ThemeRegistry {
    /// The built-in themes only.
    pub fn builtin() -> Self {
        let mut themes: Vec<_> = builtin_themes()
            .into_iter()
            .map(|t| (t, Origin::Builtin))
            .collect();
        if themes.is_empty() {
            themes.push((campbell_fallback(), Origin::Builtin));
        }
        Self { themes }
    }

    /// The built-ins plus these user themes. A user theme whose name is taken gets a
    /// "Name (2)" style name.
    pub fn with_user(themes: Vec<Theme>) -> Self {
        let mut registry = Self::builtin();
        for theme in themes {
            registry.add_user(theme);
        }
        registry
    }

    /// Theme names in display order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.themes.iter().map(|(t, _)| t.name.as_str())
    }

    /// Every theme in display order with where it comes from.
    pub fn iter(&self) -> impl Iterator<Item = (&Theme, Origin)> {
        self.themes.iter().map(|(t, o)| (t, *o))
    }

    pub fn len(&self) -> usize {
        self.themes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.themes.is_empty()
    }

    /// The theme with this name, compared without regard to case.
    pub fn get(&self, name: &str) -> Option<&Theme> {
        self.find(name).map(|i| &self.themes[i].0)
    }

    /// Where the named theme comes from.
    pub fn origin(&self, name: &str) -> Option<Origin> {
        self.find(name).map(|i| self.themes[i].1)
    }

    fn find(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        self.themes
            .iter()
            .position(|(t, _)| t.name.to_lowercase() == name.to_lowercase())
    }

    /// The named theme, or the default (Campbell) when the name is `None` or unknown.
    pub fn get_or_default(&self, name: Option<&str>) -> &Theme {
        name.and_then(|n| self.get(n))
            .or_else(|| self.get(DEFAULT_THEME))
            .unwrap_or(&self.themes[0].0)
    }

    /// `base` if no theme has that name yet, else "base (2)", "base (3)"...
    pub fn unique_name(&self, base: &str) -> String {
        let base = Theme::clean_name(base);
        if self.find(&base).is_none() {
            return base;
        }
        // "Nord (2)" duplicated again becomes "Nord (3)", not "Nord (2) (2)".
        let stem = strip_counter(&base);
        (2..)
            .map(|n| format!("{stem} ({n})"))
            .find(|candidate| self.find(candidate).is_none())
            .unwrap_or(base)
    }

    /// Adds a user theme, renamed if its name is taken. Returns the name it got.
    pub fn add_user(&mut self, mut theme: Theme) -> String {
        theme.name = self.unique_name(&theme.name);
        let name = theme.name.clone();
        self.themes.push((theme, Origin::User));
        self.sort_user();
        name
    }

    /// Replaces the user theme with this name (same name, new colours), or adds it.
    pub fn put_user(&mut self, theme: Theme) {
        match self.find(&theme.name) {
            Some(i) if self.themes[i].1 == Origin::User => self.themes[i].0 = theme,
            Some(_) => {
                self.add_user(theme);
            }
            None => {
                self.themes.push((theme, Origin::User));
                self.sort_user();
            }
        }
    }

    /// Removes a user theme. Built-ins cannot be removed. True if one was removed.
    pub fn remove_user(&mut self, name: &str) -> bool {
        match self.find(name) {
            Some(i) if self.themes[i].1 == Origin::User => {
                self.themes.remove(i);
                true
            }
            _ => false,
        }
    }

    fn sort_user(&mut self) {
        let split = self
            .themes
            .iter()
            .position(|(_, o)| *o == Origin::User)
            .unwrap_or(self.themes.len());
        self.themes[split..].sort_by_key(|(t, _)| t.name.to_lowercase());
    }
}

/// "Nord (2)" -> "Nord".
fn strip_counter(name: &str) -> &str {
    if let Some(open) = name.rfind(" (")
        && let Some(inner) = name[open + 2..].strip_suffix(')')
        && !inner.is_empty()
        && inner.bytes().all(|b| b.is_ascii_digit())
    {
        return &name[..open];
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_names_fall_back_to_campbell() {
        let registry = ThemeRegistry::builtin();
        assert_eq!(registry.get_or_default(Some("nope")).name, DEFAULT_THEME);
        assert_eq!(registry.get_or_default(None).name, DEFAULT_THEME);
        assert!(registry.get("campbell").is_some());
    }

    #[test]
    fn every_builtin_theme_parses() {
        let themes = builtin_themes();
        assert_eq!(themes.len(), BUILTIN_FILES.len());
        let names: Vec<_> = themes.iter().map(|t| t.name.as_str()).collect();
        for expected in [
            "Campbell",
            "One Half Dark",
            "One Half Light",
            "Dracula",
            "Solarized Dark",
            "Solarized Light",
            "Gruvbox Dark",
            "Nord",
            "Catppuccin Mocha",
            "Catppuccin Latte",
            "Tokyo Night",
            "One Dark",
            "High Contrast",
        ] {
            assert!(names.contains(&expected), "{expected} missing");
        }
        assert_eq!(themes[0], campbell_fallback());
    }

    #[test]
    fn builtin_normal_text_is_readable() {
        for t in builtin_themes() {
            // Solarized Light is 4.1:1 by design; the editor warns about it, it is not changed.
            let ratio = color::contrast(t.foreground, t.background);
            assert!(ratio >= 4.0, "{}: {ratio:.2}", t.name);
            let sel = t.effective_selection();
            assert!(
                color::contrast(t.foreground, sel) >= 3.0,
                "{} selection",
                t.name
            );
        }
    }

    #[test]
    fn toml_round_trips() {
        for t in builtin_themes() {
            assert_eq!(Theme::from_toml(&t.to_toml()).expect("parse"), t);
        }
    }

    #[test]
    fn duplicate_names_get_a_counter() {
        let mut registry = ThemeRegistry::builtin();
        let mut nord = registry.get("Nord").expect("nord").clone();
        nord.name = "NORD".into();
        assert_eq!(registry.add_user(nord.clone()), "NORD (2)");
        nord.name = "Nord (2)".into();
        assert_eq!(registry.add_user(nord.clone()), "Nord (3)");
        assert_eq!(registry.origin("nord (3)"), Some(Origin::User));
        assert!(!registry.remove_user("Nord"));
        assert!(registry.remove_user("nord (2)"));
        assert!(registry.get("Nord (2)").is_none());
    }

    #[test]
    fn user_themes_follow_builtins_sorted() {
        let mut a = Theme::campbell();
        a.name = "zeta".into();
        let mut b = Theme::campbell();
        b.name = "Alpha".into();
        let registry = ThemeRegistry::with_user(vec![a, b]);
        let names: Vec<_> = registry.names().collect();
        assert_eq!(names[names.len() - 2..], ["Alpha", "zeta"]);
        assert_eq!(names[0], "Campbell");
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(Theme::clean_name("  \u{7}  "), "Untitled theme");
        assert_eq!(Theme::clean_name(&"x".repeat(100)).len(), MAX_NAME_CHARS);
    }
}

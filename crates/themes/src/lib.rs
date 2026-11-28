//! `shellf-themes`: terminal and app themes (spec F11).
//!
//! Contract written by the lead for M2. The themes worker fills in the built-in themes,
//! importers and exporters (Windows Terminal JSON, iTerm2 `.itermcolors`, base16 YAML), the
//! contrast check, UI colours derived from a terminal theme, and the theme files in
//! `%APPDATA%\shellf\themes\`. Themes hold no machine data, so they are plain files.

use shellf_core::RgbColor;
pub use shellf_core::settings::DEFAULT_THEME;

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
        let c = RgbColor::from_u32;
        Self {
            name: DEFAULT_THEME.to_string(),
            foreground: c(0xcccccc),
            background: c(0x0c0c0c),
            cursor: c(0xffffff),
            selection_background: c(0xffffff),
            ansi: [
                c(0x0c0c0c),
                c(0xc50f1f),
                c(0x13a10e),
                c(0xc19c00),
                c(0x0037da),
                c(0x881798),
                c(0x3a96dd),
                c(0xcccccc),
                c(0x767676),
                c(0xe74856),
                c(0x16c60c),
                c(0xf9f1a5),
                c(0x3b78ff),
                c(0xb4009e),
                c(0x61d6d6),
                c(0xf2f2f2),
            ],
        }
    }
}

/// Every theme the app knows: built-ins first, then the user's own.
#[derive(Clone, Debug)]
pub struct ThemeRegistry {
    themes: Vec<Theme>,
}

impl Default for ThemeRegistry {
    fn default() -> Self {
        Self::builtin()
    }
}

impl ThemeRegistry {
    /// The built-in themes only.
    pub fn builtin() -> Self {
        Self {
            themes: vec![Theme::campbell()],
        }
    }

    /// Theme names in display order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.themes.iter().map(|t| t.name.as_str())
    }

    /// The theme with this name, compared without regard to case.
    pub fn get(&self, name: &str) -> Option<&Theme> {
        self.themes
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
    }

    /// The named theme, or the default (Campbell) when the name is `None` or unknown.
    pub fn get_or_default(&self, name: Option<&str>) -> &Theme {
        name.and_then(|n| self.get(n))
            .or_else(|| self.get(DEFAULT_THEME))
            .unwrap_or(&self.themes[0])
    }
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
}

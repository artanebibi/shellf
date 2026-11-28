//! Keyword highlighting data (spec F12): the user's own rule sets, which live in the vault,
//! and the on/off switches for sets that a folder, a session or the app settings carry.
//!
//! The built-in sets are code in `shellf-highlight`; only their ids appear here.
//! A rule's pattern can name a host or a user, so `Debug` never shows patterns or names.

use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::model::RgbColor;

/// A colour a rule paints with: one of the theme's 16 ANSI colours (so it fits every theme)
/// or a fixed colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HighlightColor {
    /// 0–7 black, red, green, yellow, blue, magenta, cyan, white; 8–15 the bright versions.
    Ansi(u8),
    Rgb(RgbColor),
}

/// How matched text looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct HighlightStyle {
    pub fg: Option<HighlightColor>,
    pub bg: Option<HighlightColor>,
    pub bold: bool,
    pub underline: bool,
    /// Also paint over text the program coloured itself (off: only plain text changes).
    pub over_program_colours: bool,
}

/// One rule: a plain word or a regular expression and the look of its matches.
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct HighlightRule {
    pub pattern: String,
    /// `pattern` is a regular expression; otherwise it is plain text.
    pub regex: bool,
    pub case_sensitive: bool,
    /// Match only whole words (not inside a longer word).
    pub whole_word: bool,
    #[zeroize(skip)]
    pub style: HighlightStyle,
    pub enabled: bool,
}

impl Default for HighlightRule {
    fn default() -> Self {
        Self {
            pattern: String::new(),
            regex: false,
            case_sensitive: false,
            whole_word: true,
            style: HighlightStyle::default(),
            enabled: true,
        }
    }
}

impl fmt::Debug for HighlightRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HighlightRule")
            .field("regex", &self.regex)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

/// A named list of rules. Within a set the first rule that matches wins.
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct HighlightSet {
    /// Built-in sets have short ids such as `errors`; the user's own sets get
    /// `user-<uuid>`. Ids carry no machine data, so the settings file may store them.
    pub id: String,
    pub name: String,
    pub rules: Vec<HighlightRule>,
    /// On for every session unless the settings, a folder or the session switch it off.
    pub on_by_default: bool,
}

impl Default for HighlightSet {
    fn default() -> Self {
        Self {
            id: new_user_set_id(),
            name: String::new(),
            rules: Vec::new(),
            on_by_default: true,
        }
    }
}

impl fmt::Debug for HighlightSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HighlightSet")
            .field("id", &self.id)
            .field("rules", &self.rules.len())
            .finish_non_exhaustive()
    }
}

/// A fresh id for one of the user's own sets.
pub fn new_user_set_id() -> String {
    format!("user-{}", uuid::Uuid::new_v4())
}

/// Sets switched on or off at one level (settings, folder or session). A set in neither
/// list inherits from the level above. Ids only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct HighlightChoice {
    pub on: Vec<String>,
    pub off: Vec<String>,
}

impl HighlightChoice {
    pub fn is_empty(&self) -> bool {
        self.on.is_empty() && self.off.is_empty()
    }

    /// `Some(true)` / `Some(false)` when this level decides, `None` when it inherits.
    pub fn get(&self, id: &str) -> Option<bool> {
        if self.off.iter().any(|s| s == id) {
            Some(false)
        } else if self.on.iter().any(|s| s == id) {
            Some(true)
        } else {
            None
        }
    }

    /// Makes this level decide `id` (`None` = inherit again).
    pub fn set(&mut self, id: &str, value: Option<bool>) {
        self.on.retain(|s| s != id);
        self.off.retain(|s| s != id);
        match value {
            Some(true) => self.on.push(id.to_string()),
            Some(false) => self.off.push(id.to_string()),
            None => {}
        }
    }

    /// Lays `nearer` over `self`: the nearer level's decisions win.
    pub fn overlay(&mut self, nearer: &HighlightChoice) {
        for id in &nearer.on {
            self.set(id, Some(true));
        }
        for id in &nearer.off {
            self.set(id, Some(false));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearer_levels_win() {
        let mut base = HighlightChoice::default();
        base.set("errors", Some(false));
        base.set("numbers", Some(true));
        let mut near = HighlightChoice::default();
        near.set("errors", Some(true));
        base.overlay(&near);
        assert_eq!(base.get("errors"), Some(true));
        assert_eq!(base.get("numbers"), Some(true));
        assert_eq!(base.get("paths"), None);
        base.set("numbers", None);
        assert_eq!(base.get("numbers"), None);
    }

    #[test]
    fn debug_hides_patterns_and_names() {
        let set = HighlightSet {
            name: "prod-db-01".into(),
            rules: vec![HighlightRule {
                pattern: "10.0.0.5".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let text = format!("{set:?} {:?}", set.rules[0]);
        assert!(
            !text.contains("prod-db") && !text.contains("10.0.0.5"),
            "{text}"
        );
    }

    #[test]
    fn sets_round_trip() {
        let set = HighlightSet {
            id: "user-x".into(),
            name: "Mine".into(),
            rules: vec![HighlightRule {
                pattern: "boom".into(),
                style: HighlightStyle {
                    fg: Some(HighlightColor::Ansi(1)),
                    bg: Some(HighlightColor::Rgb(RgbColor::from_u32(0x102030))),
                    bold: true,
                    ..Default::default()
                },
                ..Default::default()
            }],
            on_by_default: false,
        };
        let bytes = rmp_serde::to_vec_named(&set).unwrap();
        let back: HighlightSet = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(back, set);
    }
}

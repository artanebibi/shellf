//! The built-in session icons and the colour choices for sessions, folders and tab borders
//! (spec F1 "icon and colour per session", F11 tab border). Icons are plain glyphs that
//! Windows' UI fonts draw; the vault stores the icon's name, never the glyph.

use shellf_core::RgbColor;

/// Icon names and their glyphs. The first is the default for a session without an icon.
pub const ICONS: [(&str, &str); 10] = [
    ("server", "\u{25A3}"),   // ▣
    ("terminal", "\u{276F}"), // ❯
    ("cloud", "\u{2601}"),    // ☁
    ("database", "\u{25C6}"), // ◆
    ("network", "\u{25CE}"),  // ◎
    ("home", "\u{2302}"),     // ⌂
    ("star", "\u{2605}"),     // ★
    ("heart", "\u{2665}"),    // ♥
    ("gear", "\u{2699}"),     // ⚙
    ("flag", "\u{2691}"),     // ⚑
];

/// The glyph for an icon name; unknown or missing names get the default.
pub fn glyph(name: Option<&str>) -> &'static str {
    name.and_then(|n| ICONS.iter().find(|(id, _)| *id == n))
        .map_or(ICONS[0].1, |(_, g)| *g)
}

/// Colour choices (name for the tooltip, value).
pub const COLORS: [(&str, RgbColor); 9] = [
    ("Red", RgbColor::from_u32(0xe5534b)),
    ("Orange", RgbColor::from_u32(0xe8912d)),
    ("Yellow", RgbColor::from_u32(0xd4b106)),
    ("Green", RgbColor::from_u32(0x3fb950)),
    ("Teal", RgbColor::from_u32(0x2aa198)),
    ("Blue", RgbColor::from_u32(0x4493f8)),
    ("Purple", RgbColor::from_u32(0xa371f7)),
    ("Pink", RgbColor::from_u32(0xdb61a2)),
    ("Grey", RgbColor::from_u32(0x8b949e)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyphs_and_colours() {
        assert_eq!(glyph(None), ICONS[0].1);
        assert_eq!(glyph(Some("cloud")), "\u{2601}");
        assert_eq!(glyph(Some("no-such-icon")), ICONS[0].1);
        let mut names: Vec<&str> = ICONS.iter().map(|(n, _)| *n).collect();
        names.dedup();
        assert_eq!(names.len(), ICONS.len());
        assert_eq!(COLORS[0].1.to_hex(), "#e5534b");
    }
}

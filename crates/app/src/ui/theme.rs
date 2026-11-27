//! The one calm dark palette of M0. Real, user-selectable themes arrive in M2 (spec F11);
//! until then every colour the app draws comes from here.

use gpui::{Hsla, Rgba, rgb};

pub fn bg() -> Rgba {
    rgb(0x1b1d23)
}
/// Panels: toolbar, sidebar, file panel, status bar.
pub fn panel() -> Rgba {
    rgb(0x21242b)
}
/// Raised surfaces: cards, dialogs, the settings panel.
pub fn surface() -> Rgba {
    rgb(0x282c34)
}
pub fn field_bg() -> Rgba {
    rgb(0x16181d)
}
pub fn border() -> Rgba {
    rgb(0x3a3f4b)
}
pub fn border_focus() -> Rgba {
    rgb(0x6b9bd2)
}
pub fn text() -> Rgba {
    rgb(0xd7dae0)
}
pub fn text_muted() -> Rgba {
    rgb(0x8b919d)
}
pub fn text_disabled() -> Rgba {
    rgb(0x5c6370)
}
pub fn accent() -> Rgba {
    rgb(0x4d78cc)
}
pub fn accent_hover() -> Rgba {
    rgb(0x5a86da)
}
pub fn accent_text() -> Rgba {
    rgb(0xffffff)
}
pub fn button() -> Rgba {
    rgb(0x323743)
}
pub fn button_hover() -> Rgba {
    rgb(0x3c4250)
}
pub fn error() -> Rgba {
    rgb(0xe06c75)
}
pub fn warning() -> Rgba {
    rgb(0xe5c07b)
}
pub fn success() -> Rgba {
    rgb(0x98c379)
}
pub fn selection() -> Rgba {
    rgb(0x3e5a8a)
}
pub fn caret() -> Rgba {
    rgb(0x8fb6ea)
}
pub fn placeholder() -> Rgba {
    rgb(0x5c6370)
}
/// The notice banner (for example "the backup copy was opened").
pub fn notice_bg() -> Rgba {
    rgb(0x3b3423)
}
pub fn overlay_scrim() -> Hsla {
    gpui::hsla(0., 0., 0., 0.55)
}

/// Strength meter colour for a zxcvbn score of 0 to 4.
pub fn strength(score: u8) -> Rgba {
    match score {
        0 => rgb(0xe06c75),
        1 => rgb(0xd19a66),
        2 => rgb(0xe5c07b),
        3 => rgb(0x98c379),
        _ => rgb(0x56b6c2),
    }
}

/// Text colours of the stress-mode placeholder terminal, indexed 0..PALETTE_SIZE.
pub fn terminal_palette(index: usize) -> Rgba {
    const PALETTE: [u32; 8] = [
        0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xd19a66, 0xabb2bf,
    ];
    rgb(PALETTE[index % PALETTE.len()])
}

/// Monospace font for terminal-like text. Ships with every Windows version we support.
pub const MONO_FONT: &str = "Consolas";
/// UI font. Ships with Windows 10 and 11.
pub const UI_FONT: &str = "Segoe UI";

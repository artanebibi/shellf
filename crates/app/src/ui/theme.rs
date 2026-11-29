//! The design system (decisions 150 to 152): the window colours in use, the interface
//! size and the size tokens every view draws with.
//!
//! Colours come from a built-in window theme ("shellf Warm", "shellf Warm Light") or are
//! derived from a terminal theme by `shellf_themes::UiColors`; they are kept per UI
//! thread, `Services` sets them with [`set_colors`] and refreshes the windows.
//!
//! Sizes: views write `px(..)` from this module (not `gpui::px`), which multiplies by the
//! interface size from Settings → Appearance. Use the tokens in [`text`], [`space`],
//! [`radius`] and [`height`] instead of new numbers. Geometry that must not scale (the
//! terminal grid, the map projection, pointer positions) keeps `gpui::px`.

use std::cell::Cell;

use gpui::{Hsla, Pixels, Rgba, rgb};
use shellf_core::RgbColor;
use shellf_themes::{Theme, UiColors};

thread_local! {
    static CURRENT: Cell<UiColors> = Cell::new(UiColors::warm_dark());
    static SCALE: Cell<f32> = const { Cell::new(0.9) };
}

/// The interface size factor in use (Settings → Appearance, decision 152).
pub fn scale() -> f32 {
    SCALE.with(Cell::get)
}

/// Uses this interface size factor from the next frame on.
pub fn set_scale(factor: f32) {
    if factor.is_finite() && factor > 0.0 {
        SCALE.with(|c| c.set(factor));
    }
}

/// A UI size in logical pixels at 100 %, scaled by the interface size.
pub fn px(value: f32) -> Pixels {
    gpui::px(value * scale())
}

/// The rem size for windows: GPUI's rem-based sizes follow the interface size too.
pub fn rem_size() -> Pixels {
    px(16.)
}

/// Text sizes (at 100 %).
pub mod text {
    /// Badges, keyboard hints, the status bar's small print.
    pub const XS: f32 = 11.;
    /// Status bar, tab subtitles, captions, tooltips.
    pub const SM: f32 = 12.;
    /// The body size: buttons, lists, fields, menus.
    pub const MD: f32 = 13.;
    /// Section titles inside a screen.
    pub const LG: f32 = 15.;
    /// Dialog titles.
    pub const XL: f32 = 18.;
    /// Screen titles (lock screen, settings pages).
    pub const TITLE: f32 = 22.;
    /// Line height of paragraphs, as a multiple of the size.
    pub const LINE: f32 = 1.5;
}

/// Spacing steps (at 100 %): padding and gaps come from this scale.
pub mod space {
    pub const XXS: f32 = 2.;
    pub const XS: f32 = 4.;
    pub const SM: f32 = 6.;
    pub const MD: f32 = 8.;
    pub const LG: f32 = 12.;
    pub const XL: f32 = 16.;
    pub const XXL: f32 = 24.;
    pub const XXXL: f32 = 32.;
}

/// Corner radii (at 100 %). Flat design: small corners, never pills.
pub mod radius {
    /// Checkboxes, badges, tooltips.
    pub const SM: f32 = 3.;
    /// Buttons, fields, chips, list rows, tabs' hover.
    pub const MD: f32 = 4.;
    /// Cards, dialogs, menus.
    pub const LG: f32 = 6.;
}

/// Heights of bars and controls (at 100 %).
pub mod height {
    /// The custom title bar.
    pub const TITLE_BAR: f32 = 36.;
    /// The tab bar above the terminals.
    pub const TAB_BAR: f32 = 34.;
    /// The status bar.
    pub const STATUS_BAR: f32 = 24.;
    /// Buttons and text fields.
    pub const CONTROL: f32 = 28.;
    /// Small buttons, chips, items in bars.
    pub const CONTROL_SM: f32 = 24.;
    /// Square icon buttons (caption buttons are wider).
    pub const ICON_BUTTON: f32 = 26.;
    /// One row of a list (sidebar, file panel, settings rows).
    pub const ROW: f32 = 26.;
    /// Icons in bars and lists.
    pub const ICON: f32 = 16.;
    /// Small icons in dense rows.
    pub const ICON_SM: f32 = 14.;
}

/// Uses these window colours from the next frame on.
pub fn set_colors(colors: UiColors) {
    CURRENT.with(|c| c.set(colors));
}

/// True when the window colours are dark.
pub fn is_dark() -> bool {
    current().dark
}

/// A coloured icon hue of the current theme.
#[derive(Clone, Copy)]
pub enum Hue {
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
}

/// The current theme's colour for `hue`.
pub fn hue(hue: Hue) -> Rgba {
    rgba(current().hues[hue as usize])
}

/// Uses the window colours derived from `theme` from the next frame on.
pub fn set(theme: &Theme) {
    set_colors(UiColors::from_theme(theme));
}

fn current() -> UiColors {
    CURRENT.with(Cell::get)
}

/// A theme colour as a GPUI colour.
pub fn rgba(c: RgbColor) -> Rgba {
    rgb(c.to_u32())
}

/// The terminal colours of a theme.
pub fn palette(theme: &Theme) -> shellf_term::Palette {
    let c = |c: RgbColor| shellf_term::Rgb {
        r: c.r,
        g: c.g,
        b: c.b,
    };
    shellf_term::Palette {
        foreground: c(theme.foreground),
        background: c(theme.background),
        cursor: c(theme.cursor),
        selection_background: c(theme.effective_selection()),
        search_match_background: c(shellf_themes::color::mix(
            theme.background,
            theme.ansi[3],
            0.45,
        )),
        ansi: theme.ansi.map(c),
    }
}

macro_rules! roles {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        $(
            $(#[$doc])*
            pub fn $name() -> Rgba {
                rgba(current().$name)
            }
        )*
    };
}

roles!(
    bg,
    /// Panels: toolbar, sidebar, file panel, status bar.
    panel,
    /// Raised surfaces: cards, dialogs, the settings panel.
    surface,
    field_bg,
    border,
    border_focus,
    text,
    text_muted,
    text_disabled,
    accent,
    accent_hover,
    accent_text,
    button,
    button_hover,
    error,
    warning,
    success,
    selection,
    caret,
    placeholder,
    /// The notice banner (for example "the backup copy was opened").
    notice_bg,
    /// The custom title bar.
    titlebar,
    /// Ghost controls under the pointer.
    hover,
    /// Ghost controls while pressed; the selected row of a list.
    active,
    /// A soft accent wash behind selected items.
    accent_soft,
    /// Hairlines inside panels.
    border_subtle,
);

pub fn overlay_scrim() -> Hsla {
    gpui::hsla(0., 0., 0., current().overlay_scrim_alpha)
}

/// Strength meter colour for a zxcvbn score of 0 to 4.
pub fn strength(score: u8) -> Rgba {
    rgba(current().strength[usize::from(score.min(4))])
}

/// Monospace font for terminal-like text. Ships with every Windows version we support.
pub const MONO_FONT: &str = super::terminal_font::FAMILY;
/// UI font. Ships with Windows 10 and 11.
pub const UI_FONT: &str = "Segoe UI";

/// The dot and pin colour of a status (spec F14): green, yellow, red, grey.
pub fn status(state: &shellf_status::State) -> Rgba {
    use shellf_status::State;
    match state {
        State::Online { .. } => success(),
        State::PingOnly { .. } => warning(),
        State::Offline { .. } => error(),
        State::Checking | State::NotChecked | State::BehindJump => text_disabled(),
    }
}

/// The colours a tab can take (right-click → Colour): warm, readable on light and dark
/// window themes. Names and RGB values.
pub const TAB_COLORS: [(&str, u32); 6] = [
    ("Amber", 0xd9a441),
    ("Terracotta", 0xc8664a),
    ("Rose", 0xc75b7a),
    ("Olive", 0x8a9a4b),
    ("Teal", 0x3f9a8f),
    ("Slate blue", 0x5f7fb8),
];

/// The colour of tab colour `index`, if there is one.
pub fn tab_color(index: usize) -> Option<Rgba> {
    TAB_COLORS.get(index).map(|&(_, c)| rgb(c))
}

//! The window colours in use (spec F11 "App and terminal"). They are derived from a
//! terminal theme by `shellf_themes::UiColors` and kept per UI thread; `Services` sets them
//! with [`set`] and refreshes the windows. Every colour the app draws comes from here.

use std::cell::Cell;

use gpui::{Hsla, Rgba, rgb};
use shellf_core::RgbColor;
use shellf_themes::{Theme, UiColors};

thread_local! {
    static CURRENT: Cell<UiColors> = Cell::new(UiColors::from_theme(&Theme::campbell()));
    static HUES: Cell<[RgbColor; 6]> = Cell::new(hues_of(&Theme::campbell()));
}

/// The coloured-icon hues (decision 140): the theme's bright ANSI red, green, yellow, blue,
/// magenta and cyan, lifted until they read on the panels.
fn hues_of(theme: &Theme) -> [RgbColor; 6] {
    let ui = UiColors::from_theme(theme);
    let on = [ui.bg, ui.panel, ui.surface];
    std::array::from_fn(|i| shellf_themes::color::ensure_contrast(theme.ansi[9 + i], &on, 3.0))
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
    rgba(HUES.with(Cell::get)[hue as usize])
}

/// Uses the window colours that go with `theme` from the next frame on.
pub fn set(theme: &Theme) {
    CURRENT.with(|c| c.set(UiColors::from_theme(theme)));
    HUES.with(|c| c.set(hues_of(theme)));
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

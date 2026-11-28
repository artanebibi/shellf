//! Window colours derived from a terminal theme (spec F11 "App and terminal"). Text roles
//! stay readable on every background role: text and coloured text at least 4.5:1, muted
//! text at least 3:1.

use shellf_core::RgbColor;

use crate::Theme;
use crate::color::{BLACK, WHITE, contrast, ensure_contrast, is_dark, mix};

/// One colour per UI role.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiColors {
    pub dark: bool,
    pub bg: RgbColor,
    /// Panels: toolbar, sidebar, file panel, status bar.
    pub panel: RgbColor,
    /// Raised surfaces: cards, dialogs, the settings panel.
    pub surface: RgbColor,
    pub field_bg: RgbColor,
    pub border: RgbColor,
    pub border_focus: RgbColor,
    pub text: RgbColor,
    pub text_muted: RgbColor,
    pub text_disabled: RgbColor,
    pub accent: RgbColor,
    pub accent_hover: RgbColor,
    pub accent_text: RgbColor,
    pub button: RgbColor,
    pub button_hover: RgbColor,
    pub error: RgbColor,
    pub warning: RgbColor,
    pub success: RgbColor,
    pub selection: RgbColor,
    pub caret: RgbColor,
    pub placeholder: RgbColor,
    pub notice_bg: RgbColor,
    /// Dimming behind dialogs: black at this opacity (0..1).
    pub overlay_scrim_alpha: f32,
    /// Password strength meter, zxcvbn score 0 to 4.
    pub strength: [RgbColor; 5],
}

/// Contrast for normal and coloured text.
pub const TEXT_MIN: f64 = 4.5;
/// Contrast for muted text and placeholders.
pub const MUTED_MIN: f64 = 3.0;

impl UiColors {
    /// The window colours that go with `theme`.
    pub fn from_theme(theme: &Theme) -> Self {
        let bg = theme.background;
        let fg = theme.foreground;
        let dark = is_dark(bg);
        let away = if dark { BLACK } else { WHITE };
        let panel = mix(bg, fg, 0.05);
        let surface = mix(bg, fg, 0.09);
        let field_bg = mix(bg, away, if dark { 0.3 } else { 0.7 });
        let button = mix(bg, fg, 0.15);
        let button_hover = mix(bg, fg, 0.22);
        let backgrounds = [bg, panel, surface, field_bg, button, button_hover];

        let text = ensure_contrast(fg, &backgrounds, TEXT_MIN);
        let text_muted = ensure_contrast(mix(fg, bg, 0.35), &backgrounds, MUTED_MIN);
        let text_disabled = ensure_contrast(mix(fg, bg, 0.55), &backgrounds, 2.0);
        let placeholder = ensure_contrast(mix(fg, bg, 0.45), &backgrounds, MUTED_MIN);
        let border = ensure_contrast(mix(bg, fg, 0.22), &[bg, panel, surface], 1.4);

        // Accent: the theme's blue, whichever of normal and bright stands out more.
        let blue = pick(theme.ansi[4], theme.ansi[12], bg);
        let accent_text = if contrast(blue, WHITE) >= contrast(blue, BLACK) {
            WHITE
        } else {
            BLACK
        };
        let accent = ensure_contrast(blue, &[accent_text], TEXT_MIN);
        let accent_hover = ensure_contrast(mix(accent, fg, 0.12), &[accent_text], TEXT_MIN);
        let border_focus = ensure_contrast(blue, &[bg, panel, surface, field_bg], 3.0);
        let caret = ensure_contrast(mix(blue, fg, 0.3), &[field_bg, bg, surface], 3.0);

        let coloured = |normal: usize| {
            let c = pick(theme.ansi[normal], theme.ansi[normal + 8], bg);
            ensure_contrast(c, &backgrounds, TEXT_MIN)
        };
        let error = coloured(1);
        let warning = coloured(3);
        let success = coloured(2);

        let mut selection = mix(field_bg, blue, 0.45);
        for t in [0.35, 0.25, 0.15] {
            if contrast(text, selection) >= TEXT_MIN {
                break;
            }
            selection = mix(field_bg, blue, t);
        }
        let notice_bg = mix(bg, theme.ansi[3], 0.15);
        // `warning` is drawn on the notice banner too.
        let warning = ensure_contrast(warning, &[notice_bg], TEXT_MIN);

        let meter_on = [field_bg, surface];
        let orange = mix(theme.ansi[1], theme.ansi[3], 0.5);
        let strength = [
            theme.ansi[1],
            orange,
            theme.ansi[3],
            theme.ansi[2],
            theme.ansi[6],
        ]
        .map(|c| ensure_contrast(c, &meter_on, 3.0));

        Self {
            dark,
            bg,
            panel,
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
            notice_bg,
            overlay_scrim_alpha: if dark { 0.55 } else { 0.35 },
            strength,
        }
    }
}

/// Whichever colour stands out more against `bg`.
fn pick(a: RgbColor, b: RgbColor, bg: RgbColor) -> RgbColor {
    if contrast(b, bg) > contrast(a, bg) {
        b
    } else {
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin_themes;
    use crate::color::min_contrast;

    fn check(t: &Theme) {
        let ui = UiColors::from_theme(t);
        let backs = [
            ui.bg,
            ui.panel,
            ui.surface,
            ui.field_bg,
            ui.button,
            ui.button_hover,
        ];
        let name = &t.name;
        for (role, c) in [
            ("text", ui.text),
            ("error", ui.error),
            ("warning", ui.warning),
            ("success", ui.success),
        ] {
            let r = min_contrast(c, &backs);
            assert!(r >= TEXT_MIN, "{name}: {role} {r:.2}");
        }
        for (role, c) in [("muted", ui.text_muted), ("placeholder", ui.placeholder)] {
            let r = min_contrast(c, &backs);
            assert!(r >= MUTED_MIN, "{name}: {role} {r:.2}");
        }
        assert!(
            contrast(ui.accent_text, ui.accent) >= TEXT_MIN,
            "{name}: accent"
        );
        assert!(
            contrast(ui.accent_text, ui.accent_hover) >= TEXT_MIN,
            "{name}: hover"
        );
        assert!(
            contrast(ui.warning, ui.notice_bg) >= TEXT_MIN,
            "{name}: notice"
        );
        assert!(
            contrast(ui.border_focus, ui.bg) >= 3.0,
            "{name}: focus ring"
        );
    }

    #[test]
    fn every_builtin_gives_readable_ui_colours() {
        for t in builtin_themes() {
            check(&t);
        }
    }

    #[test]
    fn even_a_bad_theme_gives_readable_ui_colours() {
        let mut t = Theme::campbell();
        t.name = "grey soup".into();
        t.background = RgbColor::from_u32(0x777777);
        t.foreground = RgbColor::from_u32(0x888888);
        t.ansi = [RgbColor::from_u32(0x808080); 16];
        check(&t);
    }
}

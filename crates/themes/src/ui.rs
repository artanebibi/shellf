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
    /// The title bar (decision 151).
    pub titlebar: RgbColor,
    /// Ghost controls under the pointer (bar items, list rows, icon buttons).
    pub hover: RgbColor,
    /// Ghost controls while pressed, and the selected item of a list.
    pub active: RgbColor,
    /// A soft accent wash behind selected items (selected nav item, selected chip).
    pub accent_soft: RgbColor,
    /// Hairlines inside panels (between list sections, under headers).
    pub border_subtle: RgbColor,
    /// Coloured icon hues (decision 140): red, green, yellow, blue, magenta, cyan.
    pub hues: [RgbColor; 6],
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
        let hover = mix(panel, fg, 0.07);
        let active = mix(panel, fg, 0.12);
        let soft_blue = pick(theme.ansi[4], theme.ansi[12], bg);
        let accent_soft = mix(bg, soft_blue, if dark { 0.22 } else { 0.16 });
        let backgrounds = [
            bg,
            panel,
            surface,
            field_bg,
            button,
            button_hover,
            hover,
            active,
            accent_soft,
        ];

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

        let border_subtle = mix(bg, fg, 0.12);
        let hue_on = [bg, panel, surface];
        let hues = std::array::from_fn(|i| ensure_contrast(theme.ansi[9 + i], &hue_on, 3.0));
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
            titlebar: panel,
            hover,
            active,
            accent_soft,
            border_subtle,
            hues,
        }
    }

    /// A built-in window theme by name ([`WARM_DARK`], [`WARM_LIGHT`]), if `name` is one.
    pub fn builtin_window(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case(WARM_DARK) {
            Some(Self::warm_dark())
        } else if name.eq_ignore_ascii_case(WARM_LIGHT) {
            Some(Self::warm_light())
        } else {
            None
        }
    }

    /// "shellf Warm": warm charcoal and stone greys with a soft copper accent (decision 150).
    pub fn warm_dark() -> Self {
        let c = RgbColor::from_u32;
        Self {
            dark: true,
            bg: c(0x1c1a17),
            panel: c(0x211e1b),
            surface: c(0x282421),
            field_bg: c(0x171512),
            border: c(0x3d3732),
            border_focus: c(0xd4925b),
            text: c(0xece4d9),
            text_muted: c(0xa99d8f),
            text_disabled: c(0x6f665c),
            accent: c(0xd4925b),
            accent_hover: c(0xe0a46f),
            accent_text: c(0x1c1a17),
            button: c(0x2e2a26),
            button_hover: c(0x38332e),
            error: c(0xec8072),
            warning: c(0xe3b462),
            success: c(0xa3c477),
            selection: c(0x4b3a2b),
            caret: c(0xe7a86f),
            placeholder: c(0x8f8477),
            notice_bg: c(0x3a3021),
            overlay_scrim_alpha: 0.55,
            strength: [
                c(0xec8072),
                c(0xe39a63),
                c(0xe3b462),
                c(0xa3c477),
                c(0x7cc2b3),
            ],
            titlebar: c(0x191714),
            hover: c(0x2b2724),
            active: c(0x34302b),
            accent_soft: c(0x3a2d22),
            border_subtle: c(0x2d2926),
            hues: [
                c(0xec8072),
                c(0xa3c477),
                c(0xe3b462),
                c(0x86acd8),
                c(0xcd98c4),
                c(0x7cc2b3),
            ],
        }
    }

    /// "shellf Warm Light": cream paper with the same copper accent, a little deeper.
    pub fn warm_light() -> Self {
        let c = RgbColor::from_u32;
        Self {
            dark: false,
            bg: c(0xfaf6ef),
            panel: c(0xf3ede3),
            surface: c(0xfffcf7),
            field_bg: c(0xffffff),
            border: c(0xd9cebe),
            border_focus: c(0xa95a22),
            text: c(0x2b2622),
            text_muted: c(0x675d53),
            text_disabled: c(0xa0968a),
            accent: c(0xa95a22),
            accent_hover: c(0x934c1b),
            accent_text: c(0xffffff),
            button: c(0xebe3d6),
            button_hover: c(0xe2d8c8),
            error: c(0xa3352a),
            warning: c(0x815400),
            success: c(0x3a6219),
            selection: c(0xf1d9c1),
            caret: c(0xa95a22),
            placeholder: c(0x7f756a),
            notice_bg: c(0xf6e9cc),
            overlay_scrim_alpha: 0.3,
            strength: [
                c(0xb8402f),
                c(0xb4632a),
                c(0x8f6400),
                c(0x4e7a2a),
                c(0x2c7d72),
            ],
            titlebar: c(0xefe8dc),
            hover: c(0xebe4d8),
            active: c(0xe3d9ca),
            accent_soft: c(0xf4e2d0),
            border_subtle: c(0xe6ddd0),
            hues: [
                c(0xb8402f),
                c(0x4e7a2a),
                c(0x8f6400),
                c(0x3b6ea5),
                c(0x94478a),
                c(0x2c7d72),
            ],
        }
    }
}

pub use shellf_core::settings::{
    WARM_LIGHT_WINDOW_THEME as WARM_LIGHT, WARM_WINDOW_THEME as WARM_DARK,
};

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
        check_ui(&UiColors::from_theme(t), &t.name);
    }

    fn check_ui(ui: &UiColors, name: &str) {
        let backs = [
            ui.bg,
            ui.panel,
            ui.surface,
            ui.field_bg,
            ui.button,
            ui.button_hover,
            ui.titlebar,
            ui.hover,
            ui.active,
            ui.accent_soft,
        ];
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
    fn warm_window_themes_are_readable() {
        check_ui(&UiColors::warm_dark(), WARM_DARK);
        check_ui(&UiColors::warm_light(), WARM_LIGHT);
        assert!(UiColors::builtin_window("SHELLF WARM").is_some_and(|u| u.dark));
        assert!(UiColors::builtin_window(WARM_LIGHT).is_some_and(|u| !u.dark));
        assert!(UiColors::builtin_window("Nord").is_none());
        for ui in [UiColors::warm_dark(), UiColors::warm_light()] {
            assert!(contrast(ui.text, ui.selection) >= TEXT_MIN);
            assert!(contrast(ui.border_focus, ui.field_bg) >= 3.0);
            for hue in ui.hues {
                assert!(min_contrast(hue, &[ui.bg, ui.panel, ui.surface]) >= 3.0);
            }
        }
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

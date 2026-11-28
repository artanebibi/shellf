//! Plain-words readability warnings (WCAG 2 contrast). They warn and never block.

use crate::Theme;
use crate::color::contrast;

/// Normal text should reach this ratio (WCAG 2 AA).
pub const TEXT_MIN: f64 = 4.5;

/// What a warning is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    Foreground,
    /// One of the 16 ANSI colours (0 = black ... 15 = bright white).
    Ansi(usize),
    Selection,
}

/// One readability problem.
#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    pub subject: Subject,
    pub ratio: f64,
    /// For example "Normal text is hard to read on this background (3.2:1; aim for 4.5:1
    /// or more)".
    pub message: String,
}

/// The ANSI colours as people say them.
const SPOKEN: [&str; 16] = [
    "Black",
    "Red",
    "Green",
    "Yellow",
    "Blue",
    "Magenta",
    "Cyan",
    "White",
    "Bright black (grey)",
    "Bright red",
    "Bright green",
    "Bright yellow",
    "Bright blue",
    "Bright magenta",
    "Bright cyan",
    "Bright white",
];

/// The ratio as "3.2:1" (rounded down, so 4.46 never shows as a passing 4.5).
pub fn ratio_text(ratio: f64) -> String {
    format!("{:.1}:1", (ratio * 10.0).floor() / 10.0)
}

/// Every place where text in this theme would be hard to read.
///
/// ANSI black on a dark background (and white on a light one) is skipped: programs use
/// those colours for backgrounds and hidden text, so a low ratio is expected there.
pub fn warnings(theme: &Theme) -> Vec<Warning> {
    let mut out = Vec::new();
    let bg = theme.background;
    let ratio = contrast(theme.foreground, bg);
    if ratio < TEXT_MIN {
        out.push(Warning {
            subject: Subject::Foreground,
            ratio,
            message: format!(
                "Normal text is hard to read on this background ({}; aim for 4.5:1 or more)",
                ratio_text(ratio)
            ),
        });
    }
    let dark = crate::color::is_dark(bg);
    for (i, &c) in theme.ansi.iter().enumerate() {
        let same_as_background = (dark && i == 0) || (!dark && (i == 7 || i == 15));
        if same_as_background {
            continue;
        }
        let ratio = contrast(c, bg);
        if ratio < TEXT_MIN {
            out.push(Warning {
                subject: Subject::Ansi(i),
                ratio,
                message: format!(
                    "{} text is hard to read on this background ({}; aim for 4.5:1 or more)",
                    SPOKEN[i],
                    ratio_text(ratio)
                ),
            });
        }
    }
    let selection = theme.effective_selection();
    let ratio = contrast(theme.foreground, selection);
    if ratio < TEXT_MIN {
        out.push(Warning {
            subject: Subject::Selection,
            ratio,
            message: format!(
                "Selected text is hard to read ({}; aim for 4.5:1 or more)",
                ratio_text(ratio)
            ),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use shellf_core::RgbColor;

    #[test]
    fn warns_in_plain_words() {
        let mut t = Theme::campbell();
        t.foreground = RgbColor::from_u32(0x555555);
        t.background = RgbColor::from_u32(0x222222);
        let w = warnings(&t);
        assert_eq!(w[0].subject, Subject::Foreground);
        assert_eq!(
            w[0].message,
            "Normal text is hard to read on this background (2.1:1; aim for 4.5:1 or more)"
        );
        // Campbell's dark blue is a known weak spot; black is skipped on a dark background.
        let w = warnings(&Theme::campbell());
        assert!(w.iter().any(|w| w.subject == Subject::Ansi(4)));
        assert!(!w.iter().any(|w| w.subject == Subject::Ansi(0)));
        assert!(w.iter().all(|w| w.message.contains("aim for 4.5:1")));
    }

    #[test]
    fn high_contrast_has_no_warnings() {
        let registry = crate::ThemeRegistry::builtin();
        let t = registry.get("High Contrast").expect("theme");
        assert_eq!(warnings(t), vec![]);
    }

    #[test]
    fn ratio_rounds_down() {
        assert_eq!(ratio_text(4.46), "4.4:1");
        assert_eq!(ratio_text(21.0), "21.0:1");
    }
}

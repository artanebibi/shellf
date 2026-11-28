//! The theme editor's state (spec F11 "Editor"): 20 colour slots, one being edited with
//! hue, saturation and value controls or a hex code.

use shellf_core::RgbColor;
use shellf_themes::Theme;
use shellf_themes::color::{Hsv, from_hsv, to_hsv};

/// One editable colour of a theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Foreground,
    Background,
    Cursor,
    Selection,
    Ansi(usize),
}

impl Slot {
    /// Every slot in the order the editor shows them.
    pub fn all() -> impl Iterator<Item = Slot> {
        [
            Slot::Foreground,
            Slot::Background,
            Slot::Cursor,
            Slot::Selection,
        ]
        .into_iter()
        .chain((0..16).map(Slot::Ansi))
    }

    pub fn label(self) -> &'static str {
        const ANSI: [&str; 16] = [
            "Black",
            "Red",
            "Green",
            "Yellow",
            "Blue",
            "Magenta",
            "Cyan",
            "White",
            "Bright black",
            "Bright red",
            "Bright green",
            "Bright yellow",
            "Bright blue",
            "Bright magenta",
            "Bright cyan",
            "Bright white",
        ];
        match self {
            Slot::Foreground => "Text",
            Slot::Background => "Background",
            Slot::Cursor => "Cursor",
            Slot::Selection => "Selection",
            Slot::Ansi(i) => ANSI.get(i).copied().unwrap_or("Colour"),
        }
    }

    pub fn get(self, theme: &Theme) -> RgbColor {
        match self {
            Slot::Foreground => theme.foreground,
            Slot::Background => theme.background,
            Slot::Cursor => theme.cursor,
            Slot::Selection => theme.selection_background,
            Slot::Ansi(i) => theme.ansi[i.min(15)],
        }
    }

    pub fn set(self, theme: &mut Theme, color: RgbColor) {
        match self {
            Slot::Foreground => theme.foreground = color,
            Slot::Background => theme.background = color,
            Slot::Cursor => theme.cursor = color,
            Slot::Selection => theme.selection_background = color,
            Slot::Ansi(i) => theme.ansi[i.min(15)] = color,
        }
    }
}

/// A theme being edited.
#[derive(Clone, Debug)]
pub struct EditorState {
    pub theme: Theme,
    slot: Slot,
    /// Kept separately so hue survives while saturation or value is zero (grey or black).
    hsv: Hsv,
}

impl EditorState {
    pub fn new(theme: Theme) -> Self {
        let hsv = to_hsv(theme.foreground);
        Self {
            theme,
            slot: Slot::Foreground,
            hsv,
        }
    }

    pub fn slot(&self) -> Slot {
        self.slot
    }

    pub fn color(&self) -> RgbColor {
        self.slot.get(&self.theme)
    }

    pub fn hsv(&self) -> Hsv {
        self.hsv
    }

    pub fn select(&mut self, slot: Slot) {
        self.slot = slot;
        self.hsv = to_hsv(self.color());
    }

    /// Sets the colour from hue (0..360), saturation and value (0..1).
    pub fn set_hsv(&mut self, hsv: Hsv) {
        self.hsv = Hsv {
            h: hsv.h.clamp(0.0, 360.0),
            s: hsv.s.clamp(0.0, 1.0),
            v: hsv.v.clamp(0.0, 1.0),
        };
        self.slot.set(&mut self.theme, from_hsv(self.hsv));
    }

    /// Sets the colour from a hex code such as `#1e1e2e`; false (nothing changed) if the
    /// text is not a colour.
    pub fn set_hex(&mut self, text: &str) -> bool {
        match RgbColor::parse_hex(text) {
            Ok(color) => {
                self.slot.set(&mut self.theme, color);
                let hsv = to_hsv(color);
                // Keep the hue when the new colour has none (greys).
                self.hsv = if hsv.s == 0.0 || hsv.v == 0.0 {
                    Hsv {
                        h: self.hsv.h,
                        ..hsv
                    }
                } else {
                    hsv
                };
                true
            }
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_cover_every_colour() {
        assert_eq!(Slot::all().count(), 20);
        let mut t = Theme::campbell();
        for (n, slot) in Slot::all().enumerate() {
            slot.set(&mut t, RgbColor::new(n as u8, 0, 0));
        }
        for (n, slot) in Slot::all().enumerate() {
            assert_eq!(
                slot.get(&t),
                RgbColor::new(n as u8, 0, 0),
                "{}",
                slot.label()
            );
        }
    }

    #[test]
    fn hex_and_hsv_edit_the_selected_slot() {
        let mut e = EditorState::new(Theme::campbell());
        e.select(Slot::Ansi(1));
        assert!(e.set_hex("#00ff00"));
        assert_eq!(e.theme.ansi[1], RgbColor::from_u32(0x00ff00));
        assert!((e.hsv().h - 120.0).abs() < 0.01);
        assert!(!e.set_hex("nope"));
        e.set_hsv(Hsv {
            h: 0.0,
            s: 1.0,
            v: 1.0,
        });
        assert_eq!(e.color(), RgbColor::from_u32(0xff0000));
        // A grey keeps the hue the controls were on.
        e.set_hsv(Hsv {
            h: 200.0,
            s: 1.0,
            v: 1.0,
        });
        assert!(e.set_hex("#808080"));
        assert!((e.hsv().h - 200.0).abs() < 0.01);
        assert_eq!(e.theme.foreground, Theme::campbell().foreground);
    }
}

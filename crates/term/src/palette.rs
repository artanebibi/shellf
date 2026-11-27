//! Terminal colours. M1 ships one built-in palette (Campbell, the Windows Terminal
//! default); the themes crate replaces this in M2.

use crate::frame::Rgb;

/// The colours a terminal needs. The 256-colour cube and grey ramp are computed from the
/// standard xterm formula; truecolour passes through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub selection_background: Rgb,
    /// Background of the current search match and of other matches.
    pub search_match_background: Rgb,
    /// The 16 ANSI colours: black, red, green, yellow, blue, magenta, cyan, white, then the
    /// bright versions in the same order.
    pub ansi: [Rgb; 16],
}

const fn hex(v: u32) -> Rgb {
    Rgb {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    }
}

impl Palette {
    /// Campbell: the Windows Terminal default colours.
    pub fn campbell() -> Self {
        Self {
            foreground: hex(0xCCCCCC),
            background: hex(0x0C0C0C),
            cursor: hex(0xFFFFFF),
            selection_background: hex(0x3A3A3A),
            search_match_background: hex(0x7A5C12),
            ansi: [
                hex(0x0C0C0C),
                hex(0xC50F1F),
                hex(0x13A10E),
                hex(0xC19C00),
                hex(0x0037DA),
                hex(0x881798),
                hex(0x3A96DD),
                hex(0xCCCCCC),
                hex(0x767676),
                hex(0xE74856),
                hex(0x16C60C),
                hex(0xF9F1A5),
                hex(0x3B78FF),
                hex(0xB4009E),
                hex(0x61D6D6),
                hex(0xF2F2F2),
            ],
        }
    }

    /// One of the 256 indexed colours: the 16 ANSI colours, then the 6x6x6 cube
    /// (levels 0, 95, 135, 175, 215, 255) and the 24-step grey ramp (8, 18, ... 238).
    pub fn indexed(&self, index: u8) -> Rgb {
        match index {
            0..=15 => self.ansi[usize::from(index)],
            16..=231 => {
                let i = index - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
                Rgb {
                    r: level(i / 36),
                    g: level((i / 6) % 6),
                    b: level(i % 6),
                }
            }
            232..=255 => {
                let v = 8 + 10 * (index - 232);
                Rgb { r: v, g: v, b: v }
            }
        }
    }
}

/// About two thirds of the colour's intensity (SGR 2, "faint").
pub(crate) fn dim(c: Rgb) -> Rgb {
    let f = |v: u8| ((u16::from(v) * 2) / 3) as u8;
    Rgb {
        r: f(c.r),
        g: f(c.g),
        b: f(c.b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn campbell_matches_windows_terminal() {
        let p = Palette::campbell();
        assert_eq!(p.foreground, hex(0xCCCCCC));
        assert_eq!(p.background, hex(0x0C0C0C));
        assert_eq!(p.cursor, hex(0xFFFFFF));
        assert_eq!(p.ansi[1], hex(0xC50F1F));
        assert_eq!(p.ansi[5], hex(0x881798));
        assert_eq!(p.ansi[8], hex(0x767676));
        assert_eq!(p.ansi[11], hex(0xF9F1A5));
        assert_eq!(p.ansi[15], hex(0xF2F2F2));
        assert_ne!(p.selection_background, p.background);
        assert_ne!(p.search_match_background, p.selection_background);
    }

    #[test]
    fn xterm_cube_and_grey_ramp() {
        let p = Palette::campbell();
        assert_eq!(p.indexed(3), p.ansi[3]);
        assert_eq!(p.indexed(16), Rgb { r: 0, g: 0, b: 0 });
        assert_eq!(p.indexed(196), Rgb { r: 255, g: 0, b: 0 });
        assert_eq!(p.indexed(21), Rgb { r: 0, g: 0, b: 255 });
        assert_eq!(
            p.indexed(110),
            Rgb {
                r: 135,
                g: 175,
                b: 215
            }
        );
        assert_eq!(
            p.indexed(231),
            Rgb {
                r: 255,
                g: 255,
                b: 255
            }
        );
        assert_eq!(p.indexed(232), Rgb { r: 8, g: 8, b: 8 });
        assert_eq!(
            p.indexed(244),
            Rgb {
                r: 128,
                g: 128,
                b: 128
            }
        );
        assert_eq!(
            p.indexed(255),
            Rgb {
                r: 238,
                g: 238,
                b: 238
            }
        );
    }

    #[test]
    fn dim_is_two_thirds() {
        assert_eq!(
            dim(Rgb {
                r: 255,
                g: 30,
                b: 0
            }),
            Rgb {
                r: 170,
                g: 20,
                b: 0
            }
        );
    }
}

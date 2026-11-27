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

impl Palette {
    /// Campbell: the Windows Terminal default colours.
    pub fn campbell() -> Self {
        unimplemented!("term worker")
    }
}

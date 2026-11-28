//! What the view needs to draw one frame: plain data, no locks, no alacritty types.

/// A colour, already resolved (palette, 256-colour cube, truecolour, bold-as-bright, dim,
/// inverse, selection and search highlights are all applied).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// Underline style (SGR 4 and its variants).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Underline {
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

/// Cursor shape requested by the remote program (DECSCUSR) or the default block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Underline,
    Beam,
    /// Drawn when the terminal does not have keyboard focus.
    HollowBlock,
}

/// One frame of the visible screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub cols: u16,
    pub rows: u16,
    /// Exactly `rows` lines, top to bottom.
    pub lines: Vec<FrameLine>,
    /// `None` when the cursor is hidden (DECTCEM) or scrolled out of view.
    pub cursor: Option<Cursor>,
    /// How many lines the view is scrolled back into history (0 = following output).
    pub display_offset: usize,
    /// How many lines of history exist above the screen (for a scroll bar).
    pub history_size: usize,
    /// The colours of empty cells.
    pub default_fg: Rgb,
    pub default_bg: Rgb,
    /// True while a full-screen program uses the alternate screen (vim, htop, less...).
    /// Keyword highlighting switches off then (spec F12, M3).
    pub alt_screen: bool,
    /// The 16 ANSI colours in use (theme plus any changes the program made), so keyword
    /// highlighting can paint with the theme's red, green and so on.
    pub ansi: [Rgb; 16],
}

/// One visible line as runs of equally styled cells.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct FrameLine {
    /// Runs cover the whole line from column 0, in order, without gaps. A wide character
    /// (CJK, most emoji) always gets a run of its own with `width == 2`.
    pub runs: Vec<Run>,
}

/// Consecutive cells with the same look.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// First column of the run.
    pub start_col: u16,
    /// Width in cells (not characters).
    pub width: u16,
    /// The text, including combining characters; spaces for empty cells.
    pub text: String,
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: Underline,
    pub strikethrough: bool,
}

/// Where and how to draw the cursor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    pub shape: CursorShape,
    pub color: Rgb,
    /// True when the cursor sits on a wide character (draw it two cells wide).
    pub wide: bool,
}

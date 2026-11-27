//! `shellf-term`: terminal emulation for one session (spec F3), built on `alacritty_terminal`.
//!
//! **Threading (spec rules 4 and 5):** the session's background task calls
//! [`Terminal::feed`] with server output; the parser runs there, never on the UI thread.
//! The UI thread copies one [`Frame`] per drawn frame with [`Terminal::frame`]. The grid sits
//! behind a lock held only while parsing one chunk or copying one frame. The owner is woken
//! at most once per frame: [`TermHost::wake`] is called once after new output, then not
//! again until the next [`Terminal::frame`].
//!
//! Nothing here knows about SSH or GPUI. Keys, mouse, paste and focus are turned into bytes
//! for the server by [`input`]. Colours come from a [`Palette`] (themes arrive in M2).
//!
//! INTERFACE CONTRACT: the app crate is written against the public items below. Add items
//! freely; do not change or remove these signatures without telling the lead.

mod frame;
pub mod input;
pub mod palette;
mod terminal;
mod url;

pub use frame::{Cursor, CursorShape, Frame, FrameLine, Rgb, Run, Underline};

/// Log targets of the terminal engine. At `debug` and `trace` level they print terminal data
/// (titles, escape sequences), which must never be logged: a logger that allows more than
/// `info` must cap these targets at `info`.
pub const ENGINE_LOG_TARGETS: &[&str] = &["alacritty_terminal", "vte"];
pub use palette::Palette;
pub use terminal::{
    GridPoint, SearchDirection, SearchError, SelectionKind, TermConfig, TermHost, TermSize,
    Terminal,
};

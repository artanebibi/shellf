//! The terminal: alacritty's grid and parser behind one lock.

use std::sync::Arc;

use crate::frame::Frame;
use crate::input::Modes;
use crate::palette::Palette;

/// Grid size in cells, and one cell's size in device pixels (sent to the server with the
/// PTY size, so programs that care about pixels get them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TermSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

/// What the terminal asks its owner to do. Called from the thread that runs
/// [`Terminal::feed`] (while the grid lock is held), so every method must return quickly:
/// queue the work, never block, never call back into the `Terminal`.
pub trait TermHost: Send + Sync + 'static {
    /// Bytes the terminal must send back to the server (answers to status and colour
    /// queries such as DSR and DA). The owner forwards them to the SSH channel.
    fn reply(&self, bytes: Vec<u8>);
    /// New output was parsed; redraw soon. Called once, then not again until the next
    /// [`Terminal::frame`], however much output arrives.
    fn wake(&self);
    /// The remote program set (`Some`) or reset (`None`) the window title (OSC 0/2).
    fn title(&self, title: Option<String>) {
        let _ = title;
    }
    /// The remote program rang the bell (BEL).
    fn bell(&self) {}
}

/// Terminal options.
#[derive(Clone, Debug, PartialEq)]
pub struct TermConfig {
    /// Lines of history kept above the screen (spec F3: default 10,000).
    pub scrollback_lines: usize,
    pub palette: Palette,
}

impl Default for TermConfig {
    fn default() -> Self {
        Self {
            scrollback_lines: 10_000,
            palette: Palette::campbell(),
        }
    }
}

/// A cell in the visible area: column from the left, row from the top of the screen as
/// currently displayed (so it already accounts for scrolling back).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridPoint {
    pub col: u16,
    pub row: u16,
}

/// How a mouse selection grows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionKind {
    /// Character by character (single click and drag).
    Simple,
    /// Whole words (double click).
    Word,
    /// Whole lines (triple click).
    Line,
    /// A rectangle (Alt + drag).
    Block,
}

/// Which way a scrollback search goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchDirection {
    /// Towards newer output.
    Forward,
    /// Towards older output.
    Backward,
}

/// Why a search pattern was refused. The message is plain words for the search box.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SearchError(pub String);

/// One terminal (one SSH session). Cheap to clone; all clones share the same grid.
/// `Send + Sync`: the background task feeds it while the UI thread draws it.
#[derive(Clone)]
pub struct Terminal {
    _private: Arc<()>,
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The grid holds output from the user's machines; never print it.
        f.write_str("Terminal([redacted])")
    }
}

impl Terminal {
    /// A new, empty terminal.
    pub fn new(size: TermSize, config: TermConfig, host: Arc<dyn TermHost>) -> Self {
        let _ = (size, config, host);
        unimplemented!("term worker")
    }

    /// Parses output from the server. Background thread only.
    pub fn feed(&self, bytes: &[u8]) {
        let _ = bytes;
        unimplemented!("term worker")
    }

    /// Changes the grid size (lines reflow; history is kept).
    pub fn resize(&self, size: TermSize) {
        let _ = size;
        unimplemented!("term worker")
    }

    /// The current size.
    pub fn size(&self) -> TermSize {
        unimplemented!("term worker")
    }

    /// Copies what the view needs for one frame. Holds the lock briefly; re-arms
    /// [`TermHost::wake`]. `focused` picks the hollow cursor when the view lacks focus.
    pub fn frame(&self, focused: bool) -> Frame {
        let _ = focused;
        unimplemented!("term worker")
    }

    /// Modes that decide how keys, mouse and paste are encoded (see [`crate::input`]).
    pub fn modes(&self) -> Modes {
        unimplemented!("term worker")
    }

    /// Scrolls the view by `lines` (positive = back into history). On the alternate
    /// screen the caller should send arrow keys instead when `Modes::alternate_scroll`.
    pub fn scroll_lines(&self, lines: i32) {
        let _ = lines;
        unimplemented!("term worker")
    }

    /// Scrolls one screen up (`true`) or down.
    pub fn scroll_page(&self, up: bool) {
        let _ = up;
        unimplemented!("term worker")
    }

    /// Back to the live output.
    pub fn scroll_to_bottom(&self) {
        unimplemented!("term worker")
    }

    /// Starts a selection at `point`, replacing any previous one.
    pub fn start_selection(&self, point: GridPoint, kind: SelectionKind) {
        let _ = (point, kind);
        unimplemented!("term worker")
    }

    /// Moves the end of the current selection to `point` (mouse drag).
    pub fn extend_selection(&self, point: GridPoint) {
        let _ = point;
        unimplemented!("term worker")
    }

    /// Removes the selection.
    pub fn clear_selection(&self) {
        unimplemented!("term worker")
    }

    /// The selected text, with line breaks where lines were not wrapped.
    pub fn selected_text(&self) -> Option<String> {
        unimplemented!("term worker")
    }

    /// Finds the next match of `pattern` (a regular expression; plain text works) in the
    /// whole history, highlights it, scrolls to it and returns `true`, or `false` when there
    /// is none. Spec F3: search in scrollback with highlights.
    pub fn search(&self, pattern: &str, direction: SearchDirection) -> Result<bool, SearchError> {
        let _ = (pattern, direction);
        unimplemented!("term worker")
    }

    /// Removes search highlights.
    pub fn clear_search(&self) {
        unimplemented!("term worker")
    }

    /// The URL under `point`, if any (spec F3: clickable URLs; only `http`, `https`).
    pub fn url_at(&self, point: GridPoint) -> Option<String> {
        let _ = point;
        unimplemented!("term worker")
    }

    /// Applies new options (palette, history length) without losing the screen.
    pub fn set_config(&self, config: TermConfig) {
        let _ = config;
        unimplemented!("term worker")
    }
}

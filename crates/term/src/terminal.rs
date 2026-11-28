//! The terminal: alacritty's grid and parser behind one lock.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::{BuildError, Match, RegexIter, RegexSearch};
use alacritty_terminal::term::{Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Color, CursorShape as AnsiCursorShape, CursorStyle as AnsiCursorStyle, NamedColor, Processor,
    Rgb as AnsiRgb,
};

use crate::frame::{Cursor, CursorShape, Frame, FrameLine, Rgb, Run, Underline};
use crate::input::{Modes, MouseEncoding, MouseReporting};
use crate::palette::{Palette, dim};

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
/// [`Terminal::feed`], right after each parsed chunk (the grid lock is already released;
/// events come in order, with one `reply` per chunk), so every method must return quickly:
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
    /// The cursor shape until a program asks for another one (DECSCUSR). Only
    /// [`CursorShape::Block`], [`CursorShape::Underline`] and [`CursorShape::Beam`] apply.
    pub cursor_shape: CursorShape,
}

impl Default for TermConfig {
    fn default() -> Self {
        Self {
            scrollback_lines: 10_000,
            palette: Palette::campbell(),
            cursor_shape: CursorShape::Block,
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
    shared: Arc<Shared>,
}

// The contract: one terminal is shared between the session task and the UI thread.
const _: fn() = || {
    fn assert_shared<T: Clone + Send + Sync>() {}
    assert_shared::<Terminal>();
};

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The grid holds output from the user's machines; never print it.
        f.write_str("Terminal([redacted])")
    }
}

/// Output is parsed in slices of this size so the UI thread can take the lock between them.
const FEED_SLICE: usize = 64 * 1024;

/// At most this many search matches are highlighted in one frame.
const MAX_VISIBLE_MATCHES: usize = 4096;

struct Shared {
    inner: FairMutex<Inner>,
    /// True after [`TermHost::wake`] was called and before the next [`Terminal::frame`].
    woken: AtomicBool,
    host: Arc<dyn TermHost>,
}

struct Inner {
    term: Term<Proxy>,
    parser: Processor,
    palette: Palette,
    size: TermSize,
    queue: Queue,
    search: Option<SearchState>,
    drag: Option<Drag>,
}

struct SearchState {
    pattern: String,
    regex: RegexSearch,
    current: Option<Match>,
}

/// A mouse selection in progress: where it started, so it can be rebuilt as the mouse moves.
struct Drag {
    ty: SelectionType,
    anchor: Point,
    /// The range as last set, to notice when new output moved the selection.
    last_range: Option<SelectionRange>,
}

type ColorFormatter = Arc<dyn Fn(AnsiRgb) -> String + Send + Sync>;
type SizeFormatter = Arc<dyn Fn(WindowSize) -> String + Send + Sync>;

/// An event from the parser, answered once the chunk is parsed (in order).
enum Pending {
    Write(String),
    Color(usize, ColorFormatter),
    Size(SizeFormatter),
    Title(Option<String>),
    Bell,
}

/// Events queued by the listener. Only touched while the terminal lock is held, so this
/// inner mutex is never contended and the listener never blocks.
#[derive(Clone, Default)]
struct Queue(Arc<Mutex<Vec<Pending>>>);

impl Queue {
    fn push(&self, item: Pending) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(item);
    }

    fn take(&self) -> Vec<Pending> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The `EventListener` given to alacritty: queues what the host must hear about.
struct Proxy {
    queue: Queue,
}

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let item = match event {
            Event::PtyWrite(text) => Pending::Write(text),
            Event::ColorRequest(index, format) => Pending::Color(index, format),
            Event::TextAreaSizeRequest(format) => Pending::Size(format),
            Event::Title(title) => Pending::Title(Some(title)),
            Event::ResetTitle => Pending::Title(None),
            Event::Bell => Pending::Bell,
            // OSC 52 is off (decision 050): remote programs may not read the clipboard,
            // and silent writes wait for an opt-in setting.
            Event::ClipboardStore(..) | Event::ClipboardLoad(..) => return,
            _ => return,
        };
        self.queue.push(item);
    }
}

/// What to tell the host after one parsed chunk.
#[derive(Default)]
struct HostCalls {
    reply: Vec<u8>,
    title: Option<Option<String>>,
    bell: bool,
}

/// Grid dimensions for alacritty.
struct Dims {
    cols: usize,
    rows: usize,
}

impl Dimensions for Dims {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

fn clamp_size(size: TermSize) -> TermSize {
    TermSize {
        cols: size.cols.max(2),
        rows: size.rows.max(1),
        ..size
    }
}

fn dims(size: TermSize) -> Dims {
    Dims {
        cols: usize::from(size.cols),
        rows: usize::from(size.rows),
    }
}

fn term_config(config: &TermConfig) -> alacritty_terminal::term::Config {
    let shape = match config.cursor_shape {
        CursorShape::Underline => AnsiCursorShape::Underline,
        CursorShape::Beam => AnsiCursorShape::Beam,
        CursorShape::Block | CursorShape::HollowBlock => AnsiCursorShape::Block,
    };
    alacritty_terminal::term::Config {
        scrolling_history: config.scrollback_lines,
        default_cursor_style: AnsiCursorStyle {
            shape,
            blinking: false,
        },
        osc52: Osc52::Disabled,
        ..Default::default()
    }
}

fn rgb(c: AnsiRgb) -> Rgb {
    Rgb {
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

impl Terminal {
    /// A new, empty terminal.
    pub fn new(size: TermSize, config: TermConfig, host: Arc<dyn TermHost>) -> Self {
        let size = clamp_size(size);
        let queue = Queue::default();
        let proxy = Proxy {
            queue: queue.clone(),
        };
        let term = Term::new(term_config(&config), &dims(size), proxy);
        let inner = Inner {
            term,
            parser: Processor::new(),
            palette: config.palette,
            size,
            queue,
            search: None,
            drag: None,
        };
        Self {
            shared: Arc::new(Shared {
                inner: FairMutex::new(inner),
                woken: AtomicBool::new(false),
                host,
            }),
        }
    }

    /// Parses output from the server. Background thread only.
    ///
    /// `feed(&[])` parses nothing but ends a synchronized update (mode 2026) whose time is
    /// up; see [`Terminal::sync_deadline`].
    pub fn feed(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            self.feed_slice(bytes);
        }
        for slice in bytes.chunks(FEED_SLICE) {
            self.feed_slice(slice);
        }
    }

    fn feed_slice(&self, bytes: &[u8]) {
        let (calls, changed) = {
            let mut guard = self.shared.inner.lock();
            let inner = &mut *guard;
            let mut changed = !bytes.is_empty();
            if let Some(deadline) = inner.parser.sync_timeout().sync_timeout()
                && deadline <= Instant::now()
            {
                inner.parser.stop_sync(&mut inner.term);
                changed = true;
            }
            inner.parser.advance(&mut inner.term, bytes);
            (inner.host_calls(), changed)
        };
        // The host hears about events after the lock is released.
        let host = &self.shared.host;
        if !calls.reply.is_empty() {
            host.reply(calls.reply);
        }
        if let Some(title) = calls.title {
            host.title(title);
        }
        if calls.bell {
            host.bell();
        }
        if changed && !self.shared.woken.swap(true, Ordering::AcqRel) {
            host.wake();
        }
    }

    /// When a synchronized update (mode 2026) is holding back output, the time after which
    /// the session task should call `feed(&[])` to show it anyway. `None` when nothing waits.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.shared
            .inner
            .lock()
            .parser
            .sync_timeout()
            .sync_timeout()
    }

    /// Changes the grid size (lines reflow; history is kept).
    pub fn resize(&self, size: TermSize) {
        let size = clamp_size(size);
        let mut inner = self.shared.inner.lock();
        if size.cols != inner.size.cols {
            // alacritty drops the selection when the width changes; stop the drag too.
            inner.drag = None;
        }
        inner.size = size;
        inner.term.resize(dims(size));
    }

    /// The current size.
    pub fn size(&self) -> TermSize {
        self.shared.inner.lock().size
    }

    /// Copies what the view needs for one frame. Holds the lock briefly; re-arms
    /// [`TermHost::wake`]. `focused` picks the hollow cursor when the view lacks focus.
    pub fn frame(&self, focused: bool) -> Frame {
        // Re-arm first, so output parsed while we copy wakes the owner again.
        self.shared.woken.store(false, Ordering::Release);
        let mut inner = self.shared.inner.lock();
        inner.frame(focused)
    }

    /// Modes that decide how keys, mouse and paste are encoded (see [`crate::input`]).
    pub fn modes(&self) -> Modes {
        modes_from(*self.shared.inner.lock().term.mode())
    }

    /// Scrolls the view by `lines` (positive = back into history). On the alternate
    /// screen the caller should send arrow keys instead when `Modes::alternate_scroll`.
    pub fn scroll_lines(&self, lines: i32) {
        self.shared
            .inner
            .lock()
            .term
            .scroll_display(Scroll::Delta(lines));
    }

    /// Scrolls one screen up (`true`) or down.
    pub fn scroll_page(&self, up: bool) {
        let scroll = if up { Scroll::PageUp } else { Scroll::PageDown };
        self.shared.inner.lock().term.scroll_display(scroll);
    }

    /// Back to the live output.
    pub fn scroll_to_bottom(&self) {
        self.shared.inner.lock().term.scroll_display(Scroll::Bottom);
    }

    /// Starts a selection at `point`, replacing any previous one.
    pub fn start_selection(&self, point: GridPoint, kind: SelectionKind) {
        let mut guard = self.shared.inner.lock();
        let inner = &mut *guard;
        let ty = match kind {
            SelectionKind::Simple => SelectionType::Simple,
            SelectionKind::Word => SelectionType::Semantic,
            SelectionKind::Line => SelectionType::Lines,
            SelectionKind::Block => SelectionType::Block,
        };
        let anchor = inner.to_point(point);
        let selection = Selection::new(ty, anchor, Side::Left);
        let last_range = selection.to_range(&inner.term);
        inner.term.selection = Some(selection);
        inner.drag = Some(Drag {
            ty,
            anchor,
            last_range,
        });
    }

    /// Moves the end of the current selection to `point` (mouse drag).
    pub fn extend_selection(&self, point: GridPoint) {
        let mut guard = self.shared.inner.lock();
        let inner = &mut *guard;
        let end = inner.to_point(point);
        let Some(drag) = inner.drag.as_mut() else {
            return;
        };
        // New output may have moved the selection up; move the anchor with it.
        if let Some(last) = drag.last_range
            && let Some(now) = inner
                .term
                .selection
                .as_ref()
                .and_then(|s| s.to_range(&inner.term))
        {
            drag.anchor.line += now.start.line.0 - last.start.line.0;
        }
        let anchor = drag.anchor;
        let forward = match drag.ty {
            SelectionType::Block => end.column >= anchor.column,
            _ => end >= anchor,
        };
        let (anchor_side, end_side) = if forward {
            (Side::Left, Side::Right)
        } else {
            (Side::Right, Side::Left)
        };
        let mut selection = Selection::new(drag.ty, anchor, anchor_side);
        // Without sub-cell positions, a drag that stays in the first cell selects nothing
        // (so a slightly shaky click does not select a character).
        let in_first_cell =
            end == anchor && matches!(drag.ty, SelectionType::Simple | SelectionType::Block);
        if !in_first_cell {
            selection.update(end, end_side);
        }
        drag.last_range = selection.to_range(&inner.term);
        inner.term.selection = Some(selection);
    }

    /// Removes the selection.
    pub fn clear_selection(&self) {
        let mut inner = self.shared.inner.lock();
        inner.term.selection = None;
        inner.drag = None;
    }

    /// The selected text, with line breaks where lines were not wrapped.
    pub fn selected_text(&self) -> Option<String> {
        self.shared
            .inner
            .lock()
            .term
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    /// Finds the next match of `pattern` (a regular expression; plain text works) in the
    /// whole history, highlights it, scrolls to it and returns `true`, or `false` when there
    /// is none. Spec F3: search in scrollback with highlights.
    pub fn search(&self, pattern: &str, direction: SearchDirection) -> Result<bool, SearchError> {
        let mut guard = self.shared.inner.lock();
        let inner = &mut *guard;
        if pattern.is_empty() {
            inner.search = None;
            return Ok(false);
        }
        if inner.search.as_ref().map(|s| s.pattern.as_str()) != Some(pattern) {
            let regex = RegexSearch::new(pattern).map_err(|err| search_error(&err))?;
            inner.search = Some(SearchState {
                pattern: pattern.to_owned(),
                regex,
                current: None,
            });
        }
        let Some(search) = inner.search.as_mut() else {
            return Ok(false);
        };
        let term = &mut inner.term;
        let offset = term.grid().display_offset() as i32;
        let (origin, dir, side) = match (&search.current, direction) {
            (Some(m), SearchDirection::Forward) => (
                m.end().add(&*term, Boundary::None, 1),
                Direction::Right,
                Side::Left,
            ),
            (Some(m), SearchDirection::Backward) => (
                m.start().sub(&*term, Boundary::None, 1),
                Direction::Left,
                Side::Right,
            ),
            (None, SearchDirection::Forward) => (
                Point::new(Line(-offset), Column(0)),
                Direction::Right,
                Side::Left,
            ),
            (None, SearchDirection::Backward) => (
                Point::new(
                    Line(term.screen_lines() as i32 - 1 - offset),
                    term.last_column(),
                ),
                Direction::Left,
                Side::Right,
            ),
        };
        let found = term.search_next(&mut search.regex, origin, dir, side, None);
        if let Some(m) = &found {
            term.scroll_to_point(*m.end());
            term.scroll_to_point(*m.start());
        }
        let hit = found.is_some();
        search.current = found;
        Ok(hit)
    }

    /// Removes search highlights.
    pub fn clear_search(&self) {
        self.shared.inner.lock().search = None;
    }

    /// The URL under `point`, if any (spec F3: clickable URLs; only `http`, `https`).
    pub fn url_at(&self, point: GridPoint) -> Option<String> {
        let inner = self.shared.inner.lock();
        let point = inner.to_point(point);
        crate::url::url_at(&inner.term, point)
    }

    /// Applies new options (palette, history length) without losing the screen.
    pub fn set_config(&self, config: TermConfig) {
        let options = term_config(&config);
        let mut inner = self.shared.inner.lock();
        inner.palette = config.palette;
        inner.term.set_options(options);
        // `set_options` repeats the current title; the host already knows it.
        let _ = inner.queue.take();
    }
}

fn search_error(err: &BuildError) -> SearchError {
    let text = err.to_string();
    if text.contains("word boundar") {
        SearchError("Word boundaries (\\b) are not supported in search. Try without them.".into())
    } else if text.contains("capacity") || text.contains("exceed") {
        SearchError("This search pattern is too complex. Try a shorter one.".into())
    } else {
        SearchError(
            "This is not a valid search pattern. Check brackets, backslashes and characters \
             such as ( [ * + ? that have a special meaning."
                .into(),
        )
    }
}

pub(crate) fn modes_from(mode: TermMode) -> Modes {
    let mouse = if mode.contains(TermMode::MOUSE_MOTION) {
        MouseReporting::Motion
    } else if mode.contains(TermMode::MOUSE_DRAG) {
        MouseReporting::Drag
    } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
        MouseReporting::Click
    } else {
        MouseReporting::Off
    };
    let mouse_encoding = if mode.contains(TermMode::SGR_MOUSE) {
        MouseEncoding::Sgr
    } else if mode.contains(TermMode::UTF8_MOUSE) {
        MouseEncoding::Utf8
    } else {
        MouseEncoding::Default
    };
    Modes {
        app_cursor: mode.contains(TermMode::APP_CURSOR),
        app_keypad: mode.contains(TermMode::APP_KEYPAD),
        bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        mouse,
        mouse_encoding,
        alt_screen: mode.contains(TermMode::ALT_SCREEN),
        alternate_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
        focus_reporting: mode.contains(TermMode::FOCUS_IN_OUT),
    }
}

impl Inner {
    /// A visible cell as a grid point (accounts for scrolling back).
    fn to_point(&self, point: GridPoint) -> Point {
        let offset = self.term.grid().display_offset() as i32;
        let row = i32::from(point.row.min(self.size.rows - 1));
        let col = usize::from(point.col.min(self.size.cols - 1));
        Point::new(Line(row - offset), Column(col))
    }

    fn colors(&self) -> ColorResolver<'_> {
        ColorResolver {
            palette: &self.palette,
            overrides: self.term.colors(),
        }
    }

    /// Answers the queued events, in order.
    fn host_calls(&mut self) -> HostCalls {
        let mut calls = HostCalls::default();
        for item in self.queue.take() {
            match item {
                Pending::Write(text) => calls.reply.extend_from_slice(text.as_bytes()),
                Pending::Color(index, format) => {
                    let c = self.colors().index(index);
                    let text = format(AnsiRgb {
                        r: c.r,
                        g: c.g,
                        b: c.b,
                    });
                    calls.reply.extend_from_slice(text.as_bytes());
                }
                Pending::Size(format) => {
                    let text = format(window_size(self.size));
                    calls.reply.extend_from_slice(text.as_bytes());
                }
                Pending::Title(title) => calls.title = Some(title),
                Pending::Bell => calls.bell = true,
            }
        }
        calls
    }

    fn frame(&mut self, focused: bool) -> Frame {
        let Inner {
            term,
            palette,
            size,
            search,
            ..
        } = self;
        let colors = ColorResolver {
            palette,
            overrides: term.colors(),
        };
        let cols = usize::from(size.cols);
        let rows = usize::from(size.rows);
        let offset = term.grid().display_offset();

        // Every match on the visible lines (and the wrapped lines they continue).
        let matches: Vec<Match> = match search.as_mut() {
            Some(search) => {
                let top = Point::new(Line(-(offset as i32)), Column(0));
                let bottom = Point::new(Line(rows as i32 - 1 - offset as i32), term.last_column());
                let start = term.line_search_left(top);
                let end = term.line_search_right(bottom);
                RegexIter::new(start, end, Direction::Right, term, &mut search.regex)
                    .take(MAX_VISIBLE_MATCHES)
                    .collect()
            }
            None => Vec::new(),
        };
        let mut next_match = 0;

        let content = term.renderable_content();
        let selection = content.selection;
        let grid = term.grid();
        let mut lines = Vec::with_capacity(rows);
        for row in 0..rows {
            let line = Line(row as i32 - offset as i32);
            let cells = &grid[line];
            let mut runs: Vec<Run> = Vec::new();
            let mut last_wide = true;
            let mut col = 0;
            while col < cols {
                let cell = &cells[Column(col)];
                let point = Point::new(line, Column(col));
                let flags = cell.flags;

                let mut fg = colors.fg(cell.fg, flags);
                let mut bg = colors.bg(cell.bg);
                if flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if flags.contains(Flags::HIDDEN) {
                    fg = bg;
                }
                while next_match < matches.len() && *matches[next_match].end() < point {
                    next_match += 1;
                }
                if next_match < matches.len() && *matches[next_match].start() <= point {
                    bg = palette.search_match_background;
                }
                if selection.is_some_and(|s| s.contains(point)) {
                    bg = palette.selection_background;
                }
                let underline = if flags.contains(Flags::DOUBLE_UNDERLINE) {
                    Underline::Double
                } else if flags.contains(Flags::UNDERCURL) {
                    Underline::Curly
                } else if flags.contains(Flags::DOTTED_UNDERLINE) {
                    Underline::Dotted
                } else if flags.contains(Flags::DASHED_UNDERLINE) {
                    Underline::Dashed
                } else if flags.contains(Flags::UNDERLINE) {
                    Underline::Single
                } else {
                    Underline::None
                };
                let bold = flags.contains(Flags::BOLD);
                let italic = flags.contains(Flags::ITALIC);
                let strikethrough = flags.contains(Flags::STRIKEOUT);

                let spacer =
                    flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
                let mut text = String::new();
                if spacer || cell.c.is_control() {
                    text.push(' ');
                } else {
                    text.push(cell.c);
                    text.extend(cell.zerowidth().into_iter().flatten());
                }

                let wide = flags.contains(Flags::WIDE_CHAR) && !spacer;
                let width = if wide { 2.min(cols - col) } else { 1 };
                let same_style = |r: &Run| {
                    r.fg == fg
                        && r.bg == bg
                        && r.bold == bold
                        && r.italic == italic
                        && r.underline == underline
                        && r.strikethrough == strikethrough
                };
                match runs.last_mut() {
                    Some(last) if !wide && !last_wide && same_style(last) => {
                        last.text.push_str(&text);
                        last.width += 1;
                    }
                    _ => runs.push(Run {
                        start_col: col as u16,
                        width: width as u16,
                        text,
                        fg,
                        bg,
                        bold,
                        italic,
                        underline,
                        strikethrough,
                    }),
                }
                last_wide = wide;
                col += width;
            }
            lines.push(FrameLine { runs });
        }

        let cursor = {
            let c = content.cursor;
            let row = c.point.line.0 + offset as i32;
            let visible = row >= 0 && (row as usize) < rows;
            let shape = match c.shape {
                AnsiCursorShape::Hidden => None,
                _ if !focused => Some(CursorShape::HollowBlock),
                AnsiCursorShape::Block => Some(CursorShape::Block),
                AnsiCursorShape::Underline => Some(CursorShape::Underline),
                AnsiCursorShape::Beam => Some(CursorShape::Beam),
                AnsiCursorShape::HollowBlock => Some(CursorShape::HollowBlock),
            };
            match shape {
                Some(shape) if visible => Some(Cursor {
                    col: c.point.column.0 as u16,
                    row: row as u16,
                    shape,
                    color: colors.index(NamedColor::Cursor as usize),
                    wide: grid[c.point].flags.contains(Flags::WIDE_CHAR),
                }),
                _ => None,
            }
        };

        Frame {
            cols: size.cols,
            rows: size.rows,
            lines,
            cursor,
            display_offset: offset,
            history_size: grid.history_size(),
            default_fg: colors.index(NamedColor::Foreground as usize),
            default_bg: colors.index(NamedColor::Background as usize),
            alt_screen: content.mode.contains(TermMode::ALT_SCREEN),
            ansi: std::array::from_fn(|i| colors.index(i)),
        }
    }
}

/// The size for a pixel-size report, scaled down so `cells * pixels` fits in a `u16`.
fn window_size(size: TermSize) -> WindowSize {
    let fit = |cells: u16, px: u16| px.min(u16::MAX / cells.max(1));
    WindowSize {
        num_lines: size.rows,
        num_cols: size.cols,
        cell_width: fit(size.cols, size.cell_width),
        cell_height: fit(size.rows, size.cell_height),
    }
}

/// Turns alacritty colours into RGB using the palette and colours set by the program
/// (OSC 4/10/11/12).
pub(crate) struct ColorResolver<'a> {
    palette: &'a Palette,
    overrides: &'a alacritty_terminal::term::color::Colors,
}

impl ColorResolver<'_> {
    pub(crate) fn index(&self, index: usize) -> Rgb {
        if index < alacritty_terminal::term::color::COUNT
            && let Some(c) = self.overrides[index]
        {
            return rgb(c);
        }
        let p = self.palette;
        const FG: usize = NamedColor::Foreground as usize;
        const BG: usize = NamedColor::Background as usize;
        const CURSOR: usize = NamedColor::Cursor as usize;
        const DIM_BLACK: usize = NamedColor::DimBlack as usize;
        const DIM_WHITE: usize = NamedColor::DimWhite as usize;
        const DIM_FG: usize = NamedColor::DimForeground as usize;
        match index {
            0..=255 => p.indexed(index as u8),
            FG => p.foreground,
            BG => p.background,
            CURSOR => p.cursor,
            DIM_BLACK..=DIM_WHITE => dim(self.index(index - DIM_BLACK)),
            DIM_FG => dim(self.index(FG)),
            _ => p.foreground,
        }
    }

    fn base(&self, color: Color) -> Rgb {
        match color {
            Color::Spec(c) => rgb(c),
            Color::Named(n) => self.index(n as usize),
            Color::Indexed(i) => self.index(usize::from(i)),
        }
    }

    /// Foreground: bold makes the 8 normal colours bright (xterm's default), dim takes
    /// about two thirds of the colour.
    pub(crate) fn fg(&self, color: Color, flags: Flags) -> Rgb {
        if flags.contains(Flags::DIM) {
            return dim(self.base(color));
        }
        if flags.contains(Flags::BOLD) {
            match color {
                Color::Named(n) if (n as usize) < 8 => return self.index(n as usize + 8),
                Color::Indexed(i) if i < 8 => return self.index(usize::from(i) + 8),
                _ => {}
            }
        }
        self.base(color)
    }

    pub(crate) fn bg(&self, color: Color) -> Rgb {
        self.base(color)
    }
}

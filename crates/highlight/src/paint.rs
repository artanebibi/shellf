//! Painting matches onto a terminal frame, with a per-row cache.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use shellf_core::{HighlightColor, HighlightStyle};
use shellf_term::{Frame, FrameLine, Rgb, Run, Underline};

use crate::matcher::Matcher;

/// Cached rows per highlighter before the cache starts over.
const CACHE_ROWS: usize = 4096;

/// A highlighted stretch of one row, in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColSpan {
    pub start: u16,
    /// Exclusive.
    pub end: u16,
    pub style: HighlightStyle,
}

/// Counts from the last [`Highlighter::apply`], for measuring (no text).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApplyStats {
    pub rows: usize,
    /// Rows that had to be matched (not in the cache).
    pub matched: usize,
}

/// One compiled matcher plus its row cache. Lives on the UI thread.
pub struct Highlighter {
    matcher: Matcher,
    cache: HashMap<u64, Vec<ColSpan>>,
}

fn one_char_per_cell(run: &Run) -> bool {
    run.text.chars().count() == usize::from(run.width)
}

/// The cache key of a row: its text and how the text sits on cells. Style changes inside
/// a row of plain characters do not change the key.
fn row_key(line: &FrameLine) -> u64 {
    let mut h = DefaultHasher::new();
    for run in &line.runs {
        h.write(run.text.as_bytes());
        if !one_char_per_cell(run) {
            h.write_u8(0xff);
            run.width.hash(&mut h);
        }
    }
    h.finish()
}

/// The row as text, and for each byte the cells it covers.
fn row_text(line: &FrameLine) -> (String, Vec<(u16, u16)>) {
    let mut text = String::new();
    let mut cells = Vec::new();
    for run in &line.runs {
        let end = run.start_col + run.width;
        if one_char_per_cell(run) {
            for (i, ch) in run.text.chars().enumerate() {
                let col = run.start_col + i as u16;
                cells.extend(std::iter::repeat_n((col, col + 1), ch.len_utf8()));
            }
        } else {
            cells.extend(std::iter::repeat_n((run.start_col, end), run.text.len()));
        }
        text.push_str(&run.text);
    }
    (text, cells)
}

fn colour(c: HighlightColor, ansi: &[Rgb; 16]) -> Rgb {
    match c {
        HighlightColor::Ansi(i) => ansi[usize::from(i & 15)],
        HighlightColor::Rgb(c) => Rgb {
            r: c.r,
            g: c.g,
            b: c.b,
        },
    }
}

struct Paint<'a> {
    default_fg: Rgb,
    default_bg: Rgb,
    ansi: &'a [Rgb; 16],
}

impl Paint<'_> {
    /// Applies `style` unless the program coloured this text and the rule leaves that alone.
    fn style(&self, run: &mut Run, style: &HighlightStyle) {
        let plain = run.fg == self.default_fg && run.bg == self.default_bg;
        if !plain && !style.over_program_colours {
            return;
        }
        if let Some(c) = style.fg {
            run.fg = colour(c, self.ansi);
        }
        if let Some(c) = style.bg {
            run.bg = colour(c, self.ansi);
        }
        run.bold |= style.bold;
        if style.underline {
            run.underline = Underline::Single;
        }
    }

    fn line(&self, line: &mut FrameLine, spans: &[ColSpan]) {
        if spans.is_empty() {
            return;
        }
        let mut out = Vec::with_capacity(line.runs.len() + spans.len() * 2);
        for mut run in std::mem::take(&mut line.runs) {
            let (s, e) = (run.start_col, run.start_col + run.width);
            let first = spans.partition_point(|x| x.end <= s);
            let touching = spans[first..].iter().take_while(|x| x.start < e);
            if !one_char_per_cell(&run) {
                if let Some(span) = touching.into_iter().next() {
                    self.style(&mut run, &span.style);
                }
                out.push(run);
                continue;
            }
            let mut col = s;
            let byte_at = |run: &Run, col: u16| {
                run.text
                    .char_indices()
                    .nth(usize::from(col - run.start_col))
                    .map_or(run.text.len(), |(i, _)| i)
            };
            for span in touching {
                let a = span.start.max(col);
                let b = span.end.min(e);
                if b <= a {
                    continue;
                }
                if a > col {
                    out.push(piece(&run, col, a, byte_at(&run, col), byte_at(&run, a)));
                }
                let mut p = piece(&run, a, b, byte_at(&run, a), byte_at(&run, b));
                self.style(&mut p, &span.style);
                out.push(p);
                col = b;
            }
            if col == s {
                out.push(run);
            } else if col < e {
                let from = byte_at(&run, col);
                out.push(piece(&run, col, e, from, run.text.len()));
            }
        }
        line.runs = out;
    }
}

fn piece(run: &Run, start: u16, end: u16, from: usize, to: usize) -> Run {
    Run {
        start_col: start,
        width: end - start,
        text: run.text[from..to].to_string(),
        ..run.clone()
    }
}

impl Highlighter {
    pub fn new(matcher: Matcher) -> Self {
        Self {
            matcher,
            cache: HashMap::new(),
        }
    }

    fn match_row(&mut self, line: &FrameLine) -> Vec<ColSpan> {
        let (text, cells) = row_text(line);
        self.matcher
            .find(&text)
            .into_iter()
            .map(|m| ColSpan {
                start: cells[m.start].0,
                end: cells[m.end - 1].1,
                style: m.style,
            })
            .collect()
    }

    /// Paints the visible rows of `frame`. Does nothing while a full-screen program uses
    /// the alternate screen (vim, htop, less...).
    pub fn apply(&mut self, frame: &mut Frame) -> ApplyStats {
        let mut stats = ApplyStats::default();
        if frame.alt_screen || self.matcher.is_empty() {
            return stats;
        }
        let paint = Paint {
            default_fg: frame.default_fg,
            default_bg: frame.default_bg,
            ansi: &frame.ansi,
        };
        for line in &mut frame.lines {
            stats.rows += 1;
            let key = row_key(line);
            if !self.cache.contains_key(&key) {
                stats.matched += 1;
                if self.cache.len() >= CACHE_ROWS {
                    self.cache.clear();
                }
                let spans = self.match_row(line);
                self.cache.insert(key, spans);
            }
            paint.line(line, &self.cache[&key]);
        }
        stats
    }

    /// Notices about rules switched off for being slow, once each.
    pub fn take_notices(&mut self) -> Vec<String> {
        self.matcher.take_notices()
    }
}

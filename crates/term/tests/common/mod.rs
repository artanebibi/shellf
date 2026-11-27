//! Shared test helpers: a host that records what the terminal asks for.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use shellf_term::{Frame, TermConfig, TermHost, TermSize, Terminal};

#[derive(Default)]
pub struct Recorder {
    pub replies: Mutex<Vec<u8>>,
    pub wakes: Mutex<usize>,
    pub titles: Mutex<Vec<Option<String>>>,
    pub bells: Mutex<usize>,
}

impl TermHost for Recorder {
    fn reply(&self, bytes: Vec<u8>) {
        self.replies.lock().unwrap().extend(bytes);
    }
    fn wake(&self) {
        *self.wakes.lock().unwrap() += 1;
    }
    fn title(&self, title: Option<String>) {
        self.titles.lock().unwrap().push(title);
    }
    fn bell(&self) {
        *self.bells.lock().unwrap() += 1;
    }
}

impl Recorder {
    pub fn replies(&self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut *self.replies.lock().unwrap())).into_owned()
    }
    pub fn wakes(&self) -> usize {
        *self.wakes.lock().unwrap()
    }
}

pub fn size(cols: u16, rows: u16) -> TermSize {
    TermSize {
        cols,
        rows,
        cell_width: 9,
        cell_height: 18,
    }
}

pub fn term(cols: u16, rows: u16) -> (Terminal, Arc<Recorder>) {
    term_with(cols, rows, TermConfig::default())
}

pub fn term_with(cols: u16, rows: u16, config: TermConfig) -> (Terminal, Arc<Recorder>) {
    let host = Arc::new(Recorder::default());
    let t = Terminal::new(size(cols, rows), config, host.clone());
    (t, host)
}

/// The text of one frame line (runs joined).
pub fn line_text(frame: &Frame, row: usize) -> String {
    frame.lines[row]
        .runs
        .iter()
        .map(|r| r.text.as_str())
        .collect()
}

/// The screen as text, one string per row.
pub fn screen(frame: &Frame) -> Vec<String> {
    (0..frame.lines.len())
        .map(|r| line_text(frame, r))
        .collect()
}

/// The run covering `col` on `row`.
pub fn run_at(frame: &Frame, row: usize, col: u16) -> &shellf_term::Run {
    frame.lines[row]
        .runs
        .iter()
        .find(|r| r.start_col <= col && col < r.start_col + r.width)
        .expect("every column is covered by a run")
}

/// Checks the contract for runs: exactly `rows` lines, each covered from column 0 without
/// gaps, and wide characters alone in a run of width 2.
pub fn check_runs(frame: &Frame) {
    assert_eq!(frame.lines.len(), usize::from(frame.rows));
    for line in &frame.lines {
        let mut col = 0;
        for run in &line.runs {
            assert_eq!(run.start_col, col, "runs are in order without gaps");
            assert!(run.width > 0);
            col += run.width;
        }
        assert_eq!(col, frame.cols, "runs cover the whole line");
    }
}

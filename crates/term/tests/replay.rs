//! Replays real program output recorded with `script` at 100x30, `TERM=xterm-256color`
//! (see `tests/data/README.md`), and checks the screen: M1 acceptance "vim, htop, tmux and
//! mc render correctly".

mod common;

use common::*;
use shellf_term::{Frame, Palette, Terminal};

fn replay(name: &str) -> (Terminal, Frame, std::sync::Arc<Recorder>) {
    let path = format!("{}/tests/data/{name}.bin", env!("CARGO_MANIFEST_DIR"));
    let bytes = std::fs::read(&path).expect("trace file");
    assert!(bytes.len() < 300 * 1024);
    let (t, host) = term(100, 30);
    // Feed in uneven pieces, as a network would deliver them.
    for piece in bytes.chunks(97) {
        t.feed(piece);
    }
    let f = t.frame(true);
    check_runs(&f);
    (t, f, host)
}

/// The character in one cell (the run text, counted in cells).
fn cell(f: &Frame, row: usize, col: u16) -> char {
    let run = run_at(f, row, col);
    let mut c = run.start_col;
    for ch in run.text.chars() {
        if c == col {
            return ch;
        }
        if unicode_combining(ch) {
            continue;
        }
        c += 1;
    }
    panic!("no character at {row},{col}");
}

fn unicode_combining(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

fn row(f: &Frame, r: usize) -> String {
    line_text(f, r)
}

#[test]
fn vim_start_screen() {
    // vim -u NONE -N sample.txt
    let (t, f, host) = replay("vim");
    assert!(f.alt_screen, "vim uses the alternate screen (1049)");
    assert!(t.modes().alt_screen && t.modes().bracketed_paste && t.modes().focus_reporting);
    assert_eq!(row(&f, 0).trim_end(), "Hello from shellf.");
    assert_eq!(
        row(&f, 1).trim_end(),
        "This is a short file for the vim replay test."
    );
    // The wide characters: one run each, two cells wide, at columns 6, 8 and 10.
    for (col, ch) in [(6, "日"), (8, "本"), (10, "語")] {
        let run = run_at(&f, 2, col);
        assert_eq!((run.start_col, run.width, run.text.as_str()), (col, 2, ch));
    }
    assert_eq!(cell(&f, 2, 13), 'o');
    // Empty lines are "~" in vim's NonText colour (SGR 94 = bright blue).
    for r in 3..29 {
        assert_eq!(row(&f, r).trim_end(), "~", "row {r}");
    }
    assert_eq!(run_at(&f, 3, 0).fg, Palette::campbell().ansi[12]);
    assert_eq!(row(&f, 29).trim_end(), "\"sample.txt\" 3L, 84B");
    let c = f.cursor.expect("cursor shown");
    assert_eq!((c.col, c.row), (0, 0));
    // vim asked for the cursor position, the secondary DA and the colours (OSC 10/11).
    let replies = host.replies();
    assert!(replies.contains("\x1b[>0;"), "{replies:?}");
    assert!(
        replies.contains("\x1b]10;rgb:cccc/cccc/cccc"),
        "{replies:?}"
    );
    assert!(
        replies.contains("\x1b]11;rgb:0c0c/0c0c/0c0c"),
        "{replies:?}"
    );
    assert!(replies.contains('R'), "cursor position report");
}

#[test]
fn htop_start_screen() {
    // htop -u nobody (meters and headers, no process rows)
    let (t, f, _) = replay("htop");
    assert!(f.alt_screen);
    let modes = t.modes();
    assert_eq!(modes.mouse, shellf_term::input::MouseReporting::Click);
    assert_eq!(modes.mouse_encoding, shellf_term::input::MouseEncoding::Sgr);
    assert!(modes.app_cursor);
    // The meters header.
    assert!(row(&f, 1).starts_with("    0["), "{:?}", row(&f, 1));
    assert!(row(&f, 1).contains("Tasks: "));
    assert!(row(&f, 2).contains("Load average: "));
    assert!(row(&f, 3).contains("Uptime: "));
    assert!(row(&f, 5).starts_with("  Mem["));
    assert!(row(&f, 6).starts_with("  Swp["));
    // CPU meter brackets line up in the same column.
    assert_eq!(cell(&f, 1, 5), '[');
    assert_eq!(cell(&f, 1, 48), ']');
    assert_eq!(cell(&f, 4, 48), ']');
    // The column header, with the sort arrow (U+25BD) as one cell.
    let header = row(&f, 9);
    assert!(
        header.starts_with("  PID USER       PRI  NI  VIRT"),
        "{header:?}"
    );
    assert_eq!(cell(&f, 9, 50), '▽');
    assert_eq!(cell(&f, 9, 51), 'M');
    // Header in black on green (SGR 30;42), the function key bar on cyan (46).
    let pal = Palette::campbell();
    let h = run_at(&f, 9, 2);
    assert_eq!((h.fg, h.bg), (pal.ansi[0], pal.ansi[2]));
    assert!(row(&f, 29).starts_with("F1Help  F2Setup F3Search"));
    assert_eq!(run_at(&f, 29, 2).bg, pal.ansi[6]);
    assert_eq!(f.cursor, None, "htop hides the cursor");
}

#[test]
fn tmux_start_screen() {
    // tmux new-session with a fixed status bar ([replay] ... shellf-test)
    let (_, f, host) = replay("tmux");
    assert!(f.alt_screen);
    assert_eq!(row(&f, 0).trim_end(), "hello from tmux");
    let status = row(&f, 29);
    assert!(status.starts_with("[replay] 0:bash*"), "{status:?}");
    assert!(status.ends_with("shellf-test"), "{status:?}");
    // The status bar is black on green across the whole line.
    let pal = Palette::campbell();
    for col in [0, 50, 99] {
        let run = run_at(&f, 29, col);
        assert_eq!((run.fg, run.bg), (pal.ansi[0], pal.ansi[2]), "col {col}");
    }
    let c = f.cursor.expect("cursor shown");
    assert_eq!((c.col, c.row), (0, 1));
    // tmux asked for DA1, DA2 and the colours.
    let replies = host.replies();
    assert!(replies.contains("\x1b[?6c"), "{replies:?}");
    assert!(
        replies.contains("\x1b]11;rgb:0c0c/0c0c/0c0c\x1b\\"),
        "{replies:?}"
    );
}

#[test]
fn mc_start_screen() {
    // mc -u in a directory with two folders and two files
    let (t, f, _) = replay("mc");
    assert!(f.alt_screen);
    assert_eq!(
        t.modes().mouse_encoding,
        shellf_term::input::MouseEncoding::Sgr
    );
    assert!(row(&f, 0).starts_with("  Left     File     Command     Options     Right"));
    // Two panels drawn with box-drawing characters, corners in the right columns.
    for (col, ch) in [(0, '┌'), (49, '┐'), (50, '┌'), (99, '┐')] {
        assert_eq!(cell(&f, 1, col), ch, "top border col {col}");
    }
    for (col, ch) in [(0, '└'), (49, '┘'), (50, '└'), (99, '┘')] {
        assert_eq!(cell(&f, 26, col), ch, "bottom border col {col}");
    }
    assert_eq!(cell(&f, 24, 0), '├');
    assert_eq!(cell(&f, 24, 49), '┤');
    for r in 2..24 {
        for col in [0, 28, 36, 49, 50, 78, 86, 99] {
            assert_eq!(cell(&f, r, col), '│', "row {r} col {col}");
        }
    }
    assert!(row(&f, 1).contains("/srv"));
    assert!(row(&f, 2).contains("Name"));
    assert!(row(&f, 4).starts_with("│/docs"));
    assert!(row(&f, 7).starts_with("│ sample.txt"));
    // Panels are on blue (SGR 44); the selected line is black on cyan.
    let pal = Palette::campbell();
    assert_eq!(run_at(&f, 10, 5).bg, pal.ansi[4]);
    assert_eq!(run_at(&f, 3, 1).bg, pal.ansi[6]);
    assert!(row(&f, 29).starts_with(" 1Help     2Menu"));
}

#[test]
fn every_trace_survives_any_split_and_resize() {
    for name in ["vim", "htop", "tmux", "mc"] {
        let path = format!("{}/tests/data/{name}.bin", env!("CARGO_MANIFEST_DIR"));
        let bytes = std::fs::read(path).unwrap();
        for piece in [1, 7, 4096] {
            let (t, _) = term(100, 30);
            for chunk in bytes.chunks(piece) {
                t.feed(chunk);
            }
            check_runs(&t.frame(true));
            t.resize(size(37, 11));
            check_runs(&t.frame(false));
            t.resize(size(100, 30));
            check_runs(&t.frame(true));
        }
    }
}

#[test]
#[ignore = "prints the replayed screens"]
fn dump() {
    for name in ["vim", "htop", "tmux", "mc"] {
        let (_, f, _) = replay(name);
        println!("== {name} alt={} cursor={:?}", f.alt_screen, f.cursor);
        for (i, l) in screen(&f).iter().enumerate() {
            println!("{i:2}|{l}|");
        }
    }
}

//! Behaviour of `Terminal`: frames, colours, cursor, scrollback, selection, search, URLs,
//! events and wake coalescing.

mod common;

use common::*;
use shellf_term::{
    CursorShape, GridPoint, Palette, Rgb, SearchDirection, SelectionKind, TermConfig, Underline,
};

fn p(col: u16, row: u16) -> GridPoint {
    GridPoint { col, row }
}

const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}

#[test]
fn frame_has_rows_lines_covering_each_line() {
    let (t, _) = term(20, 5);
    t.feed(b"hello\r\n\x1b[31mred\x1b[0m plain");
    let f = t.frame(true);
    check_runs(&f);
    assert_eq!((f.cols, f.rows), (20, 5));
    assert_eq!(line_text(&f, 0), format!("{:20}", "hello"));
    assert_eq!(line_text(&f, 1), format!("{:20}", "red plain"));
    // Equal cells are merged: "red" is one run, " plain..." another.
    assert_eq!(f.lines[1].runs[0].text, "red");
    assert_eq!(f.lines[0].runs.len(), 1);
}

#[test]
fn wide_characters_get_their_own_run() {
    let (t, _) = term(10, 2);
    t.feed("a日本b".as_bytes());
    let f = t.frame(true);
    check_runs(&f);
    let runs = &f.lines[0].runs;
    assert_eq!(runs[0].text, "a");
    assert_eq!(
        (runs[1].start_col, runs[1].width, runs[1].text.as_str()),
        (1, 2, "日")
    );
    assert_eq!(
        (runs[2].start_col, runs[2].width, runs[2].text.as_str()),
        (3, 2, "本")
    );
    assert_eq!(runs[3].start_col, 5);
    assert!(runs[3].text.starts_with('b'));
}

#[test]
fn combining_characters_are_kept() {
    let (t, _) = term(10, 1);
    t.feed("e\u{301}x".as_bytes());
    let f = t.frame(true);
    assert!(line_text(&f, 0).starts_with("e\u{301}x"));
    assert_eq!(run_at(&f, 0, 0).width, 10);
}

#[test]
fn colours_named_indexed_truecolour_and_defaults() {
    let (t, _) = term(10, 1);
    let pal = Palette::campbell();
    t.feed(b"\x1b[31mA\x1b[38;5;196mB\x1b[38;2;1;2;3mC\x1b[48;5;232mD\x1b[0;94mE\x1b[0mF");
    let f = t.frame(true);
    assert_eq!(run_at(&f, 0, 0).fg, pal.ansi[1]);
    assert_eq!(run_at(&f, 0, 1).fg, rgb(255, 0, 0));
    assert_eq!(run_at(&f, 0, 2).fg, rgb(1, 2, 3));
    assert_eq!(run_at(&f, 0, 3).bg, rgb(8, 8, 8));
    assert_eq!(run_at(&f, 0, 4).fg, pal.ansi[12]);
    assert_eq!(run_at(&f, 0, 5).fg, pal.foreground);
    assert_eq!(run_at(&f, 0, 5).bg, pal.background);
    assert_eq!(
        (f.default_fg, f.default_bg),
        (pal.foreground, pal.background)
    );
}

#[test]
fn bold_makes_normal_colours_bright_like_xterm() {
    let (t, _) = term(10, 1);
    let pal = Palette::campbell();
    t.feed(b"\x1b[1;31mA\x1b[0;1;38;5;2mB\x1b[0;1;38;5;9mC\x1b[0;1;38;2;9;9;9mD\x1b[0;1mE");
    let f = t.frame(true);
    assert_eq!(run_at(&f, 0, 0).fg, pal.ansi[9]);
    assert!(run_at(&f, 0, 0).bold);
    assert_eq!(run_at(&f, 0, 1).fg, pal.ansi[10]);
    assert_eq!(run_at(&f, 0, 2).fg, pal.ansi[9]);
    assert_eq!(run_at(&f, 0, 3).fg, rgb(9, 9, 9));
    assert_eq!(run_at(&f, 0, 4).fg, pal.foreground);
}

#[test]
fn dim_inverse_and_hidden() {
    let (t, _) = term(10, 1);
    let pal = Palette::campbell();
    t.feed(b"\x1b[2;38;2;150;90;30mA\x1b[0;7;31mB\x1b[0;8;32;44mC\x1b[0;7mD");
    let f = t.frame(true);
    assert_eq!(run_at(&f, 0, 0).fg, rgb(100, 60, 20));
    let b = run_at(&f, 0, 1);
    assert_eq!((b.fg, b.bg), (pal.background, pal.ansi[1]));
    let c = run_at(&f, 0, 2);
    assert_eq!((c.fg, c.bg), (pal.ansi[4], pal.ansi[4]));
    let d = run_at(&f, 0, 3);
    assert_eq!((d.fg, d.bg), (pal.background, pal.foreground));
}

#[test]
fn underline_variants_italic_and_strikethrough() {
    let (t, _) = term(10, 1);
    t.feed(b"\x1b[4mA\x1b[0;4:2mB\x1b[0;4:3mC\x1b[0;4:4mD\x1b[0;4:5mE\x1b[0;9mF\x1b[0;3mG\x1b[0mH");
    let f = t.frame(true);
    let u: Vec<Underline> = (0..8).map(|c| run_at(&f, 0, c).underline).collect();
    assert_eq!(
        u,
        [
            Underline::Single,
            Underline::Double,
            Underline::Curly,
            Underline::Dotted,
            Underline::Dashed,
            Underline::None,
            Underline::None,
            Underline::None
        ]
    );
    assert!(run_at(&f, 0, 5).strikethrough);
    assert!(run_at(&f, 0, 6).italic);
    assert!(!run_at(&f, 0, 7).italic);
}

#[test]
fn colours_set_by_the_program_are_used() {
    // OSC 4 sets palette entry 1; OSC 11 the background.
    let (t, _) = term(10, 1);
    t.feed(b"\x1b]4;1;rgb:12/34/56\x07\x1b]11;rgb:01/02/03\x07\x1b[31mX");
    let f = t.frame(true);
    assert_eq!(run_at(&f, 0, 0).fg, rgb(0x12, 0x34, 0x56));
    assert_eq!(f.default_bg, rgb(1, 2, 3));
}

#[test]
fn cursor_position_shape_focus_and_hiding() {
    let (t, _) = term(10, 3);
    t.feed(b"abc\r\nde");
    let c = t.frame(true).cursor.unwrap();
    assert_eq!((c.col, c.row, c.shape), (2, 1, CursorShape::Block));
    assert_eq!(c.color, Palette::campbell().cursor);
    assert!(!c.wide);
    assert_eq!(
        t.frame(false).cursor.unwrap().shape,
        CursorShape::HollowBlock
    );
    // DECSCUSR 6: steady bar; 4: steady underline.
    t.feed(b"\x1b[6 q");
    assert_eq!(t.frame(true).cursor.unwrap().shape, CursorShape::Beam);
    t.feed(b"\x1b[4 q");
    assert_eq!(t.frame(true).cursor.unwrap().shape, CursorShape::Underline);
    // DECTCEM off.
    t.feed(b"\x1b[?25l");
    assert_eq!(t.frame(true).cursor, None);
    t.feed(b"\x1b[?25h");
    assert!(t.frame(true).cursor.is_some());
}

#[test]
fn cursor_on_a_wide_character_is_wide() {
    let (t, _) = term(10, 2);
    t.feed("日\x1b[2D".as_bytes());
    let c = t.frame(true).cursor.unwrap();
    assert_eq!((c.col, c.row), (0, 0));
    assert!(c.wide);
}

#[test]
fn scrollback_scrolling_and_cursor_off_screen() {
    let (t, _) = term(10, 5);
    for i in 0..30 {
        t.feed(format!("line{i}\r\n").as_bytes());
    }
    let f = t.frame(true);
    assert_eq!(f.history_size, 26);
    assert_eq!(f.display_offset, 0);
    assert_eq!(line_text(&f, 0).trim_end(), "line26");

    t.scroll_lines(3);
    let f = t.frame(true);
    assert_eq!(f.display_offset, 3);
    assert_eq!(line_text(&f, 0).trim_end(), "line23");
    // The cursor sits on the last line, now below the view.
    assert_eq!(f.cursor, None);

    t.scroll_page(true);
    assert_eq!(t.frame(true).display_offset, 8);
    t.scroll_page(false);
    assert_eq!(t.frame(true).display_offset, 3);
    t.scroll_lines(1000);
    assert_eq!(t.frame(true).display_offset, 26);
    t.scroll_lines(-1);
    assert_eq!(t.frame(true).display_offset, 25);
    t.scroll_to_bottom();
    assert_eq!(t.frame(true).display_offset, 0);
    assert!(t.frame(true).cursor.is_some());
}

#[test]
fn alternate_screen_is_reported() {
    let (t, _) = term(10, 3);
    t.feed(b"shell");
    t.feed(b"\x1b[?1049h\x1b[Hfull");
    let f = t.frame(true);
    assert!(f.alt_screen);
    assert!(t.modes().alt_screen);
    assert!(line_text(&f, 0).starts_with("full"));
    t.feed(b"\x1b[?1049l");
    let f = t.frame(true);
    assert!(!f.alt_screen);
    assert!(line_text(&f, 0).starts_with("shell"));
}

#[test]
fn simple_selection_both_directions() {
    let (t, _) = term(20, 2);
    t.feed(b"hello world");
    t.start_selection(p(0, 0), SelectionKind::Simple);
    assert_eq!(t.selected_text(), None, "a click alone selects nothing");
    t.extend_selection(p(0, 0));
    assert_eq!(
        t.selected_text(),
        None,
        "nor a drag that stays in the first cell"
    );
    t.extend_selection(p(4, 0));
    assert_eq!(t.selected_text().as_deref(), Some("hello"));
    t.start_selection(p(10, 0), SelectionKind::Simple);
    t.extend_selection(p(6, 0));
    assert_eq!(t.selected_text().as_deref(), Some("world"));
    t.clear_selection();
    assert_eq!(t.selected_text(), None);
}

#[test]
fn word_line_and_block_selection() {
    let (t, _) = term(20, 3);
    t.feed(b"hello world\r\nabcd efgh\r\nijkl mnop");
    t.start_selection(p(7, 0), SelectionKind::Word);
    assert_eq!(t.selected_text().as_deref(), Some("world"));
    t.start_selection(p(2, 1), SelectionKind::Line);
    assert_eq!(t.selected_text().as_deref(), Some("abcd efgh\n"));
    t.start_selection(p(1, 1), SelectionKind::Block);
    t.extend_selection(p(2, 2));
    assert_eq!(t.selected_text().as_deref(), Some("bc\njk"));
    // Block dragged up and left.
    t.start_selection(p(2, 2), SelectionKind::Block);
    t.extend_selection(p(1, 1));
    assert_eq!(t.selected_text().as_deref(), Some("bc\njk"));
}

#[test]
fn selection_is_painted_and_uses_visible_coordinates() {
    let (t, _) = term(10, 3);
    for i in 0..10 {
        t.feed(format!("row{i}\r\n").as_bytes());
    }
    t.scroll_lines(2);
    let f = t.frame(true);
    assert_eq!(line_text(&f, 0).trim_end(), "row6");
    t.start_selection(p(0, 0), SelectionKind::Simple);
    t.extend_selection(p(3, 0));
    assert_eq!(t.selected_text().as_deref(), Some("row6"));
    let f = t.frame(true);
    let pal = Palette::campbell();
    assert_eq!(run_at(&f, 0, 0).bg, pal.selection_background);
    assert_eq!(run_at(&f, 0, 5).bg, pal.background);
}

#[test]
fn resize_to_a_new_width_ends_the_selection() {
    let (t, _) = term(20, 3);
    t.feed(b"hello world");
    t.start_selection(p(0, 0), SelectionKind::Simple);
    t.extend_selection(p(4, 0));
    t.resize(size(15, 3));
    assert_eq!(t.selected_text(), None);
    t.extend_selection(p(8, 0));
    assert_eq!(t.selected_text(), None, "the old drag does not continue");
}

#[test]
fn selection_follows_output_while_dragging() {
    let (t, _) = term(10, 3);
    t.feed(b"aaaa\r\nbbbb\r\ncccc");
    t.start_selection(p(0, 1), SelectionKind::Simple);
    t.extend_selection(p(3, 1));
    assert_eq!(t.selected_text().as_deref(), Some("bbbb"));
    t.feed(b"\r\ndddd");
    // "bbbb" moved up one row; the drag continues from it.
    t.extend_selection(p(1, 1));
    assert_eq!(t.selected_text().as_deref(), Some("bbbb\ncc"));
}

#[test]
fn search_finds_highlights_and_scrolls() {
    let (t, _) = term(20, 4);
    t.feed(b"needle one\r\n");
    for i in 0..20 {
        t.feed(format!("filler {i}\r\n").as_bytes());
    }
    t.feed(b"needle two\r\nend");
    let pal = Palette::campbell();

    assert_eq!(t.search("needle", SearchDirection::Backward), Ok(true));
    let f = t.frame(true);
    let row = (0..4)
        .find(|&r| line_text(&f, r).starts_with("needle two"))
        .unwrap();
    assert_eq!(run_at(&f, row, 0).bg, pal.search_match_background);
    assert_eq!(run_at(&f, row, 7).bg, pal.background);

    assert_eq!(t.search("needle", SearchDirection::Backward), Ok(true));
    let f = t.frame(true);
    assert!(f.display_offset > 0, "scrolled back to the older match");
    let row = (0..4)
        .find(|&r| line_text(&f, r).starts_with("needle one"))
        .unwrap();
    assert_eq!(run_at(&f, row, 0).bg, pal.search_match_background);

    assert_eq!(t.search("needle", SearchDirection::Forward), Ok(true));
    let f = t.frame(true);
    assert!((0..4).any(|r| line_text(&f, r).starts_with("needle two")));

    assert_eq!(t.search("absent", SearchDirection::Forward), Ok(false));
    t.search("needle", SearchDirection::Backward).unwrap();
    t.clear_search();
    let f = t.frame(true);
    assert!(
        f.lines
            .iter()
            .flat_map(|l| &l.runs)
            .all(|r| r.bg != pal.search_match_background)
    );
}

#[test]
fn invalid_search_pattern_gives_plain_words() {
    let (t, _) = term(20, 2);
    let err = t.search("(abc", SearchDirection::Forward).unwrap_err();
    assert!(
        err.to_string().contains("not a valid search pattern"),
        "{err}"
    );
    assert_eq!(t.search("", SearchDirection::Forward), Ok(false));
}

#[test]
fn url_under_the_mouse_also_across_wrapped_lines() {
    let (t, _) = term(20, 4);
    t.feed(b"go https://example.com/a/long/path. ok");
    // Row 0: "go https://example.c", row 1: "om/a/long/path. ok".
    let url = Some("https://example.com/a/long/path".to_owned());
    assert_eq!(t.url_at(p(5, 0)), url);
    assert_eq!(t.url_at(p(4, 1)), url);
    assert_eq!(t.url_at(p(0, 0)), None);
    assert_eq!(t.url_at(p(17, 1)), None);
}

#[test]
fn osc8_hyperlinks_are_urls() {
    let (t, _) = term(20, 2);
    t.feed(b"\x1b]8;;https://example.org/x\x1b\\link\x1b]8;;\x1b\\ text");
    assert_eq!(t.url_at(p(1, 0)).as_deref(), Some("https://example.org/x"));
    assert_eq!(t.url_at(p(7, 0)), None);
}

#[test]
fn replies_to_status_colour_and_size_queries() {
    let (t, host) = term(80, 24);
    // DSR 6: cursor position report.
    t.feed(b"ab\x1b[6n");
    assert_eq!(host.replies(), "\x1b[1;3R");
    // DA1.
    t.feed(b"\x1b[c");
    assert_eq!(host.replies(), "\x1b[?6c");
    // OSC 11 and OSC 4 colour queries answer from the palette.
    t.feed(b"\x1b]11;?\x07\x1b]4;1;?\x1b\\");
    assert_eq!(
        host.replies(),
        "\x1b]11;rgb:0c0c/0c0c/0c0c\x07\x1b]4;1;rgb:c5c5/0f0f/1f1f\x1b\\"
    );
    // XTWINOPS 14: text area in pixels (24 * 18 by 80 * 9); 18: in cells.
    t.feed(b"\x1b[14t\x1b[18t");
    assert_eq!(host.replies(), "\x1b[4;432;720t\x1b[8;24;80t");
}

#[test]
fn pixel_size_report_never_overflows() {
    let (t, host) = term(1000, 600);
    t.resize(shellf_term::TermSize {
        cols: 1000,
        rows: 600,
        cell_width: 200,
        cell_height: 400,
    });
    t.feed(b"\x1b[14t");
    assert!(host.replies().starts_with("\x1b[4;"));
}

#[test]
fn title_and_bell_events() {
    let (t, host) = term(10, 2);
    t.feed(b"\x1b]0;my title\x07");
    t.feed(b"\x1b]2;second\x1b\\");
    t.feed(b"\x07\x07\x07");
    assert_eq!(
        *host.titles.lock().unwrap(),
        [Some("my title".to_owned()), Some("second".to_owned())]
    );
    assert_eq!(
        *host.bells.lock().unwrap(),
        1,
        "bells in one chunk ring once"
    );
    // Pop of an empty title stack does nothing; a reset gives None via XTWINOPS 23 after 22.
    t.feed(b"\x1b[22t\x1b]2;tmp\x07\x1b[23t");
    assert_eq!(
        host.titles.lock().unwrap().last().cloned(),
        Some(Some("second".into()))
    );
}

#[test]
fn title_reset_is_reported_as_none() {
    let (t, host) = term(10, 2);
    // XTWINOPS 22 pushes the (unset) title, OSC 2 sets one, XTWINOPS 23 pops back to unset.
    t.feed(b"\x1b[22t\x1b]2;tmp\x07");
    t.feed(b"\x1b[23t");
    assert_eq!(*host.titles.lock().unwrap(), [Some("tmp".to_owned()), None]);
    // Within one chunk only the last title is reported.
    t.feed(b"\x1b]2;a\x07\x1b]2;b\x07");
    assert_eq!(
        host.titles.lock().unwrap().last().cloned(),
        Some(Some("b".to_owned()))
    );
    assert_eq!(host.titles.lock().unwrap().len(), 3);
}

#[test]
fn osc52_clipboard_is_ignored() {
    let (t, host) = term(10, 2);
    // Store "hi" and query the clipboard.
    t.feed(b"\x1b]52;c;aGk=\x07\x1b]52;c;?\x07");
    assert_eq!(host.replies(), "");
    assert!(line_text(&t.frame(true), 0).trim().is_empty());
}

#[test]
fn many_feeds_give_one_wake_until_frame() {
    let (t, host) = term(20, 5);
    assert_eq!(host.wakes(), 0);
    for _ in 0..1000 {
        t.feed(b"x");
    }
    assert_eq!(host.wakes(), 1);
    t.feed(&[]);
    assert_eq!(host.wakes(), 1);
    let _ = t.frame(true);
    t.feed(b"y");
    t.feed(b"z");
    assert_eq!(host.wakes(), 2);
}

#[test]
fn modes_follow_the_program() {
    let (t, _) = term(10, 2);
    let m = t.modes();
    assert!(!m.app_cursor && !m.bracketed_paste && m.alternate_scroll);
    assert_eq!(m.mouse, shellf_term::input::MouseReporting::Off);
    t.feed(b"\x1b[?1h\x1b=\x1b[?2004h\x1b[?1000h\x1b[?1006h\x1b[?1004h");
    let m = t.modes();
    assert!(m.app_cursor && m.app_keypad && m.bracketed_paste && m.focus_reporting);
    assert_eq!(m.mouse, shellf_term::input::MouseReporting::Click);
    assert_eq!(m.mouse_encoding, shellf_term::input::MouseEncoding::Sgr);
    t.feed(b"\x1b[?1002h");
    assert_eq!(t.modes().mouse, shellf_term::input::MouseReporting::Drag);
    t.feed(b"\x1b[?1003h\x1b[?1005h");
    assert_eq!(t.modes().mouse, shellf_term::input::MouseReporting::Motion);
    t.feed(b"\x1b[?1006l");
    assert_eq!(
        t.modes().mouse_encoding,
        shellf_term::input::MouseEncoding::Utf8
    );
    t.feed(b"\x1b[?1003l\x1b[?1007l");
    assert_eq!(t.modes().mouse, shellf_term::input::MouseReporting::Off);
    assert!(!t.modes().alternate_scroll);
}

#[test]
fn resize_keeps_text_and_reports_size() {
    let (t, _) = term(20, 5);
    t.feed(b"hello there");
    t.resize(size(8, 5));
    assert_eq!(t.size(), size(8, 5));
    let f = t.frame(true);
    check_runs(&f);
    // Reflow keeps the cursor line in view and moves the first half into history.
    assert_eq!(line_text(&f, 0).trim_end(), "ere");
    t.scroll_lines(1);
    let f = t.frame(true);
    assert_eq!(line_text(&f, 0), "hello th");
    assert_eq!(line_text(&f, 1).trim_end(), "ere");
    t.resize(size(0, 0));
    let f = t.frame(true);
    assert_eq!((f.cols, f.rows), (2, 1));
}

#[test]
fn set_config_changes_palette_and_keeps_screen() {
    let (t, _) = term(10, 2);
    t.feed(b"\x1b[31mX");
    let mut config = TermConfig::default();
    config.palette.ansi[1] = rgb(1, 1, 1);
    config.scrollback_lines = 5;
    t.set_config(config);
    let f = t.frame(true);
    assert_eq!(run_at(&f, 0, 0).text, "X");
    assert_eq!(run_at(&f, 0, 0).fg, rgb(1, 1, 1));
    for i in 0..50 {
        t.feed(format!("{i}\r\n").as_bytes());
    }
    assert_eq!(t.frame(true).history_size, 5);
}

#[test]
fn configured_cursor_shape_is_the_default_until_a_program_changes_it() {
    let config = TermConfig {
        cursor_shape: CursorShape::Beam,
        ..TermConfig::default()
    };
    let (t, _) = term_with(10, 2, config.clone());
    assert_eq!(
        t.frame(true).cursor.map(|c| c.shape),
        Some(CursorShape::Beam)
    );
    t.set_config(TermConfig {
        cursor_shape: CursorShape::Underline,
        ..config
    });
    assert_eq!(
        t.frame(true).cursor.map(|c| c.shape),
        Some(CursorShape::Underline)
    );
    // DECSCUSR 2: steady block, chosen by the program.
    t.feed(b"\x1b[2 q");
    assert_eq!(
        t.frame(true).cursor.map(|c| c.shape),
        Some(CursorShape::Block)
    );
}

#[test]
fn synchronized_updates_hold_output_until_the_end() {
    let (t, _) = term(10, 2);
    t.feed(b"\x1b[?2026hhidden");
    assert!(t.sync_deadline().is_some());
    assert!(line_text(&t.frame(true), 0).trim().is_empty());
    t.feed(b"\x1b[?2026l");
    assert!(line_text(&t.frame(true), 0).starts_with("hidden"));
    assert_eq!(t.sync_deadline(), None);
}

#[test]
fn feeding_and_drawing_from_two_threads() {
    let (t, _) = term(80, 24);
    let feeder = {
        let t = t.clone();
        std::thread::spawn(move || {
            for i in 0..2000 {
                t.feed(format!("\x1b[3{}mline {i}\r\n", i % 8).as_bytes());
            }
        })
    };
    for _ in 0..200 {
        check_runs(&t.frame(true));
    }
    feeder.join().unwrap();
    assert!(line_text(&t.frame(true), 22).starts_with("line 1999"));
}

#[test]
fn debug_output_is_redacted() {
    let (t, _) = term(10, 2);
    t.feed(b"secret");
    assert_eq!(format!("{t:?}"), "Terminal([redacted])");
}

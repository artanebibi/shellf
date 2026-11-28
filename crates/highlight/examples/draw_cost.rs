//! Measures highlighting cost per frame with every built-in set on.
//! Run: `cargo run --release -p shellf-highlight --example draw_cost`

use std::time::Instant;

use shellf_core::HighlightSet;
use shellf_highlight::{Highlighter, builtin_sets, compile};
use shellf_term::{Frame, FrameLine, Rgb, Run, Underline};

const SAMPLES: &[&str] = &[
    "2026-11-28T10:20:30.123Z INFO  web-01 nginx[1234]: 192.168.1.10 - - \"GET /api/v1/items HTTP/1.1\" 200 512 12ms",
    "Nov 28 10:20:31 db-02 kernel: [ 1234.5678] eth0: link up, 1000 Mbps, MAC 00:1a:2b:3c:4d:5e",
    "Nov 28 10:20:32 app sshd[999]: error: connect to fe80::1ff:fe23:4567:890a port 22 failed: Connection refused",
    "   Active: active (running) since Sat 2026-11-28 10:00:00 UTC; 20min ago  Main PID: 4242 (nginx)",
    "WARN deprecated option --foo used in /etc/app/config.yaml, see https://example.com/docs/upgrade",
    "a1b2c3d4e5 Fix the thing (3c1e9a52-7d41-4b6e-9f0a-2a8e6c1d5b77) took 3.4s",
    "drwxr-xr-x  2 deploy deploy  4096 Nov 28 10:20 releases                                           ",
    "plain text line with nothing special in it at all, just words and more words to fill the row up",
];

fn line(text: &str, n: usize) -> FrameLine {
    let text = format!("{text} #{n}");
    let fg = Rgb {
        r: 200,
        g: 200,
        b: 200,
    };
    FrameLine {
        runs: vec![Run {
            start_col: 0,
            width: text.chars().count() as u16,
            text,
            fg,
            bg: Rgb { r: 0, g: 0, b: 0 },
            bold: false,
            italic: false,
            underline: Underline::None,
            strikethrough: false,
        }],
    }
}

fn frame(rows: usize, offset: usize) -> Frame {
    Frame {
        cols: 200,
        rows: rows as u16,
        lines: (0..rows)
            .map(|i| line(SAMPLES[(i + offset) % SAMPLES.len()], i + offset))
            .collect(),
        cursor: None,
        display_offset: 0,
        history_size: 0,
        default_fg: Rgb {
            r: 200,
            g: 200,
            b: 200,
        },
        default_bg: Rgb { r: 0, g: 0, b: 0 },
        alt_screen: false,
        ansi: [Rgb { r: 1, g: 2, b: 3 }; 16],
    }
}

fn main() {
    let sets = builtin_sets();
    let all: Vec<&HighlightSet> = sets.iter().collect();
    let t = Instant::now();
    let (matcher, problems) = compile(&all, |_| true);
    println!(
        "compile all {} sets: {:?} ({} problems)",
        all.len(),
        t.elapsed(),
        problems.len()
    );
    let mut h = Highlighter::new(matcher);
    let rows = 60;
    let frames = 600;
    // Every frame has new rows (output scrolling as fast as it can): no cache hits.
    let mut worst = 0.0f64;
    let t = Instant::now();
    for i in 0..frames {
        let mut f = frame(rows, i * rows);
        let s = Instant::now();
        h.apply(&mut f);
        worst = worst.max(s.elapsed().as_secs_f64());
    }
    let per = t.elapsed().as_secs_f64() / frames as f64;
    println!(
        "{rows} new rows per frame: {:.3} ms per frame on average (frame building included), worst {:.3} ms",
        per * 1e3,
        worst * 1e3
    );
    // The same screen again (cursor blink, typing on one row): all cache hits.
    let base = frame(rows, 0);
    h.apply(&mut base.clone());
    let t = Instant::now();
    for _ in 0..frames {
        let mut f = base.clone();
        h.apply(&mut f);
    }
    println!(
        "{rows} cached rows per frame: {:.3} ms per frame",
        t.elapsed().as_secs_f64() / frames as f64 * 1e3
    );
}

//! Parser throughput (spec "Performance targets": at least 100 MB/s parsed).
//!
//! The full measurement is ignored by default; run it in release mode:
//! `cargo test --release -p shellf-term --test throughput -- --ignored --nocapture`.

mod common;

use std::time::{Duration, Instant};

use common::*;

/// About 1 MiB of typical output: plain text, 16-colour, 256-colour and truecolour
/// sequences, bold and underline, some wide characters and line ends.
fn sample() -> Vec<u8> {
    let mut out = Vec::new();
    let mut i: u32 = 0;
    while out.len() < 1 << 20 {
        let line = match i % 6 {
            0 => format!("plain text line {i} with some words in it, like a build log\r\n"),
            1 => format!(
                "\x1b[3{}mcolour {i}\x1b[0m and \x1b[1;4mbold underline\x1b[0m text\r\n",
                i % 8
            ),
            2 => format!(
                "\x1b[38;5;{}m256 colours\x1b[48;5;{}m on a background\x1b[0m {i}\r\n",
                i % 256,
                (i + 100) % 256
            ),
            3 => format!(
                "\x1b[38;2;{};{};{}mtruecolour {i}\x1b[0m drwxr-xr-x 2 user user 4096 file.txt\r\n",
                i % 256,
                (i * 7) % 256,
                (i * 13) % 256
            ),
            4 => format!("wide 日本語の文字 and ünïcödé {i}\r\n"),
            _ => format!(
                "{:>8} {:>8} {:>8} \x1b[32mok\x1b[m {:<40}\r\n",
                i,
                i * 3,
                i * 7,
                "x"
            ),
        };
        out.extend_from_slice(line.as_bytes());
        i += 1;
    }
    out
}

/// Feeds `megabytes` of the sample in 64 KiB pieces and returns MB/s (1 MB = 2^20 bytes).
fn measure(megabytes: usize) -> (f64, Duration) {
    let (t, _) = term(120, 40);
    let sample = sample();
    let total = megabytes << 20;
    let start = Instant::now();
    let mut fed = 0;
    while fed < total {
        for piece in sample.chunks(64 * 1024) {
            t.feed(piece);
        }
        fed += sample.len();
    }
    let elapsed = start.elapsed();
    let _ = t.frame(true);
    let mb = fed as f64 / f64::from(1 << 20);
    (mb / elapsed.as_secs_f64(), elapsed)
}

#[test]
#[ignore = "throughput measurement; run in release mode"]
fn throughput_100_mb() {
    let (rate, elapsed) = measure(100);
    println!("parsed 100 MB in {elapsed:.2?}: {rate:.0} MB/s");
}

#[test]
fn throughput_10_mb_within_a_generous_limit() {
    // Debug builds are much slower than release; this only catches a pathological slowdown.
    let (rate, elapsed) = measure(10);
    println!("parsed 10 MB in {elapsed:.2?}: {rate:.1} MB/s");
    assert!(elapsed < Duration::from_secs(120), "10 MB took {elapsed:?}");
}

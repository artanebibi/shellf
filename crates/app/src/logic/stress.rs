//! GPU stress mode (`--stress-tabs N`): argument parsing, placeholder terminal text and
//! tab cycling. It exists only so the owner can read GPU memory with many tabs open.

use std::ops::Range;

/// Rows and columns of each placeholder terminal.
pub const GRID_ROWS: usize = 50;
pub const GRID_COLS: usize = 160;
/// Most tabs the flag accepts.
pub const MAX_STRESS_TABS: usize = 100;
/// Number of text colours [`generate_grid`] picks from.
pub const PALETTE_SIZE: usize = 8;

const FLAG: &str = "--stress-tabs";

/// Reads `--stress-tabs N` or `--stress-tabs=N` from the command line (program name
/// excluded). `Ok(None)` when the flag is absent; `Err` with a plain message when it is
/// present but not a number from 1 to 100.
pub fn parse_stress_tabs<I, S>(args: I) -> Result<Option<usize>, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let arg = arg.as_ref();
        let value = if arg == FLAG {
            match args.next() {
                Some(v) => v.as_ref().to_string(),
                None => return Err(format!("{FLAG} needs a number from 1 to 100")),
            }
        } else if let Some(v) = arg.strip_prefix("--stress-tabs=") {
            v.to_string()
        } else {
            continue;
        };
        return match value.trim().parse::<usize>() {
            Ok(n) if (1..=MAX_STRESS_TABS).contains(&n) => Ok(Some(n)),
            _ => Err(format!("{FLAG} needs a number from 1 to 100")),
        };
    }
    Ok(None)
}

/// The tab after (or before) `current` in a list of `len` tabs, wrapping around.
pub fn cycle_index(current: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let current = current.min(len - 1);
    if forward {
        (current + 1) % len
    } else {
        (current + len - 1) % len
    }
}

/// One row of placeholder text: exactly [`GRID_COLS`] ASCII characters, and coloured
/// spans (byte ranges, ascending, non-overlapping) with a palette index each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridRow {
    pub text: String,
    pub spans: Vec<(Range<usize>, usize)>,
}

const WORDS: &[&str] = &[
    "INFO",
    "WARN",
    "ERROR",
    "ok",
    "GET",
    "POST",
    "/api/v1/items",
    "200",
    "404",
    "503",
    "nginx",
    "systemd[1]:",
    "Started",
    "session",
    "eth0",
    "load:",
    "0.42",
    "mem",
    "cpu",
    "disk",
    "kernel:",
    "eth1",
    "up",
    "down",
    "retry",
    "connected",
    "timeout",
    "user",
    "cron",
    "backup",
    "done",
];

/// Deterministic placeholder terminal text for one tab.
pub fn generate_grid(seed: u64, rows: usize, cols: usize) -> Vec<GridRow> {
    let mut rng = XorShift(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    (0..rows)
        .map(|row| {
            let mut text = format!(
                "{:02}:{:02}:{:02} ",
                (row / 60) % 24,
                row % 60,
                rng.below(60)
            );
            let mut spans = vec![(0..text.len().min(cols), 7)];
            while text.len() < cols {
                let word = WORDS[rng.below(WORDS.len())];
                let start = text.len();
                text.push_str(word);
                text.push(' ');
                let end = (start + word.len()).min(cols);
                if start < end {
                    spans.push((start..end, rng.below(PALETTE_SIZE)));
                }
            }
            text.truncate(cols);
            GridRow { text, spans }
        })
        .collect()
}

/// The same placeholder text as terminal output: SGR colours (palette 31..37 and bright),
/// CRLF line ends, starting with clear-screen. Fed to local demo terminals in stress mode.
pub fn ansi_pattern(seed: u64, rows: usize, cols: usize) -> Vec<u8> {
    let mut out = b"\x1b[2J\x1b[H".to_vec();
    for (i, row) in generate_grid(seed, rows, cols).iter().enumerate() {
        let mut at = 0;
        for (range, colour) in &row.spans {
            out.extend_from_slice(&row.text.as_bytes()[at..range.start]);
            let sgr = if colour % 2 == 0 {
                31 + colour / 2
            } else {
                91 + colour / 2
            };
            out.extend_from_slice(format!("\x1b[{sgr}m").as_bytes());
            out.extend_from_slice(&row.text.as_bytes()[range.clone()]);
            out.extend_from_slice(b"\x1b[0m");
            at = range.end;
        }
        out.extend_from_slice(&row.text.as_bytes()[at..]);
        if i + 1 < rows {
            out.extend_from_slice(b"\r\n");
        }
    }
    out
}

struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        // `n` is small; the modulo bias does not matter for placeholder text.
        (self.next() % n.max(1) as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_flag() {
        assert_eq!(parse_stress_tabs(Vec::<String>::new()), Ok(None));
        assert_eq!(parse_stress_tabs(["--stress-tabs", "30"]), Ok(Some(30)));
        assert_eq!(parse_stress_tabs(["x", "--stress-tabs=1"]), Ok(Some(1)));
        assert_eq!(parse_stress_tabs(["--stress-tabs", "100"]), Ok(Some(100)));
        for bad in [
            vec!["--stress-tabs", "0"],
            vec!["--stress-tabs", "101"],
            vec!["--stress-tabs", "many"],
            vec!["--stress-tabs"],
        ] {
            assert!(parse_stress_tabs(bad.clone()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn cycles_tabs() {
        assert_eq!(cycle_index(0, 3, true), 1);
        assert_eq!(cycle_index(2, 3, true), 0);
        assert_eq!(cycle_index(0, 3, false), 2);
        assert_eq!(cycle_index(1, 3, false), 0);
        assert_eq!(cycle_index(0, 0, true), 0);
        assert_eq!(cycle_index(9, 3, true), 0);
    }

    #[test]
    fn ansi_pattern_is_coloured_text() {
        let bytes = ansi_pattern(3, 4, 40);
        let text = String::from_utf8(bytes).expect("ascii");
        assert!(text.starts_with("\x1b[2J\x1b[H"));
        assert_eq!(text.matches("\r\n").count(), 3);
        assert!(text.contains("\x1b[0m"));
    }

    #[test]
    fn grid_shape() {
        let grid = generate_grid(7, GRID_ROWS, GRID_COLS);
        assert_eq!(grid.len(), GRID_ROWS);
        for row in &grid {
            assert_eq!(row.text.len(), GRID_COLS);
            assert!(row.text.is_ascii());
            let mut last_end = 0;
            for (range, colour) in &row.spans {
                assert!(range.start >= last_end && range.end <= GRID_COLS);
                assert!(range.start < range.end);
                assert!(*colour < PALETTE_SIZE);
                last_end = range.end;
            }
        }
        assert_eq!(grid, generate_grid(7, GRID_ROWS, GRID_COLS));
        assert_ne!(grid, generate_grid(8, GRID_ROWS, GRID_COLS));
    }
}

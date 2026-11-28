//! The built-in rule sets (spec F12 table). Written for shellf from the conventions of
//! well-known tools; no rule file of grc or any other GPL project is copied (hard rule 9).
//!
//! Colours are the theme's ANSI colours, so every set fits light and dark themes. In these
//! patterns `\b`, `\d` and `\w` are rewritten to their ASCII forms before compiling (see
//! [`ascii_classes`]), which keeps the combined matcher on its fast path.

use shellf_core::{HighlightColor, HighlightRule, HighlightSet, HighlightStyle};

const RED: u8 = 1;
const GREEN: u8 = 2;
const YELLOW: u8 = 3;
const BLUE: u8 = 4;
const MAGENTA: u8 = 5;
const CYAN: u8 = 6;
const DIM: u8 = 8;
const BRIGHT_RED: u8 = 9;
const BRIGHT_BLUE: u8 = 12;
const BRIGHT_MAGENTA: u8 = 13;
const BRIGHT_CYAN: u8 = 14;
const BRIGHT_WHITE: u8 = 15;

/// Rewrites `\b`, `\d` and `\w` to ASCII forms. Unicode word boundaries would push the
/// matcher off its DFA for any line with non-ASCII text. Built-in patterns only.
pub(crate) fn ascii_classes(pattern: &str) -> String {
    pattern
        .replace(r"\b", r"(?-u:\b)")
        .replace(r"\d", "[0-9]")
        .replace(r"\w", "[0-9A-Za-z_]")
}

fn fg(color: u8) -> HighlightStyle {
    HighlightStyle {
        fg: Some(HighlightColor::Ansi(color)),
        ..Default::default()
    }
}

fn bold(color: u8) -> HighlightStyle {
    HighlightStyle {
        bold: true,
        ..fg(color)
    }
}

fn underline(color: u8) -> HighlightStyle {
    HighlightStyle {
        underline: true,
        ..fg(color)
    }
}

fn danger() -> HighlightStyle {
    HighlightStyle {
        fg: Some(HighlightColor::Ansi(BRIGHT_WHITE)),
        bg: Some(HighlightColor::Ansi(RED)),
        bold: true,
        underline: false,
        // A `root@` prompt is usually coloured by the shell; the warning must still show.
        over_program_colours: true,
    }
}

/// A regular expression rule; case-sensitive unless the pattern says `(?i)`.
fn re(pattern: &str, style: HighlightStyle) -> HighlightRule {
    HighlightRule {
        pattern: pattern.to_string(),
        regex: true,
        case_sensitive: true,
        whole_word: false,
        style,
        enabled: true,
    }
}

fn set(id: &str, name: &str, on: bool, rules: Vec<HighlightRule>) -> HighlightSet {
    HighlightSet {
        id: id.to_string(),
        name: name.to_string(),
        rules,
        on_by_default: on,
    }
}

const OCTET: &str = r"(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)";
const HEX4: &str = "[0-9A-Fa-f]{1,4}";

/// Every built-in set, in priority order (earlier sets win where matches overlap).
pub fn builtin_sets() -> Vec<HighlightSet> {
    let ipv4 = format!(r"\b(?:{OCTET}\.){{3}}{OCTET}(?:/(?:3[0-2]|[12]?\d))?(?::\d{{1,5}})?\b");
    let ipv6 = format!(
        r"\b(?:{HEX4}:){{7}}{HEX4}\b|\b(?:{HEX4}:){{1,7}}:(?:{HEX4}(?::{HEX4}){{0,6}}\b)?|(?-u:\B)::(?:{HEX4}:){{0,6}}{HEX4}\b"
    );
    vec![
        set(
            "danger",
            "Danger (red background)",
            true,
            vec![
                re(r"\broot@[\w.-]+", danger()),
                re(
                    r"\brm\s+(?:-[a-zA-Z]*(?:[rR][a-zA-Z]*f|f[a-zA-Z]*[rR])[a-zA-Z]*|--recursive\s+--force|--force\s+--recursive)\b",
                    danger(),
                ),
                re(
                    r"(?i)\b(?:drop\s+(?:table|database|schema)|truncate\s+table)\b",
                    danger(),
                ),
                re(
                    r"\b(?:shutdown|reboot|poweroff|halt|mkfs(?:\.\w+)?)\b",
                    danger(),
                ),
                re(r"\bdd\s+if=", danger()),
            ],
        ),
        set(
            "errors",
            "Errors (red)",
            true,
            vec![re(
                r"(?i)\b(?:connection refused|permission denied|no such file or directory|segmentation fault|out of memory|timed out|traceback|exceptions?|critical|failures?|failed|fatal|panic(?:ked)?|errors?|denied|refused|killed|unreachable)\b",
                bold(RED),
            )],
        ),
        set(
            "warnings",
            "Warnings (yellow)",
            true,
            vec![re(
                r"(?i)\b(?:warn(?:ings?)?|deprecated|retrying|degraded|not found)\b",
                fg(YELLOW),
            )],
        ),
        set(
            "success",
            "Success (green)",
            true,
            vec![
                re(r"\[\s*OK\s*\]", bold(GREEN)),
                re(r"\bactive \(running\)", bold(GREEN)),
                re(
                    r"(?i)\b(?:ok|success(?:ful(?:ly)?)?|succeeded|passed|done|completed|enabled)\b",
                    fg(GREEN),
                ),
            ],
        ),
        set(
            "log-levels",
            "Log levels",
            true,
            vec![
                re(r"\b(?:TRACE|DEBUG)\b", fg(DIM)),
                re(r"\bINFO\b", fg(BLUE)),
                re(r"\bNOTICE\b", fg(CYAN)),
                re(r"\bWARN(?:ING)?\b", bold(YELLOW)),
                re(r"\bERR(?:OR)?\b", bold(RED)),
                re(
                    r"\b(?:CRIT(?:ICAL)?|ALERT|EMERG(?:ENCY)?|FATAL)\b",
                    bold(BRIGHT_RED),
                ),
            ],
        ),
        set(
            "http",
            "HTTP",
            true,
            vec![
                re(
                    r"\b(?:GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS|CONNECT)\b",
                    bold(MAGENTA),
                ),
                re(r#"(?:\bHTTP/[\d.]+ |" )2\d\d\b"#, bold(GREEN)),
                re(r#"(?:\bHTTP/[\d.]+ |" )3\d\d\b"#, bold(CYAN)),
                re(r#"(?:\bHTTP/[\d.]+ |" )4\d\d\b"#, bold(YELLOW)),
                re(r#"(?:\bHTTP/[\d.]+ |" )5\d\d\b"#, bold(RED)),
            ],
        ),
        set(
            "services",
            "Services",
            true,
            vec![
                re(r"\bactive \((?:running|exited|waiting)\)", bold(GREEN)),
                re(r"\binactive(?: \(dead\))?", fg(DIM)),
                re(r"\b(?:failed|dead)\b", bold(RED)),
                re(r"\b(?:activating|deactivating|reloading)\b", fg(YELLOW)),
                re(r"\b(?:loaded|active|running)\b", fg(GREEN)),
            ],
        ),
        set(
            "packages",
            "Package managers",
            true,
            vec![
                re(r"^(?:E|Err): .*", fg(RED)),
                re(r"^W: .*", fg(YELLOW)),
                re(r"\bnpm (?:ERR!|error)", bold(RED)),
                re(r"\bnpm WARN\b", bold(YELLOW)),
                re(r"^(?:Error|ERROR|error): .*", fg(RED)),
                re(r"^No match for argument: .*", fg(RED)),
                re(r"\bpip3?: error:", bold(RED)),
            ],
        ),
        set(
            "network",
            "Network",
            true,
            vec![
                re(
                    r#"\b(?:https?|ftp|sftp|ssh|wss?|file)://[^\s<>"'`]+[^\s<>"'`.,;:!?)\]]"#,
                    underline(BRIGHT_BLUE),
                ),
                re(
                    r"\b[\w.+-]+@[\w-]+(?:\.[\w-]+)*\.[A-Za-z]{2,}\b",
                    fg(BRIGHT_BLUE),
                ),
                re(r"\b[0-9A-Fa-f]{2}(?:[:-][0-9A-Fa-f]{2}){5}\b", fg(MAGENTA)),
                re(&ipv4, fg(BRIGHT_MAGENTA)),
                re(&ipv6, fg(BRIGHT_MAGENTA)),
                re(
                    r"\b(?:localhost|[A-Za-z0-9][\w-]*(?:\.[\w-]+)*\.[A-Za-z]{2,}):\d{1,5}\b",
                    fg(BRIGHT_MAGENTA),
                ),
            ],
        ),
        set(
            "identifiers",
            "Identifiers",
            true,
            vec![
                re(
                    r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b",
                    fg(MAGENTA),
                ),
                re(r"\b(?:sha256:)?[0-9a-f]{64}\b", fg(MAGENTA)),
                re(r"\b[0-9a-f]{40}\b", fg(MAGENTA)),
                // Short git hashes and container ids lead the line in `git log --oneline`,
                // `docker ps` and similar lists.
                re(r"^[0-9a-f]{7,12}\b", fg(MAGENTA)),
                re(r"\bcommit [0-9a-f]{7,40}\b", fg(YELLOW)),
            ],
        ),
        set(
            "time",
            "Time",
            true,
            vec![
                re(
                    r"\b\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:[.,]\d+)?)?(?:Z\b|[+-]\d{2}:?\d{2}\b)?)?",
                    fg(CYAN),
                ),
                re(
                    r"\b(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) [ \d]\d \d{2}:\d{2}:\d{2}\b",
                    fg(CYAN),
                ),
                re(r"\b\d{1,2}:\d{2}:\d{2}(?:[.,]\d+)?\b", fg(CYAN)),
                re(
                    r"\b\d+(?:\.\d+)?(?:ns|us|µs|ms|s|sec|secs|min|mins|m|h|d)\b",
                    fg(BRIGHT_CYAN),
                ),
            ],
        ),
        set(
            "paths",
            "File paths",
            false,
            vec![re(r"(?-u:\B)~?(?:/[\w.@+-]+)+/?", fg(CYAN))],
        ),
        set(
            "numbers",
            "Numbers",
            false,
            vec![re(r"\b\d+(?:[.,]\d+)?\b", fg(BRIGHT_CYAN))],
        ),
    ]
}

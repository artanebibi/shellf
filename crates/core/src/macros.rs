//! The macro text language (spec F8) and the recorder that writes it.
//!
//! Plain text is typed as it is. Special keys are written in braces: `{enter}`, `{tab}`,
//! `{esc}`, `{backspace}`, `{delete}`, `{up}`, `{down}`, `{left}`, `{right}`, `{home}`,
//! `{end}`, `{pgup}`, `{pgdn}`, `{insert}`, `{f1}` to `{f12}`, `{ctrl+c}`, `{alt+x}`.
//! `{wait 500}` pauses for 500 ms (at most [`MAX_WAIT_MS`]). `{{` and `}}` type a literal
//! brace. Line breaks only make the text easier to read and are never sent: Enter is
//! always `{enter}`.
//!
//! Macro text can hold typed passwords, so steps zeroize and their `Debug` hides text.

use std::fmt;
use std::time::{Duration, Instant};

use zeroize::Zeroize;

/// The longest single `{wait N}`, in milliseconds.
pub const MAX_WAIT_MS: u32 = 60_000;
/// While recording, pauses after Enter of at least this long become `{wait N}`.
pub const RECORD_MIN_PAUSE: Duration = Duration::from_millis(500);
/// While recording, recorded pauses are capped at this.
pub const RECORD_MAX_PAUSE: Duration = Duration::from_secs(10);
/// The one help line shown in the macro editor.
pub const HELP: &str = "Text is typed as-is. Keys: {enter} {tab} {esc} {backspace} {up} {f1} \
                        {ctrl+c} {alt+x}. Pause: {wait 500} (ms). Literal braces: {{ }}. \
                        Line breaks are ignored.";

/// A special key in a macro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacroKey {
    Enter,
    Tab,
    Esc,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    /// F1 to F12.
    F(u8),
    /// Ctrl plus a lowercase ASCII letter.
    Ctrl(char),
    /// Alt plus a printable ASCII character other than a brace.
    Alt(char),
}

const NAMED: &[(&str, MacroKey)] = &[
    ("enter", MacroKey::Enter),
    ("tab", MacroKey::Tab),
    ("esc", MacroKey::Esc),
    ("backspace", MacroKey::Backspace),
    ("delete", MacroKey::Delete),
    ("up", MacroKey::Up),
    ("down", MacroKey::Down),
    ("left", MacroKey::Left),
    ("right", MacroKey::Right),
    ("home", MacroKey::Home),
    ("end", MacroKey::End),
    ("pgup", MacroKey::PageUp),
    ("pgdn", MacroKey::PageDown),
    ("insert", MacroKey::Insert),
];

impl MacroKey {
    /// The key as written in macro text, with its braces.
    pub fn name(self) -> String {
        match self {
            MacroKey::F(n) => format!("{{f{n}}}"),
            MacroKey::Ctrl(c) => format!("{{ctrl+{c}}}"),
            MacroKey::Alt(c) => format!("{{alt+{c}}}"),
            key => {
                let name = NAMED
                    .iter()
                    .find(|(_, k)| *k == key)
                    .map(|(n, _)| *n)
                    .unwrap_or("enter");
                format!("{{{name}}}")
            }
        }
    }
}

/// One step of a macro.
#[derive(Clone, PartialEq, Eq, Zeroize)]
pub enum MacroStep {
    /// Text typed as-is (never empty after parsing, never holds a line break).
    Text(String),
    /// A special key.
    Key(#[zeroize(skip)] MacroKey),
    /// A pause in milliseconds.
    Wait(u32),
}

impl fmt::Debug for MacroStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MacroStep::Text(t) => write!(f, "Text({} chars)", t.chars().count()),
            MacroStep::Key(k) => write!(f, "Key({k:?})"),
            MacroStep::Wait(ms) => write!(f, "Wait({ms})"),
        }
    }
}

/// Why macro text did not parse, with where: `position` counts characters from the start,
/// `line` and `column` start at 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub position: usize,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Line {}, column {}: {}",
            self.line, self.column, self.message
        )
    }
}

impl std::error::Error for ParseError {}

fn push_text(steps: &mut Vec<MacroStep>, c: char) {
    if let Some(MacroStep::Text(t)) = steps.last_mut() {
        t.push(c);
    } else {
        steps.push(MacroStep::Text(c.to_string()));
    }
}

/// Parses macro text into steps. Adjacent text is merged into one step.
pub fn parse(text: &str) -> Result<Vec<MacroStep>, ParseError> {
    let chars: Vec<(usize, char)> = text.chars().enumerate().collect();
    let mut steps = Vec::new();
    let mut i = 0;
    let error = |pos: usize, message: String| {
        let before = &chars[..pos.min(chars.len())];
        let line = 1 + before.iter().filter(|(_, c)| *c == '\n').count();
        let column = 1 + before.iter().rev().take_while(|(_, c)| *c != '\n').count();
        ParseError {
            position: pos,
            line,
            column,
            message,
        }
    };
    while i < chars.len() {
        let c = chars[i].1;
        match c {
            '\r' | '\n' => i += 1,
            '{' if chars.get(i + 1).map(|x| x.1) == Some('{') => {
                push_text(&mut steps, '{');
                i += 2;
            }
            '}' if chars.get(i + 1).map(|x| x.1) == Some('}') => {
                push_text(&mut steps, '}');
                i += 2;
            }
            '}' => {
                return Err(error(
                    i,
                    "A lone } needs to be written as }} to type it.".into(),
                ));
            }
            '{' => {
                let start = i;
                let Some(end) = chars[i + 1..].iter().position(|x| x.1 == '}' || x.1 == '{') else {
                    return Err(error(start, "This { is never closed with }.".into()));
                };
                let end = i + 1 + end;
                if chars[end].1 == '{' {
                    return Err(error(start, "This { is never closed with }.".into()));
                }
                let inner: String = chars[i + 1..end].iter().map(|x| x.1).collect();
                steps.push(parse_special(&inner).map_err(|m| error(start, m))?);
                i = end + 1;
            }
            c => {
                push_text(&mut steps, c);
                i += 1;
            }
        }
    }
    Ok(steps)
}

fn parse_special(inner: &str) -> Result<MacroStep, String> {
    let lower = inner.trim().to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("wait") {
        let digits = rest.trim();
        let ms: u32 = digits
            .parse()
            .map_err(|_| "Write a pause as {wait 500}, in milliseconds.".to_string())?;
        if ms > MAX_WAIT_MS {
            return Err(format!(
                "A pause can be at most {MAX_WAIT_MS} ms; split longer ones."
            ));
        }
        return Ok(MacroStep::Wait(ms));
    }
    if let Some((_, key)) = NAMED.iter().find(|(n, _)| *n == lower) {
        return Ok(MacroStep::Key(*key));
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|d| d.parse::<u8>().ok()) {
        if (1..=12).contains(&n) {
            return Ok(MacroStep::Key(MacroKey::F(n)));
        }
        return Err("Function keys go from {f1} to {f12}.".into());
    }
    if let Some(rest) = lower.strip_prefix("ctrl+") {
        let mut cs = rest.chars();
        if let (Some(c), None) = (cs.next(), cs.next())
            && c.is_ascii_lowercase()
        {
            return Ok(MacroStep::Key(MacroKey::Ctrl(c)));
        }
        return Err("Ctrl works with one letter, like {ctrl+c}.".into());
    }
    if lower.starts_with("alt+") {
        // Keep the case of the character after "alt+".
        let rest = &inner.trim()[4..];
        let mut cs = rest.chars();
        if let (Some(c), None) = (cs.next(), cs.next())
            && c.is_ascii_graphic()
            && c != '{'
            && c != '}'
        {
            return Ok(MacroStep::Key(MacroKey::Alt(c)));
        }
        return Err("Alt works with one character, like {alt+x}.".into());
    }
    Err(format!(
        "Unknown key {{{}}}. Known keys: enter, tab, esc, backspace, delete, arrows, home, \
         end, pgup, pgdn, insert, f1-f12, ctrl+letter, alt+key, wait N.",
        inner.trim()
    ))
}

/// Writes steps back as macro text: braces are doubled and a line break follows every
/// `{enter}` so the text reads like the session did.
pub fn format(steps: &[MacroStep]) -> String {
    // Sized up front so the text (it may hold a typed password) is not copied by growing.
    let room: usize = steps
        .iter()
        .map(|s| match s {
            MacroStep::Text(t) => 2 * t.len(),
            _ => 16,
        })
        .sum();
    let mut out = String::with_capacity(room);
    for step in steps {
        match step {
            MacroStep::Text(t) => {
                for c in t.chars() {
                    match c {
                        '{' => out.push_str("{{"),
                        '}' => out.push_str("}}"),
                        '\r' | '\n' => {}
                        c => out.push(c),
                    }
                }
            }
            MacroStep::Key(k) => {
                out.push_str(&k.name());
                if *k == MacroKey::Enter {
                    out.push('\n');
                }
            }
            MacroStep::Wait(ms) => out.push_str(&format!("{{wait {ms}}}")),
        }
    }
    out
}

/// Collects keys typed into a pane while recording, with pauses after Enter.
/// The buffer zeroizes when dropped: it may hold a typed password.
#[derive(Default)]
pub struct Recorder {
    steps: Vec<MacroStep>,
    last_enter: Option<Instant>,
}

impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recorder")
            .field("steps", &self.steps.len())
            .finish()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.steps.zeroize();
    }
}

impl Recorder {
    pub fn new() -> Self {
        Self::default()
    }

    /// How many steps were recorded so far.
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    fn pause(&mut self, at: Instant) {
        if let Some(enter) = self.last_enter.take() {
            let gap = at.saturating_duration_since(enter).min(RECORD_MAX_PAUSE);
            if gap >= RECORD_MIN_PAUSE {
                let ms = ((gap.as_millis() as u32 + 50) / 100 * 100).min(MAX_WAIT_MS);
                self.steps.push(MacroStep::Wait(ms));
            }
        }
    }

    /// Records typed or pasted text at `at`. Line breaks become `{enter}`.
    pub fn text(&mut self, text: &str, at: Instant) {
        let mut pending = String::new();
        let mut after_cr = false;
        for c in text.chars() {
            match c {
                '\r' | '\n' => {
                    if !pending.is_empty() {
                        self.pause(at);
                        self.push_text(&pending);
                        pending.zeroize();
                    }
                    // "\r\n" is one Enter.
                    if !(c == '\n' && after_cr) {
                        self.key(MacroKey::Enter, at);
                    }
                }
                c => pending.push(c),
            }
            after_cr = c == '\r';
        }
        if !pending.is_empty() {
            self.pause(at);
            self.push_text(&pending);
            pending.zeroize();
        }
    }

    fn push_text(&mut self, text: &str) {
        if let Some(MacroStep::Text(t)) = self.steps.last_mut() {
            t.push_str(text);
        } else {
            self.steps.push(MacroStep::Text(text.to_string()));
        }
    }

    /// Records a special key at `at`.
    pub fn key(&mut self, key: MacroKey, at: Instant) {
        self.pause(at);
        self.steps.push(MacroStep::Key(key));
        if key == MacroKey::Enter {
            self.last_enter = Some(at);
        }
    }

    /// The recorded macro as text; the recorder is wiped.
    pub fn finish(self) -> String {
        format(&self.steps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> MacroStep {
        MacroStep::Text(s.into())
    }

    #[test]
    fn plain_text_and_keys() {
        let steps = parse("ls -la{enter}\ncd /tmp{tab}{ctrl+c}{f5}{wait 250}").unwrap();
        assert_eq!(
            steps,
            vec![
                text("ls -la"),
                MacroStep::Key(MacroKey::Enter),
                text("cd /tmp"),
                MacroStep::Key(MacroKey::Tab),
                MacroStep::Key(MacroKey::Ctrl('c')),
                MacroStep::Key(MacroKey::F(5)),
                MacroStep::Wait(250),
            ]
        );
    }

    #[test]
    fn line_breaks_are_never_sent() {
        assert_eq!(parse("a\r\nb\nc").unwrap(), vec![text("abc")]);
        assert!(parse("\n\n").unwrap().is_empty());
    }

    #[test]
    fn braces_escape() {
        assert_eq!(parse("echo {{x}}").unwrap(), vec![text("echo {x}")]);
        assert_eq!(format(&[text("{a}")]), "{{a}}");
    }

    #[test]
    fn names_are_case_insensitive_and_alt_keeps_case() {
        assert_eq!(
            parse("{ENTER}{Ctrl+D}{alt+X}{ Wait 10 }").unwrap(),
            vec![
                MacroStep::Key(MacroKey::Enter),
                MacroStep::Key(MacroKey::Ctrl('d')),
                MacroStep::Key(MacroKey::Alt('X')),
                MacroStep::Wait(10),
            ]
        );
    }

    #[test]
    fn errors_have_positions() {
        let e = parse("ok\nab{nope}").unwrap_err();
        assert_eq!((e.position, e.line, e.column), (5, 2, 3));
        assert!(e.message.contains("Unknown key"));
        assert!(
            parse("x{enter")
                .unwrap_err()
                .message
                .contains("never closed")
        );
        assert!(
            parse("x{en{ter}")
                .unwrap_err()
                .message
                .contains("never closed")
        );
        assert!(parse("a}b").unwrap_err().message.contains("}}"));
        assert!(parse("{wait}").is_err());
        assert!(
            parse("{wait 60001}")
                .unwrap_err()
                .message
                .contains("at most")
        );
        assert!(parse("{f13}").is_err());
        assert!(parse("{ctrl+1}").is_err());
        assert!(parse("{alt+}").is_err());
        let shown = e.to_string();
        assert!(shown.starts_with("Line 2, column 3"));
    }

    #[test]
    fn format_round_trips() {
        let steps = vec![
            text("echo {hi} "),
            MacroStep::Key(MacroKey::Enter),
            MacroStep::Wait(800),
            text("sudo -i"),
            MacroStep::Key(MacroKey::Enter),
            MacroStep::Key(MacroKey::Up),
            MacroStep::Key(MacroKey::PageDown),
            MacroStep::Key(MacroKey::F(12)),
            MacroStep::Key(MacroKey::Alt('b')),
            MacroStep::Key(MacroKey::Ctrl('z')),
            MacroStep::Key(MacroKey::Insert),
        ];
        let written = format(&steps);
        assert_eq!(parse(&written).unwrap(), steps);
        for (name, key) in NAMED {
            let s = format(&[MacroStep::Key(*key)]);
            assert!(s.starts_with(&format!("{{{name}}}")));
            assert_eq!(parse(&s).unwrap(), vec![MacroStep::Key(*key)]);
        }
    }

    #[test]
    fn debug_hides_text() {
        let shown = format!("{:?}", text("hunter2"));
        assert!(!shown.contains("hunter2"));
    }

    #[test]
    fn recorder_adds_pauses_after_enter_only() {
        let t0 = Instant::now();
        let mut r = Recorder::new();
        r.text("ls", t0);
        r.key(MacroKey::Enter, t0 + Duration::from_millis(100));
        // 1.26 s after Enter: rounds to 1300 ms.
        r.text("pwd", t0 + Duration::from_millis(1360));
        r.key(MacroKey::Enter, t0 + Duration::from_millis(1400));
        // Under 0.5 s: no wait.
        r.key(MacroKey::Up, t0 + Duration::from_millis(1700));
        r.key(MacroKey::Enter, t0 + Duration::from_millis(1800));
        // A minute later: capped at 10 s.
        r.text("x", t0 + Duration::from_secs(70));
        assert_eq!(r.len(), 9);
        assert_eq!(
            r.finish(),
            "ls{enter}\n{wait 1300}pwd{enter}\n{up}{enter}\n{wait 10000}x"
        );
    }

    #[test]
    fn recorder_turns_line_breaks_into_enter() {
        let t0 = Instant::now();
        let mut r = Recorder::new();
        r.text("a\r\nb\rc\n", t0);
        assert_eq!(r.finish(), "a{enter}\nb{enter}\nc{enter}\n");
    }
}

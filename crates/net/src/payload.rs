//! Payloads: turn what the user typed into bytes ([`encode`]) and bytes into one log line
//! ([`render`]).

use std::fmt;
use std::fmt::Write as _;

/// How the send box is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InputFormat {
    #[default]
    Text,
    Hex,
}

/// What is added after every payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineEnding {
    #[default]
    None,
    Cr,
    Lf,
    CrLf,
}

impl LineEnding {
    /// The bytes of this line ending.
    pub fn bytes(self) -> &'static [u8] {
        match self {
            LineEnding::None => b"",
            LineEnding::Cr => b"\r",
            LineEnding::Lf => b"\n",
            LineEnding::CrLf => b"\r\n",
        }
    }
}

/// How bytes are shown in the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DisplayFormat {
    #[default]
    Text,
    Hex,
    Binary,
}

/// Why the send box could not be turned into bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadError {
    /// Hex input with a digit left over.
    OddHexDigits,
    /// Hex input with a character that is not a hex digit.
    BadHex(char),
    /// Text input with an escape that is not known (the escape as typed).
    BadEscape(String),
}

impl fmt::Display for PayloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PayloadError::OddHexDigits => {
                write!(f, "hex needs pairs of digits, one digit is left over")
            }
            PayloadError::BadHex(c) => write!(f, "'{c}' is not a hex digit"),
            PayloadError::BadEscape(e) => write!(
                f,
                "'{e}' is not a known escape (use \\r \\n \\t \\0 \\\\ or \\xHH)"
            ),
        }
    }
}

impl std::error::Error for PayloadError {}

/// Text: UTF-8 bytes; when `escapes` is true, \r \n \t \0 \\ and \xHH are turned into bytes.
/// Hex: pairs of hex digits; spaces, commas, colons, newlines and "0x" prefixes are ignored.
/// The line ending is appended after the payload (Text and Hex alike).
pub fn encode(
    input: &str,
    format: InputFormat,
    escapes: bool,
    ending: LineEnding,
) -> Result<Vec<u8>, PayloadError> {
    let mut out = match format {
        InputFormat::Text if escapes => unescape(input)?,
        InputFormat::Text => input.as_bytes().to_vec(),
        InputFormat::Hex => from_hex(input)?,
    };
    out.extend_from_slice(ending.bytes());
    Ok(out)
}

fn unescape(input: &str) -> Result<Vec<u8>, PayloadError> {
    let mut out = Vec::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('r') => out.push(b'\r'),
            Some('n') => out.push(b'\n'),
            Some('t') => out.push(b'\t'),
            Some('0') => out.push(0),
            Some('\\') => out.push(b'\\'),
            Some('x') => {
                let hi = chars.next();
                let lo = chars.next();
                match (
                    hi.and_then(|h| h.to_digit(16)),
                    lo.and_then(|l| l.to_digit(16)),
                ) {
                    // Two hex digits are below 256.
                    (Some(h), Some(l)) => out.push((h * 16 + l) as u8),
                    _ => {
                        let mut e = String::from("\\x");
                        e.extend(hi);
                        e.extend(lo);
                        return Err(PayloadError::BadEscape(e));
                    }
                }
            }
            Some(other) => return Err(PayloadError::BadEscape(format!("\\{other}"))),
            None => return Err(PayloadError::BadEscape("\\".into())),
        }
    }
    Ok(out)
}

fn from_hex(input: &str) -> Result<Vec<u8>, PayloadError> {
    let mut digits = Vec::new();
    for token in input.split(|c: char| c.is_whitespace() || c == ',' || c == ':') {
        let token = token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
            .unwrap_or(token);
        for c in token.chars() {
            // Hex digits are below 16.
            digits.push(c.to_digit(16).ok_or(PayloadError::BadHex(c))? as u8);
        }
    }
    if digits.len() % 2 != 0 {
        return Err(PayloadError::OddHexDigits);
    }
    Ok(digits.chunks(2).map(|p| p[0] << 4 | p[1]).collect())
}

/// One line for the log. Text: printable characters as is (lossy UTF-8), \r \n \t shown as
/// "\r" "\n" "\t", other control bytes as "\xHH". Hex: "48 65 6C 6C 6F" upper case. Binary:
/// "01001000 01100101".
pub fn render(bytes: &[u8], format: DisplayFormat) -> String {
    match format {
        DisplayFormat::Text => {
            let mut out = String::with_capacity(bytes.len());
            for c in String::from_utf8_lossy(bytes).chars() {
                match c {
                    '\r' => out.push_str("\\r"),
                    '\n' => out.push_str("\\n"),
                    '\t' => out.push_str("\\t"),
                    c if c.is_ascii_control() => {
                        let _ = write!(out, "\\x{:02X}", c as u32);
                    }
                    c => out.push(c),
                }
            }
            out
        }
        DisplayFormat::Hex => join(bytes, |b, s| {
            let _ = write!(s, "{b:02X}");
        }),
        DisplayFormat::Binary => join(bytes, |b, s| {
            let _ = write!(s, "{b:08b}");
        }),
    }
}

fn join(bytes: &[u8], each: impl Fn(u8, &mut String)) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        each(*b, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_plain_and_line_endings() {
        let e = |s, end| encode(s, InputFormat::Text, false, end).unwrap();
        assert_eq!(e("Hi", LineEnding::None), b"Hi");
        assert_eq!(e("Hi", LineEnding::Cr), b"Hi\r");
        assert_eq!(e("Hi", LineEnding::Lf), b"Hi\n");
        assert_eq!(e("Hi", LineEnding::CrLf), b"Hi\r\n");
        assert_eq!(e("a\\n", LineEnding::None), b"a\\n");
        assert_eq!(e("é", LineEnding::None), "é".as_bytes());
        assert_eq!(e("", LineEnding::None), b"");
    }

    #[test]
    fn text_escapes() {
        let e = |s| encode(s, InputFormat::Text, true, LineEnding::None);
        assert_eq!(e("a\\r\\n\\t\\0\\\\b").unwrap(), b"a\r\n\t\0\\b");
        assert_eq!(e("\\x41\\xff\\x0a").unwrap(), b"A\xff\n");
        assert_eq!(e("é\\x00").unwrap(), b"\xc3\xa9\0");
        assert_eq!(e("\\q"), Err(PayloadError::BadEscape("\\q".into())));
        assert_eq!(e("end\\"), Err(PayloadError::BadEscape("\\".into())));
        assert_eq!(e("\\x4"), Err(PayloadError::BadEscape("\\x4".into())));
        assert_eq!(e("\\xg1"), Err(PayloadError::BadEscape("\\xg1".into())));
        assert_eq!(
            encode("a\\n", InputFormat::Text, true, LineEnding::CrLf).unwrap(),
            b"a\n\r\n"
        );
    }

    #[test]
    fn hex_input() {
        let e = |s| encode(s, InputFormat::Hex, false, LineEnding::None);
        assert_eq!(e("48656c6C6f").unwrap(), b"Hello");
        assert_eq!(e("48 65, 6c:6c\n6f").unwrap(), b"Hello");
        assert_eq!(e("0x48 0X65").unwrap(), b"He");
        assert_eq!(e("").unwrap(), b"");
        assert_eq!(e("  \n ").unwrap(), b"");
        assert_eq!(e("486"), Err(PayloadError::OddHexDigits));
        assert_eq!(e("4G"), Err(PayloadError::BadHex('G')));
        assert_eq!(e("48-65"), Err(PayloadError::BadHex('-')));
        assert_eq!(
            encode("41", InputFormat::Hex, true, LineEnding::Lf).unwrap(),
            b"A\n"
        );
    }

    #[test]
    fn errors_read_as_words() {
        assert!(PayloadError::OddHexDigits.to_string().contains("pairs"));
        assert!(PayloadError::BadHex('z').to_string().contains("'z'"));
        assert!(
            PayloadError::BadEscape("\\q".into())
                .to_string()
                .contains("\\q")
        );
    }

    #[test]
    fn render_text() {
        assert_eq!(render(b"Hello", DisplayFormat::Text), "Hello");
        assert_eq!(render(b"a\r\n\tb", DisplayFormat::Text), "a\\r\\n\\tb");
        assert_eq!(
            render(b"\0\x1b\x7f", DisplayFormat::Text),
            "\\x00\\x1B\\x7F"
        );
        assert_eq!(render("é".as_bytes(), DisplayFormat::Text), "é");
        assert_eq!(render(b"\xff", DisplayFormat::Text), "\u{FFFD}");
        assert_eq!(render(b"", DisplayFormat::Text), "");
    }

    #[test]
    fn render_hex_and_binary() {
        assert_eq!(render(b"Hello", DisplayFormat::Hex), "48 65 6C 6C 6F");
        assert_eq!(render(b"\xab", DisplayFormat::Hex), "AB");
        assert_eq!(render(b"", DisplayFormat::Hex), "");
        assert_eq!(render(b"He", DisplayFormat::Binary), "01001000 01100101");
        assert_eq!(render(b"\x01", DisplayFormat::Binary), "00000001");
    }

    #[test]
    fn hex_round_trip() {
        let bytes: Vec<u8> = (0..=255).collect();
        let hex = render(&bytes, DisplayFormat::Hex);
        assert_eq!(
            encode(&hex, InputFormat::Hex, false, LineEnding::None).unwrap(),
            bytes
        );
    }
}

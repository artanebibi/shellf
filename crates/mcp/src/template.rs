//! Command templates with typed placeholders.
//!
//! A template is a shell command written by the user, such as `systemctl status {unit}`.
//! Each placeholder has a kind that limits what may be filled in, and every value goes into
//! the command as one single-quoted shell word, so a value can never become shell syntax.
//!
//! Placeholders: `{name}` (a word), `{name:number}`, `{name:path}`, `{name:text}` and
//! `{name:a|b|c}` (one of the listed choices). `{{` and `}}` are literal braces.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Most placeholders one template may have.
pub const MAX_PARAMS: usize = 8;
/// Longest placeholder name.
pub const MAX_NAME: usize = 32;

const MAX_WORD: usize = 128;
const MAX_NUMBER: usize = 10;
const MAX_PATH: usize = 256;
const MAX_TEXT: usize = 512;

/// What a placeholder accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamKind {
    /// 1-128 characters of letters, digits and `. _ - @ : +`, not starting with `-`.
    Word,
    /// 1-10 digits.
    Number,
    /// 1-256 characters of letters, digits and `. _ / ~ @ + -`, no `..` part, not starting
    /// with `-`.
    Path,
    /// 1-512 characters without control characters.
    Text,
    /// Exactly one of the listed values.
    Choice(Vec<String>),
}

impl ParamKind {
    /// A short plain-English description of what the placeholder accepts.
    pub fn describe(&self) -> String {
        match self {
            ParamKind::Word => "a word: letters, digits and . _ - @ : +".to_string(),
            ParamKind::Number => "a whole number".to_string(),
            ParamKind::Path => "a path: letters, digits and . _ / ~ @ + - (no ..)".to_string(),
            ParamKind::Text => "free text on one line (sent quoted)".to_string(),
            ParamKind::Choice(choices) => format!("one of: {}", choices.join(", ")),
        }
    }

    /// Checks one value; the error is the rule it broke.
    fn check(&self, value: &str) -> Result<(), &'static str> {
        match self {
            ParamKind::Word => {
                if value.is_empty() || value.len() > MAX_WORD || !value.bytes().all(is_word_byte) {
                    return Err("must be 1-128 characters of letters, digits and . _ - @ : +");
                }
                if value.starts_with('-') {
                    return Err("must not start with -");
                }
                Ok(())
            }
            ParamKind::Number => {
                if value.is_empty()
                    || value.len() > MAX_NUMBER
                    || !value.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err("must be a whole number of 1-10 digits");
                }
                Ok(())
            }
            ParamKind::Path => {
                if value.is_empty() || value.len() > MAX_PATH || !value.bytes().all(is_path_byte) {
                    return Err("must be 1-256 characters of letters, digits and . _ / ~ @ + -");
                }
                if value.starts_with('-') {
                    return Err("must not start with -");
                }
                if value.split('/').any(|part| part == "..") {
                    return Err("must not contain a .. part");
                }
                Ok(())
            }
            ParamKind::Text => {
                let count = value.chars().count();
                if count == 0 || count > MAX_TEXT {
                    return Err("must be 1-512 characters");
                }
                if value.chars().any(char::is_control) {
                    return Err("must not contain line breaks, tabs or other control characters");
                }
                Ok(())
            }
            ParamKind::Choice(choices) => {
                if choices.iter().any(|c| c == value) {
                    Ok(())
                } else {
                    Err("must be one of the listed choices")
                }
            }
        }
    }
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b':' | b'+' | b'-')
}

fn is_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'~' | b'@' | b'+' | b'-')
}

/// One placeholder of a template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub kind: ParamKind,
}

/// Why a template or a value was refused. The texts name the parameter and the rule, never
/// the value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateError {
    /// The template is empty or only spaces.
    Empty,
    /// A `{` without its `}`, or a `{` inside a placeholder.
    Unclosed,
    /// A single `}` outside a placeholder.
    UnmatchedClose,
    /// A placeholder name breaks the naming rule.
    BadName,
    /// A placeholder's kind is not one of the known kinds.
    BadKind(String),
    /// A placeholder's choice list has an empty, repeated or unsafe entry.
    BadChoice(String),
    /// The same placeholder name appears twice.
    Duplicate(String),
    /// More than [`MAX_PARAMS`] placeholders.
    TooMany,
    /// No value was given for this placeholder.
    Missing(String),
    /// A value was given for a name the template does not have.
    Unknown(String),
    /// The value for this placeholder breaks its rule.
    Invalid { name: String, reason: &'static str },
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TemplateError::Empty => write!(f, "the command is empty"),
            TemplateError::Unclosed => write!(
                f,
                "a {{ has no matching }} (write {{{{ for a literal brace)"
            ),
            TemplateError::UnmatchedClose => {
                write!(
                    f,
                    "a }} has no matching {{ (write }}}} for a literal brace)"
                )
            }
            TemplateError::BadName => write!(
                f,
                "a placeholder name must be 1-{MAX_NAME} characters of a-z, 0-9 and _, starting with a letter"
            ),
            TemplateError::BadKind(name) => write!(
                f,
                "placeholder {name} has an unknown kind (use number, path, text or a|b|c)"
            ),
            TemplateError::BadChoice(name) => write!(
                f,
                "placeholder {name} has an empty, repeated or unsafe choice (choices are words of letters, digits and . _ - @ : +)"
            ),
            TemplateError::Duplicate(name) => {
                write!(f, "placeholder {name} appears more than once")
            }
            TemplateError::TooMany => {
                write!(f, "a command may have at most {MAX_PARAMS} placeholders")
            }
            TemplateError::Missing(name) => write!(f, "no value given for {name}"),
            TemplateError::Unknown(name) => {
                write!(f, "{name} is not a parameter of this command")
            }
            TemplateError::Invalid { name, reason } => write!(f, "the value for {name} {reason}"),
        }
    }
}

impl std::error::Error for TemplateError {}

/// A parsed piece of a template.
enum Segment {
    Literal(String),
    Param(Param),
}

/// Parses a template into its placeholders, in order.
pub fn parse(template: &str) -> Result<Vec<Param>, TemplateError> {
    Ok(segments(template)?
        .into_iter()
        .filter_map(|s| match s {
            Segment::Param(p) => Some(p),
            Segment::Literal(_) => None,
        })
        .collect())
}

/// Fills the template. Every value is checked against its kind and then inserted as one
/// single-quoted shell word. Missing and unknown names are errors.
pub fn render(template: &str, values: &BTreeMap<String, String>) -> Result<String, TemplateError> {
    let segments = segments(template)?;
    let mut names = BTreeSet::new();
    for segment in &segments {
        if let Segment::Param(param) = segment {
            names.insert(param.name.as_str());
            let Some(value) = values.get(&param.name) else {
                return Err(TemplateError::Missing(param.name.clone()));
            };
            param
                .kind
                .check(value)
                .map_err(|reason| TemplateError::Invalid {
                    name: param.name.clone(),
                    reason,
                })?;
        }
    }
    if let Some(extra) = values.keys().find(|k| !names.contains(k.as_str())) {
        // The name came from the caller: only show it if it is a valid name itself.
        return Err(if valid_name(extra) {
            TemplateError::Unknown(extra.clone())
        } else {
            TemplateError::BadName
        });
    }
    let mut out = String::new();
    for segment in &segments {
        match segment {
            Segment::Literal(text) => out.push_str(text),
            Segment::Param(param) => {
                // Checked above.
                if let Some(value) = values.get(&param.name) {
                    out.push_str(&quote(value));
                }
            }
        }
    }
    Ok(out)
}

/// What runs over SSH:
/// `sh -c 'exec 2>&1; sh -c "$1"; printf "\n[exit status %d]\n" $?' sh '<rendered>'`.
///
/// The login shell only sees plain quoted words. The command runs as its own script, so all
/// of its output (stderr too) is caught, and a trailing `;`, `&`, comment or `exit` in it
/// cannot break or skip the exit status line.
pub fn wrap_for_exec(rendered: &str) -> String {
    const OUTER: &str = "exec 2>&1; sh -c \"$1\"; printf \"\\n[exit status %d]\\n\" $?";
    format!("sh -c {} sh {}", quote(OUTER), quote(rendered))
}

/// POSIX single-quote quoting of one word: `'...'`, with each `'` written as `'\''`.
pub fn quote(word: &str) -> String {
    let mut out = String::with_capacity(word.len() + 2);
    out.push('\'');
    for c in word.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_NAME
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
}

fn placeholder(inner: &str) -> Result<Param, TemplateError> {
    let (name, kind) = match inner.split_once(':') {
        Some((name, kind)) => (name, Some(kind)),
        None => (inner, None),
    };
    if !valid_name(name) {
        return Err(TemplateError::BadName);
    }
    let kind = match kind {
        None => ParamKind::Word,
        Some("number") => ParamKind::Number,
        Some("path") => ParamKind::Path,
        Some("text") => ParamKind::Text,
        Some(list) if list.contains('|') => {
            let choices: Vec<String> = list.split('|').map(str::to_string).collect();
            let mut seen = BTreeSet::new();
            for choice in &choices {
                if ParamKind::Word.check(choice).is_err() || !seen.insert(choice.as_str()) {
                    return Err(TemplateError::BadChoice(name.to_string()));
                }
            }
            ParamKind::Choice(choices)
        }
        Some(_) => return Err(TemplateError::BadKind(name.to_string())),
    };
    Ok(Param {
        name: name.to_string(),
        kind,
    })
}

fn segments(template: &str) -> Result<Vec<Segment>, TemplateError> {
    if template.trim().is_empty() {
        return Err(TemplateError::Empty);
    }
    let mut out = Vec::new();
    let mut literal = String::new();
    let mut names = BTreeSet::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                literal.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                literal.push('}');
            }
            '}' => return Err(TemplateError::UnmatchedClose),
            '{' => {
                let mut inner = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some('{') | None => return Err(TemplateError::Unclosed),
                        Some(c) => inner.push(c),
                    }
                }
                let param = placeholder(&inner)?;
                if !names.insert(param.name.clone()) {
                    return Err(TemplateError::Duplicate(param.name));
                }
                if names.len() > MAX_PARAMS {
                    return Err(TemplateError::TooMany);
                }
                if !literal.is_empty() {
                    out.push(Segment::Literal(std::mem::take(&mut literal)));
                }
                out.push(Segment::Param(param));
            }
            c => literal.push(c),
        }
    }
    if !literal.is_empty() {
        out.push(Segment::Literal(literal));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn param(name: &str, kind: ParamKind) -> Param {
        Param {
            name: name.to_string(),
            kind,
        }
    }

    const ATTACKS: &[&str] = &[
        "; rm -rf /",
        "$(id)",
        "`id`",
        "'",
        "it's",
        "\"",
        "a\nb",
        "a\rb",
        "a\0b",
        "a\tb",
        "x && id",
        "x | id",
        "x > /tmp/f",
        "-rf",
        "--help",
        "../etc",
        "a/../../etc/passwd",
        "..",
        "héllo",
        "日本",
        "$HOME",
        "*",
        "a b",
        "",
        "'; id; echo '",
        "'\\''",
    ];

    #[test]
    fn parses_every_kind() {
        let params =
            parse("cmd {a} {b:number} {c:path} {d:text} {e:on|off|auto} {{x}} }}").unwrap();
        assert_eq!(
            params,
            vec![
                param("a", ParamKind::Word),
                param("b", ParamKind::Number),
                param("c", ParamKind::Path),
                param("d", ParamKind::Text),
                param(
                    "e",
                    ParamKind::Choice(vec!["on".into(), "off".into(), "auto".into()])
                ),
            ]
        );
        assert_eq!(parse("uptime").unwrap(), vec![]);
    }

    #[test]
    fn rejects_bad_templates() {
        assert_eq!(parse(""), Err(TemplateError::Empty));
        assert_eq!(parse("  \t "), Err(TemplateError::Empty));
        assert_eq!(parse("echo {a"), Err(TemplateError::Unclosed));
        assert_eq!(parse("echo {a{b}}"), Err(TemplateError::Unclosed));
        assert_eq!(parse("echo a}"), Err(TemplateError::UnmatchedClose));
        assert_eq!(parse("echo {}"), Err(TemplateError::BadName));
        assert_eq!(parse("echo {A}"), Err(TemplateError::BadName));
        assert_eq!(parse("echo {1a}"), Err(TemplateError::BadName));
        assert_eq!(parse("echo {a-b}"), Err(TemplateError::BadName));
        assert_eq!(
            parse(&format!("{{a{}}}", "b".repeat(32))),
            Err(TemplateError::BadName)
        );
        assert!(parse(&format!("{{a{}}}", "b".repeat(31))).is_ok());
        assert_eq!(parse("{a:float}"), Err(TemplateError::BadKind("a".into())));
        assert_eq!(parse("{a:x|}"), Err(TemplateError::BadChoice("a".into())));
        assert_eq!(parse("{a:x|x}"), Err(TemplateError::BadChoice("a".into())));
        assert_eq!(
            parse("{a:x|$(id)}"),
            Err(TemplateError::BadChoice("a".into()))
        );
        assert_eq!(parse("{a:x|-y}"), Err(TemplateError::BadChoice("a".into())));
        assert_eq!(parse("{a} {a}"), Err(TemplateError::Duplicate("a".into())));
        assert_eq!(
            parse("{a} {a:number}"),
            Err(TemplateError::Duplicate("a".into()))
        );
        let eight = "{a}{b}{c}{d}{e}{f}{g}{h}";
        assert_eq!(parse(eight).unwrap().len(), 8);
        assert_eq!(parse(&format!("{eight}{{i}}")), Err(TemplateError::TooMany));
    }

    #[test]
    fn renders_quoted_values() {
        let t = "journalctl -u {unit} -n {lines:number} {mode:short|cat} -- {path:path} {msg:text}";
        let out = render(
            t,
            &values(&[
                ("unit", "nginx.service"),
                ("lines", "50"),
                ("mode", "cat"),
                ("path", "/var/log/x.log"),
                ("msg", "it's here"),
            ]),
        )
        .unwrap();
        assert_eq!(
            out,
            "journalctl -u 'nginx.service' -n '50' 'cat' -- '/var/log/x.log' 'it'\\''s here'"
        );
        assert_eq!(
            render("{{a}} {b}", &values(&[("b", "x")])).unwrap(),
            "{a} 'x'"
        );
        assert_eq!(render("uptime", &values(&[])).unwrap(), "uptime");
    }

    #[test]
    fn missing_and_unknown_values() {
        assert_eq!(
            render("echo {a} {b}", &values(&[("a", "x")])),
            Err(TemplateError::Missing("b".into()))
        );
        assert_eq!(
            render("echo {a}", &values(&[("a", "x"), ("zz", "y")])),
            Err(TemplateError::Unknown("zz".into()))
        );
        assert_eq!(
            render("echo {a}", &values(&[("a", "x"), ("$(id)", "y")])),
            Err(TemplateError::BadName)
        );
    }

    #[test]
    fn word_rules() {
        for ok in ["nginx", "a.b_c-d@e:f+g", "x", &"a".repeat(128)] {
            assert!(ParamKind::Word.check(ok).is_ok(), "{ok}");
        }
        assert!(ParamKind::Word.check(&"a".repeat(129)).is_err());
        // `..` is a fine word (only paths forbid it).
        for bad in ATTACKS.iter().filter(|a| **a != "..") {
            assert!(ParamKind::Word.check(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn number_rules() {
        for ok in ["0", "42", "1234567890"] {
            assert!(ParamKind::Number.check(ok).is_ok());
        }
        for bad in ["", "12345678901", "-1", "1.5", "1e3", " 1", "١٢", "0x1"] {
            assert!(ParamKind::Number.check(bad).is_err(), "{bad:?}");
        }
        for bad in ATTACKS {
            assert!(ParamKind::Number.check(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn path_rules() {
        for ok in ["/var/log/syslog", "~/x", "a..b", "./x", "/a/.../b", "x+y@z"] {
            assert!(ParamKind::Path.check(ok).is_ok(), "{ok}");
        }
        assert!(ParamKind::Path.check(&"a".repeat(257)).is_err());
        for bad in ATTACKS {
            assert!(ParamKind::Path.check(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            ParamKind::Path.check("/a/.."),
            Err("must not contain a .. part")
        );
    }

    #[test]
    fn text_rules() {
        for ok in [
            "hello world",
            "; rm -rf /",
            "$(id)",
            "`id`",
            "'",
            "\"",
            "日本 é",
            "-x",
        ] {
            assert!(ParamKind::Text.check(ok).is_ok(), "{ok:?}");
        }
        for bad in [
            "",
            "a\nb",
            "a\rb",
            "a\0b",
            "a\tb",
            "a\u{1b}[31m",
            "a\u{85}b",
        ] {
            assert!(ParamKind::Text.check(bad).is_err(), "{bad:?}");
        }
        assert!(ParamKind::Text.check(&"é".repeat(512)).is_ok());
        assert!(ParamKind::Text.check(&"é".repeat(513)).is_err());
    }

    #[test]
    fn choice_rules() {
        let kind = ParamKind::Choice(vec!["on".into(), "off".into()]);
        assert!(kind.check("on").is_ok());
        assert!(kind.check("ON").is_err());
        assert!(kind.check("on ").is_err());
        for bad in ATTACKS {
            assert!(kind.check(bad).is_err());
        }
    }

    #[test]
    fn every_attack_is_one_quoted_word_or_refused() {
        let kinds = ["", ":number", ":path", ":text", ":a|b"];
        for kind in kinds {
            let template = format!("echo {{v{kind}}}");
            for attack in ATTACKS {
                match render(&template, &values(&[("v", attack)])) {
                    Ok(out) => {
                        let word = out.strip_prefix("echo ").unwrap();
                        assert_eq!(word, quote(attack));
                        assert_single_quoted_word(word);
                    }
                    Err(TemplateError::Invalid { name, .. }) => assert_eq!(name, "v"),
                    Err(other) => panic!("unexpected {other:?}"),
                }
            }
        }
    }

    /// The word starts and ends with `'` and every `'` inside is part of a `'\''` escape.
    fn assert_single_quoted_word(word: &str) {
        assert!(word.starts_with('\'') && word.ends_with('\'') && word.len() >= 2);
        let inner = &word[1..word.len() - 1];
        let rest = inner.replace("'\\''", "");
        assert!(!rest.contains('\''), "stray quote in {word:?}");
    }

    #[test]
    fn errors_never_show_values() {
        for attack in ATTACKS {
            for kind in ["", ":number", ":path", ":text", ":a|b"] {
                if let Err(e) = render(&format!("x {{v{kind}}}"), &values(&[("v", attack)])) {
                    let text = e.to_string();
                    if attack.len() > 2 {
                        assert!(!text.contains(attack), "{text}");
                    }
                    assert!(text.contains('v'));
                }
            }
        }
    }

    #[test]
    fn describes_kinds() {
        assert_eq!(ParamKind::Number.describe(), "a whole number");
        assert_eq!(
            ParamKind::Choice(vec!["a".into(), "b".into(), "c".into()]).describe(),
            "one of: a, b, c"
        );
        assert!(ParamKind::Word.describe().starts_with("a word"));
        assert!(ParamKind::Path.describe().contains("no .."));
        assert!(ParamKind::Text.describe().contains("quoted"));
    }

    #[test]
    fn quote_basics() {
        assert_eq!(quote(""), "''");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("'"), "''\\'''");
        assert_eq!(
            wrap_for_exec("uptime"),
            "sh -c 'exec 2>&1; sh -c \"$1\"; printf \"\\n[exit status %d]\\n\" $?' sh 'uptime'"
        );
    }

    #[cfg(unix)]
    mod shell {
        use super::*;
        use std::process::Command;

        fn sh(script: &str) -> Vec<u8> {
            let out = Command::new("sh").arg("-c").arg(script).output().unwrap();
            out.stdout
        }

        const SAFE_TEXT: &[&str] = &[
            "; rm -rf /",
            "$(id)",
            "`id`",
            "'",
            "it's",
            "''''",
            "\"",
            "x && id",
            "x | id",
            "x > /tmp/shellf-mcp-test-should-not-exist",
            "-n",
            "--help",
            "../etc",
            "héllo 日本 🙂",
            "$HOME ${PATH} $$ $? !! \\ \\\\",
            "* ? [a] ~",
            "'; echo pwned; '",
            "'\\''",
            "  spaces  ",
        ];

        #[test]
        fn rendered_text_reaches_the_command_exactly() {
            for value in SAFE_TEXT {
                let rendered = render("printf %s {v:text}", &values(&[("v", value)])).unwrap();
                assert_eq!(sh(&rendered), value.as_bytes(), "{value:?}");
            }
            assert!(!std::path::Path::new("/tmp/shellf-mcp-test-should-not-exist").exists());
        }

        #[test]
        fn wrapped_command_survives_the_login_shell() {
            for value in SAFE_TEXT {
                let rendered = render("printf %s {v:text}", &values(&[("v", value)])).unwrap();
                // The outer `sh -c` plays the login shell that receives the exec request.
                let out = sh(&wrap_for_exec(&rendered));
                let expected = format!("{value}\n[exit status 0]\n");
                assert_eq!(out, expected.as_bytes(), "{value:?}");
            }
        }

        #[test]
        fn wrapped_command_reports_status_and_stderr() {
            let out = sh(&wrap_for_exec("echo oops >&2; echo fine; exit 3"));
            assert_eq!(out, b"oops\nfine\n\n[exit status 3]\n");
            // Endings that would break a naive `<cmd>; printf` wrapper.
            for (cmd, status) in [
                ("true;", 0),
                ("echo a # note", 0),
                ("false &", 0),
                ("false", 1),
            ] {
                let out = String::from_utf8(sh(&wrap_for_exec(cmd))).unwrap();
                assert!(
                    out.ends_with(&format!("\n[exit status {status}]\n")),
                    "{cmd}: {out:?}"
                );
            }
        }

        #[test]
        fn other_kinds_round_trip() {
            let cases = [
                ("printf %s {v}", "a.b_c-d@e:f+g"),
                ("printf %s {v:number}", "0042"),
                ("printf %s {v:path}", "~/a b"), // refused below: space is not a path char
                ("printf %s {v:path}", "~/x/y.log"),
                ("printf %s {v:on|off}", "off"),
            ];
            for (template, value) in cases {
                match render(template, &values(&[("v", value)])) {
                    Ok(rendered) => {
                        assert_eq!(sh(&rendered), value.as_bytes());
                        // `~` stays literal because it is quoted.
                    }
                    Err(_) => assert_eq!(value, "~/a b"),
                }
            }
        }
    }
}

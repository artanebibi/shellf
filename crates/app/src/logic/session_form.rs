//! Checks the session form (spec F2) and gives plain-language errors, one per field.
//!
//! A new session needs only host, user and country (M2 acceptance criterion); everything
//! else has a default. Number fields left empty mean "use the app default".

use shellf_core::settings::{FONT_SIZE_RANGE, MAX_SCROLLBACK_LINES};
use shellf_core::{CountryCode, EnvVar, quick_connect};

/// The form's fields that can be wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Host,
    Port,
    User,
    Country,
    Key,
    ConnectTimeout,
    Keepalive,
    Env,
    FontSize,
    Scrollback,
}

/// One wrong field and why, shown under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldError {
    pub field: Field,
    pub message: String,
}

fn err(field: Field, message: &str) -> FieldError {
    FieldError {
        field,
        message: message.to_string(),
    }
}

/// The typed text of the form (borrowed from its fields).
#[derive(Default)]
pub struct FormInput<'a> {
    pub name: &'a str,
    pub host: &'a str,
    pub port: &'a str,
    pub user: &'a str,
    pub country: Option<CountryCode>,
    pub tags: &'a str,
    pub connect_timeout: &'a str,
    pub keepalive: &'a str,
    pub env: &'a str,
    pub font_size: &'a str,
    pub scrollback: &'a str,
}

/// A form that passed the checks. Machine data: `Debug` hides it.
#[derive(Clone, PartialEq)]
pub struct Checked {
    /// The host when the name was left empty.
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub country: CountryCode,
    pub tags: Vec<String>,
    pub connect_timeout_secs: Option<u32>,
    pub keepalive_secs: Option<u32>,
    pub env: Vec<EnvVar>,
    pub font_size: Option<f32>,
    pub scrollback_lines: Option<u32>,
}

impl std::fmt::Debug for Checked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Checked([masked])")
    }
}

/// Checks every field; returns all errors at once so each shows under its field.
pub fn check(input: &FormInput<'_>) -> Result<Checked, Vec<FieldError>> {
    let mut errors = Vec::new();
    let target = check_target(input.host, input.port, input.user);
    if let Err(e) = &target {
        errors.push(e.clone());
    }
    let country = input.country;
    if country.is_none() {
        errors.push(err(
            Field::Country,
            "Choose the country the server is in. Type a few letters to find it.",
        ));
    }
    let connect_timeout_secs = number(
        input.connect_timeout,
        1,
        300,
        Field::ConnectTimeout,
        "The connect timeout must be a number of seconds from 1 to 300.",
        &mut errors,
    );
    let keepalive_secs = number(
        input.keepalive,
        0,
        3600,
        Field::Keepalive,
        "The keepalive must be a number of seconds from 0 (off) to 3600.",
        &mut errors,
    );
    let scrollback_lines = number(
        input.scrollback,
        0,
        MAX_SCROLLBACK_LINES,
        Field::Scrollback,
        &format!("Scrollback must be a number of lines from 0 to {MAX_SCROLLBACK_LINES}."),
        &mut errors,
    );
    let font_size = match input.font_size.trim() {
        "" => None,
        text => match text.replace(',', ".").parse::<f32>() {
            Ok(v) if v.is_finite() && (FONT_SIZE_RANGE.0..=FONT_SIZE_RANGE.1).contains(&v) => {
                Some(v)
            }
            _ => {
                errors.push(err(
                    Field::FontSize,
                    &format!(
                        "The font size must be a number from {} to {}.",
                        FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1
                    ),
                ));
                None
            }
        },
    };
    let env = match parse_env(input.env) {
        Ok(env) => env,
        Err(e) => {
            errors.push(e);
            Vec::new()
        }
    };
    match (target, country) {
        (Ok((host, port, user)), Some(country)) if errors.is_empty() => {
            let name = match input.name.trim() {
                "" => host.clone(),
                name => name.to_string(),
            };
            Ok(Checked {
                name,
                host,
                port,
                user,
                country,
                tags: parse_tags(input.tags),
                connect_timeout_secs,
                keepalive_secs,
                env,
                font_size,
                scrollback_lines,
            })
        }
        _ => Err(errors),
    }
}

fn number(
    text: &str,
    min: u32,
    max: u32,
    field: Field,
    message: &str,
    errors: &mut Vec<FieldError>,
) -> Option<u32> {
    match text.trim() {
        "" => None,
        text => match text.parse::<u32>() {
            Ok(v) if (min..=max).contains(&v) => Some(v),
            _ => {
                errors.push(err(field, message));
                None
            }
        },
    }
}

/// Host, port and user (also used for quick connect's "save it").
pub fn check_target(
    host: &str,
    port: &str,
    user: &str,
) -> Result<(String, u16, String), FieldError> {
    let host = host.trim();
    if host.is_empty() {
        return Err(err(
            Field::Host,
            "Type a host name or address, for example web-01 or 10.0.1.21.",
        ));
    }
    if host.contains('@') {
        return Err(err(
            Field::Host,
            "Type the user name in its own field, not in the host.",
        ));
    }
    // Reuse the quick connect parser for the host rules (no user, no port here).
    let parsed = quick_connect::parse(host.trim_matches(['[', ']'])).map_err(|e| FieldError {
        field: Field::Host,
        message: sentence(&e.to_string()),
    })?;
    let port = match port.trim() {
        "" => 22,
        text => match text.parse::<u16>() {
            Ok(p) if p > 0 => p,
            _ => {
                return Err(err(
                    Field::Port,
                    "The port must be a number from 1 to 65535.",
                ));
            }
        },
    };
    let user = user.trim();
    if user.is_empty() {
        return Err(err(Field::User, "Type the user name to log in as."));
    }
    if user.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(err(Field::User, "A user name cannot contain spaces."));
    }
    Ok((parsed.host, port, user.to_string()))
}

/// Tags typed as `web, prod`: trimmed, empty ones dropped, duplicates (any case) removed.
pub fn parse_tags(text: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for tag in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        if !tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
            tags.push(tag.to_string());
        }
    }
    tags
}

pub fn tags_text(tags: &[String]) -> String {
    tags.join(", ")
}

/// Environment variables typed as `LANG=en_US.UTF-8; EDITOR=vim`.
pub fn parse_env(text: &str) -> Result<Vec<EnvVar>, FieldError> {
    let mut out = Vec::new();
    for part in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let Some((name, value)) = part.split_once('=') else {
            return Err(err(
                Field::Env,
                "Write each variable as NAME=value, separated by ; (for example LANG=C.UTF-8).",
            ));
        };
        let name = name.trim();
        let valid = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err(err(
                Field::Env,
                "A variable name uses only letters, digits and _, and does not start with a digit.",
            ));
        }
        out.push(EnvVar {
            name: name.to_string(),
            value: value.trim().to_string(),
        });
    }
    Ok(out)
}

pub fn env_text(env: &[EnvVar]) -> String {
    env.iter()
        .map(|v| format!("{}={}", v.name, v.value))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Turns a lower-case error phrase into a sentence: capital letter and full stop.
pub fn sentence(text: &str) -> String {
    let mut chars = text.trim().chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().chain(chars).collect();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn de() -> Option<CountryCode> {
        CountryCode::parse("DE").ok()
    }

    #[test]
    fn host_user_and_country_are_enough() {
        let checked = check(&FormInput {
            host: " web-01 ",
            user: "deploy",
            country: de(),
            ..Default::default()
        })
        .expect("valid");
        assert_eq!(checked.name, "web-01");
        assert_eq!(checked.port, 22);
        assert!(checked.tags.is_empty() && checked.env.is_empty());
        assert_eq!(checked.connect_timeout_secs, None);
        assert_eq!(checked.font_size, None);
    }

    #[test]
    fn every_error_is_reported_at_once() {
        let errors = check(&FormInput {
            host: "",
            user: "deploy",
            connect_timeout: "0",
            keepalive: "x",
            font_size: "100",
            scrollback: "-1",
            env: "no equals",
            ..Default::default()
        })
        .expect_err("invalid");
        let fields: Vec<Field> = errors.iter().map(|e| e.field).collect();
        assert_eq!(
            fields,
            [
                Field::Host,
                Field::Country,
                Field::ConnectTimeout,
                Field::Keepalive,
                Field::Scrollback,
                Field::FontSize,
                Field::Env
            ]
        );
        assert!(errors.iter().all(|e| e.message.ends_with('.')));
    }

    #[test]
    fn advanced_values() {
        let checked = check(&FormInput {
            name: "Web",
            host: "[2001:db8::1]",
            port: "2222",
            user: "root",
            country: de(),
            tags: "web, prod ,, Web",
            connect_timeout: "20",
            keepalive: "0",
            env: "LANG=C.UTF-8; _X = a b ",
            font_size: "12,5",
            scrollback: "5000",
        })
        .expect("valid");
        assert_eq!(checked.host, "2001:db8::1");
        assert_eq!(checked.tags, ["web", "prod"]);
        assert_eq!(checked.keepalive_secs, Some(0));
        assert_eq!(checked.font_size, Some(12.5));
        assert_eq!(checked.env.len(), 2);
        assert_eq!(checked.env[1].name, "_X");
        assert_eq!(checked.env[1].value, "a b");
        assert_eq!(env_text(&checked.env), "LANG=C.UTF-8; _X=a b");
        assert_eq!(tags_text(&checked.tags), "web, prod");
        assert!(!format!("{checked:?}").contains("2001"));
    }

    #[test]
    fn target_errors() {
        assert_eq!(
            check_target("a@b", "", "u").map_err(|e| e.field),
            Err(Field::Host)
        );
        assert_eq!(
            check_target("bad host", "", "u").map_err(|e| e.field),
            Err(Field::Host)
        );
        assert_eq!(
            check_target("h", "70000", "u").map_err(|e| e.field),
            Err(Field::Port)
        );
        assert_eq!(
            check_target("h", "0", "u").map_err(|e| e.field),
            Err(Field::Port)
        );
        assert_eq!(
            check_target("h", "", " ").map_err(|e| e.field),
            Err(Field::User)
        );
        assert_eq!(
            check_target("h", "", "a b").map_err(|e| e.field),
            Err(Field::User)
        );
        assert!(parse_env("1A=x").is_err());
        assert!(parse_env("A-B=x").is_err());
    }

    #[test]
    fn sentences() {
        assert_eq!(
            sentence("the port must be a number"),
            "The port must be a number."
        );
        assert_eq!(sentence("Done."), "Done.");
        assert_eq!(sentence(""), "");
    }
}

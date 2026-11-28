//! Checks the session form (spec F2) and gives plain-language errors, one per field.
//!
//! A new session needs only host, user and country (M2 acceptance criterion); everything
//! else has a default. Number fields left empty mean "use the app default".

use shellf_core::settings::{FONT_SIZE_RANGE, MAX_SCROLLBACK_LINES};
use shellf_core::{CountryCode, EnvVar, Location, StatusOptions, quick_connect};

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
    ProxyHost,
    ProxyPort,
    StatusInterval,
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
    pub status_interval: &'a str,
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
    pub status_interval_secs: Option<u32>,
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
    let status_interval_secs = number(
        input.status_interval,
        StatusOptions::MIN_INTERVAL,
        StatusOptions::MAX_INTERVAL,
        Field::StatusInterval,
        &format!(
            "The check interval must be a number of seconds from {} to {}.",
            StatusOptions::MIN_INTERVAL,
            StatusOptions::MAX_INTERVAL
        ),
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
                status_interval_secs,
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

/// Checks the proxy fields: `None` when no proxy is chosen. An empty port means the usual
/// one for the kind (8080 for HTTP, 1080 for SOCKS).
pub fn check_proxy(
    kind: Option<shellf_core::ProxyType>,
    host: &str,
    port: &str,
) -> Result<Option<(String, u16)>, FieldError> {
    let Some(kind) = kind else {
        return Ok(None);
    };
    let host = host.trim();
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(err(
            Field::ProxyHost,
            "Type the proxy's name or IP address, for example proxy.example.com.",
        ));
    }
    let port = match port.trim() {
        "" if kind == shellf_core::ProxyType::Http => 8080,
        "" => 1080,
        text => match text.parse::<u16>() {
            Ok(p) if p > 0 => p,
            _ => {
                return Err(err(
                    Field::ProxyPort,
                    "The proxy port must be a number from 1 to 65535.",
                ));
            }
        },
    };
    Ok(Some((host.to_string(), port)))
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

/// The saved location: the country and city from the form. When both are unchanged, what
/// the form does not show (the GeoNames id if the picker has none, the coordinates of a
/// custom place) is kept.
pub fn merge_location(
    old: Option<Location>,
    country: CountryCode,
    city: Option<(String, Option<u32>)>,
) -> Location {
    let mut location = Location::country(country);
    if let Some((name, geonames_id)) = city {
        location.city = Some(name);
        location.geonames_id = geonames_id;
    }
    if let Some(old) = old
        && old.country == location.country
        && old.city == location.city
    {
        location.geonames_id = location.geonames_id.or(old.geonames_id);
        location.coordinates = old.coordinates;
    }
    location
}

/// Private key files are small; anything bigger is refused before it is read.
pub const MAX_KEY_FILE: u64 = 64 * 1024;

/// Reads a key file, refusing one over [`MAX_KEY_FILE`] before reading it.
pub fn read_key_file(path: &std::path::Path) -> Result<zeroize::Zeroizing<Vec<u8>>, String> {
    use std::io::Read;
    let unreadable = |_| "That file could not be read.".to_string();
    let file = std::fs::File::open(path).map_err(unreadable)?;
    let len = file.metadata().map_err(unreadable)?.len();
    if len > MAX_KEY_FILE {
        return Err("This file is too big to be a private key (over 64 KB).".to_string());
    }
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    // Never more than the limit, even if the file grew meanwhile.
    file.take(MAX_KEY_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() as u64 > MAX_KEY_FILE {
        return Err("This file is too big to be a private key (over 64 KB).".to_string());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_fields() {
        use shellf_core::ProxyType;
        assert_eq!(check_proxy(None, "", "x"), Ok(None));
        assert_eq!(
            check_proxy(Some(ProxyType::Http), " p.example ", ""),
            Ok(Some(("p.example".into(), 8080)))
        );
        assert_eq!(
            check_proxy(Some(ProxyType::Socks5), "10.0.0.1", ""),
            Ok(Some(("10.0.0.1".into(), 1080)))
        );
        assert_eq!(
            check_proxy(Some(ProxyType::Socks4), "p", "3128"),
            Ok(Some(("p".into(), 3128)))
        );
        assert_eq!(
            check_proxy(Some(ProxyType::Socks5), "", "")
                .unwrap_err()
                .field,
            Field::ProxyHost
        );
        assert_eq!(
            check_proxy(Some(ProxyType::Socks5), "p", "0")
                .unwrap_err()
                .field,
            Field::ProxyPort
        );
    }

    #[test]
    fn an_edit_keeps_what_the_form_does_not_show() {
        let de = CountryCode::parse("DE").expect("DE");
        let fr = CountryCode::parse("FR").expect("FR");
        let mut old = Location::country(de);
        old.city = Some("Ulm".into());
        old.geonames_id = Some(7);
        old.coordinates = Some(shellf_core::Coordinates {
            lat: 48.4,
            lon: 10.0,
        });
        // Same city, the picker knows no id: id and coordinates stay.
        let kept = merge_location(Some(old.clone()), de, Some(("Ulm".into(), None)));
        assert_eq!(kept.geonames_id, Some(7));
        assert!(kept.coordinates.is_some());
        // Another city: the old ones would be wrong.
        let moved = merge_location(Some(old.clone()), de, Some(("Bonn".into(), Some(9))));
        assert_eq!(moved.geonames_id, Some(9));
        assert!(moved.coordinates.is_none());
        let other_country = merge_location(Some(old), fr, Some(("Ulm".into(), None)));
        assert!(other_country.coordinates.is_none());
        assert_eq!(other_country.geonames_id, None);
        let new = merge_location(None, de, None);
        assert_eq!(new.city, None);
    }

    #[test]
    fn a_key_file_over_64_kib_is_refused() {
        let dir = std::env::temp_dir().join(format!("shellf-keyfile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let small = dir.join("small");
        let big = dir.join("big");
        std::fs::write(&small, b"key").expect("write");
        std::fs::write(&big, vec![b'a'; MAX_KEY_FILE as usize + 1]).expect("write");
        assert_eq!(read_key_file(&small).expect("small").as_slice(), b"key");
        let refused = read_key_file(&big).expect_err("too big");
        assert!(refused.contains("too big"), "{refused}");
        assert!(read_key_file(&dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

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
            status_interval: "5",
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
                Field::StatusInterval,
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
            status_interval: "120",
        })
        .expect("valid");
        assert_eq!(checked.host, "2001:db8::1");
        assert_eq!(checked.tags, ["web", "prod"]);
        assert_eq!(checked.keepalive_secs, Some(0));
        assert_eq!(checked.status_interval_secs, Some(120));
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

//! OpenSSH client config (`~/.ssh/config`): one session per concrete `Host` alias.
//!
//! Follows OpenSSH's rules for the keywords shellf reads: keywords ignore case, `key value`
//! or `key=value`, double quotes group words, and for each alias the first value found in
//! file order wins, including values from wildcard blocks such as `Host *`. `Match` blocks
//! and `Include` lines are reported as skipped.

use shellf_core::SessionId;

use crate::{Builder, Import, Paths, SkipReason, Target, key_auth};

struct Block {
    /// `None`: the lines before the first `Host`, which apply to every host.
    patterns: Option<Vec<String>>,
    is_match: bool,
    settings: Vec<(String, Vec<String>)>,
}

/// Parses an ssh config text.
pub fn parse(text: &str, paths: Paths<'_>) -> Import {
    let mut builder = Builder::default();
    let mut blocks = vec![Block {
        patterns: None,
        is_match: false,
        settings: Vec::new(),
    }];
    for line in text.lines() {
        let Some((keyword, args)) = split_line(line) else {
            continue;
        };
        match keyword.as_str() {
            "host" => blocks.push(Block {
                patterns: Some(args),
                is_match: false,
                settings: Vec::new(),
            }),
            "match" => {
                builder.skip(line.trim(), SkipReason::Match);
                blocks.push(Block {
                    patterns: None,
                    is_match: true,
                    settings: Vec::new(),
                });
            }
            "include" => builder.skip(line.trim(), SkipReason::Include),
            _ => {
                if let Some(block) = blocks.last_mut() {
                    block.settings.push((keyword, args));
                }
            }
        }
    }

    let mut aliases: Vec<&str> = Vec::new();
    for block in &blocks {
        for pattern in block.patterns.iter().flatten() {
            if !pattern.contains(['*', '?', '!']) && !aliases.contains(&pattern.as_str()) {
                aliases.push(pattern);
            }
        }
    }

    // First pass: a session per alias. Second pass: jump hosts, which may name aliases.
    let mut jumps: Vec<(SessionId, String)> = Vec::new();
    let mut alias_ids: Vec<(&str, SessionId)> = Vec::new();
    for alias in aliases {
        let get = |key: &str| first_value(&blocks, alias, key);
        let host = get("hostname").map_or_else(|| alias.to_owned(), |h| h.replace("%h", alias));
        let port = match get("port").map(|p| p.parse::<u16>()) {
            None => 22,
            Some(Ok(port)) if port > 0 => port,
            Some(_) => {
                builder.skip(alias, SkipReason::Unreadable);
                continue;
            }
        };
        let target = Target {
            user: get("user").unwrap_or_default().to_owned(),
            host,
            port,
        };
        let key = get("identityfile")
            .filter(|k| !k.eq_ignore_ascii_case("none"))
            .map(|k| paths.expand(k));
        let id = builder.session(alias, &target, key_auth(key), None).id;
        alias_ids.push((alias, id));
        if let Some(jump) = get("proxyjump").filter(|j| !j.eq_ignore_ascii_case("none")) {
            jumps.push((id, jump.to_owned()));
        }
    }
    for (id, jump) in jumps {
        let mut hops = Vec::new();
        for hop in jump.split(',') {
            let hop = hop.trim().trim_start_matches("ssh://");
            if let Some((_, alias_id)) = alias_ids.iter().find(|(a, _)| *a == hop) {
                hops.push(*alias_id);
            } else if let Some(target) = Target::parse(hop, 22) {
                hops.push(builder.jump(&target));
            }
        }
        if let Some(s) = builder
            .import
            .sessions
            .iter_mut()
            .find(|s| s.session.id == id)
        {
            s.session.network.jump = hops;
        }
    }
    builder.finish()
}

/// The first value of `key` (lower case) that applies to `alias`, in file order.
fn first_value<'a>(blocks: &'a [Block], alias: &str, key: &str) -> Option<&'a str> {
    blocks
        .iter()
        .filter(|b| !b.is_match)
        .filter(|b| b.patterns.as_ref().is_none_or(|p| host_matches(p, alias)))
        .flat_map(|b| &b.settings)
        .find(|(k, _)| k == key)
        .and_then(|(_, args)| args.first())
        .map(String::as_str)
}

/// OpenSSH `Host` matching: some positive pattern matches and no `!pattern` does.
fn host_matches(patterns: &[String], alias: &str) -> bool {
    let mut positive = false;
    for pattern in patterns {
        if let Some(negated) = pattern.strip_prefix('!') {
            if glob(negated, alias) {
                return false;
            }
        } else if glob(pattern, alias) {
            positive = true;
        }
    }
    positive
}

/// `*` and `?` wildcards, ignoring ASCII case like OpenSSH.
fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Splits a line into its lower-case keyword and arguments; `None` for blank and comment
/// lines.
fn split_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let keyword = line[..end].to_ascii_lowercase();
    let rest = line[end..].trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut has_word = false;
    for c in rest.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                has_word = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has_word {
                    args.push(std::mem::take(&mut current));
                    has_word = false;
                }
            }
            c => {
                current.push(c);
                has_word = true;
            }
        }
    }
    if has_word {
        args.push(current);
    }
    Some((keyword, args))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use shellf_core::{Auth, KeyRef};

    use super::*;
    use crate::Missing;

    const FIXTURE: &str = r#"
# Global defaults
ServerAliveInterval 30

Host web1 web2
    HostName %h.example.org
    User deploy
    IdentityFile ~/.ssh/deploy_ed25519

Host db
    Hostname=10.0.0.5
    Port 2222
    ProxyJump bastion

Host bastion
    HostName bastion.example.org
    User "jump user"

Host legacy
    HostName old.example.org
    ProxyJump admin@gw1:2200,gw2

Match host *.internal
    User nobody

Include conf.d/*

Host !web2 *
    User fallback
    IdentityFile ~/.ssh/id_rsa
"#;

    fn fixture() -> Import {
        parse(
            FIXTURE,
            Paths {
                home: Some(Path::new("/home/me")),
            },
        )
    }

    fn by_name<'a>(import: &'a Import, name: &str) -> &'a shellf_core::Session {
        &import
            .sessions
            .iter()
            .find(|s| s.session.name == name)
            .unwrap()
            .session
    }

    #[test]
    fn hosts_get_their_own_and_wildcard_settings() {
        let import = fixture();
        let web1 = by_name(&import, "web1");
        assert_eq!(web1.host, "web1.example.org");
        assert_eq!(web1.user, "deploy");
        assert_eq!(web1.port, 22);
        assert_eq!(
            web1.auth,
            Auth::Key {
                key: KeyRef::File("/home/me/.ssh/deploy_ed25519".into()),
                use_agent: false,
                passphrase: None,
            }
        );
        assert_eq!(by_name(&import, "web2").host, "web2.example.org");
        let db = by_name(&import, "db");
        assert_eq!((db.host.as_str(), db.port), ("10.0.0.5", 2222));
        // From `Host !web2 *`, which comes later in the file.
        assert_eq!(db.user, "fallback");
        assert_eq!(by_name(&import, "bastion").user, "jump user");
        assert!(import.folders.is_empty());
        assert!(
            import
                .sessions
                .iter()
                .all(|s| s.missing.contains(&Missing::Country))
        );
    }

    #[test]
    fn proxy_jump_links_aliases_and_new_jump_sessions() {
        let import = fixture();
        let bastion = by_name(&import, "bastion").id;
        assert_eq!(by_name(&import, "db").network.jump, vec![bastion]);
        let legacy = by_name(&import, "legacy");
        let gw1 = by_name(&import, "admin@gw1");
        assert_eq!(
            (gw1.host.as_str(), gw1.port, gw1.user.as_str()),
            ("gw1", 2200, "admin")
        );
        let gw2 = by_name(&import, "gw2");
        assert_eq!(legacy.network.jump, vec![gw1.id, gw2.id]);
        let gw2_missing = &import
            .sessions
            .iter()
            .find(|s| s.session.id == gw2.id)
            .unwrap()
            .missing;
        assert_eq!(gw2_missing, &vec![Missing::Country, Missing::User]);
    }

    #[test]
    fn match_and_include_are_reported() {
        let import = fixture();
        let reasons: Vec<_> = import.skipped.iter().map(|s| s.reason).collect();
        assert_eq!(reasons, vec![SkipReason::Match, SkipReason::Include]);
        // Five aliases plus two new jump hosts.
        assert_eq!(import.sessions.len(), 7);
    }

    #[test]
    fn bad_port_is_skipped_and_glob_works() {
        let import = parse("Host x\n Port nope\n", Paths::default());
        assert!(import.sessions.is_empty());
        assert_eq!(import.skipped[0].reason, SkipReason::Unreadable);
        assert!(glob("*.example.?rg", "a.EXAMPLE.org"));
        assert!(!glob("a*b", "ac"));
        assert!(glob("*", ""));
    }
}

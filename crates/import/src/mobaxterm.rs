//! MobaXterm `.mxtsessions` export (an INI file). Each `[Bookmarks…]` section holds one
//! folder: `SubRep=` is its path (`Production\Web`, empty for the top level) and every
//! other line is `name=#type#settings`. SSH sessions have type `109`; their settings are
//! `%`-separated, read here by position (decision 160):
//!
//! | index | field |
//! |---|---|
//! | 1 | host |
//! | 2 | port |
//! | 3 | user |
//! | 7 | command run after login |
//! | 8, 9, 10 | SSH gateway (jump host) host, port, user |
//! | 14 | private key file |

use crate::{Builder, Import, Paths, SkipReason, Target, key_auth};

/// MobaXterm's session type number for SSH.
const SSH_TYPE: &str = "109";

/// Parses the text of a `.mxtsessions` file.
pub fn parse(text: &str, paths: Paths<'_>) -> Import {
    let mut builder = Builder::default();
    let mut in_bookmarks = false;
    let mut folder = None;
    for line in text.lines() {
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            in_bookmarks = line.to_ascii_lowercase().starts_with("[bookmarks");
            folder = None;
            continue;
        }
        if !in_bookmarks {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            builder.skip(line, SkipReason::Unreadable);
            continue;
        };
        match key {
            "SubRep" => {
                let path: Vec<&str> = value.split('\\').collect();
                folder = builder.folder(&path);
            }
            "ImgNum" => {}
            name => session(&mut builder, &decode(name), value, folder, paths),
        }
    }
    builder.finish()
}

fn session(
    builder: &mut Builder,
    name: &str,
    value: &str,
    folder: Option<shellf_core::FolderId>,
    paths: Paths<'_>,
) {
    // `#109#0%host%22%user%…#MobaFont%…#…`: type, then settings, then look and the rest.
    let mut parts = value.split('#');
    let (Some(""), Some(kind), Some(settings)) = (parts.next(), parts.next(), parts.next()) else {
        builder.skip(name, SkipReason::Unreadable);
        return;
    };
    if kind != SSH_TYPE {
        builder.skip(name, SkipReason::NotSsh);
        return;
    }
    let fields: Vec<String> = settings.split('%').map(decode).collect();
    let field = |i: usize| fields.get(i).map_or("", |f| f.trim());
    if field(1).is_empty() {
        builder.skip(name, SkipReason::NoHost);
        return;
    }
    let Some(port) = parse_port(field(2)) else {
        builder.skip(name, SkipReason::Unreadable);
        return;
    };
    let target = Target {
        user: field(3).to_owned(),
        host: field(1).to_owned(),
        port,
    };
    let key = Some(field(14))
        .filter(|k| !k.is_empty())
        .map(|k| paths.expand(k));
    let jump = (!field(8).is_empty()).then(|| Target {
        user: field(10).to_owned(),
        host: field(8).to_owned(),
        port: parse_port(field(9)).unwrap_or(22),
    });
    let command = field(7).to_owned();

    let jump_id = jump.map(|j| builder.jump(&j));
    let session = builder.session(name, &target, key_auth(key), folder);
    if !command.is_empty() {
        session.on_login.command = Some(command);
    }
    session.network.jump.extend(jump_id);
}

fn parse_port(text: &str) -> Option<u16> {
    match text {
        "" => Some(22),
        port => port.parse().ok().filter(|&p| p > 0),
    }
}

/// MobaXterm's escapes for characters its format reserves.
fn decode(text: &str) -> String {
    text.replace("__DIEZE__", "#")
        .replace("__PERCENT__", "%")
        .replace("__PTVIRG__", ";")
        .replace("__DBLQUO__", "\"")
        .replace("__PIPE__", "|")
        .replace("__EGAL__", "=")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use shellf_core::{Auth, KeyRef};

    use super::*;
    use crate::Missing;

    const FIXTURE: &str = "\u{feff}[Bookmarks]
SubRep=
ImgNum=42
Top box=#109#0%10.0.0.1%22%root%%-1%-1%%%22%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#MobaFont%10%0%0%0%15%236,236,236%30,30,30%180,180,180%0%-1%0%%xterm%-1%-1%_Std_Colors_0_%80%24%0%1%-1%<none>%%0#0# #-1

[Bookmarks_1]
SubRep=Production\\Web
ImgNum=41
web__DIEZE__1=#109#0%web1.example.org%2222%deploy%%-1%-1%uptime%bastion.example.org%22%jump%0%0%0%_ProfileDir_\\.ssh\\id_ed25519%%-1%0%0%0%%1080%%0%0%1#MobaFont%10#0# #-1
desktop=#91#4%winbox%3389%%-1%0%0%0%-1%0%0%-1#MobaFont%10#0# #-1

[Bookmarks_2]
SubRep=Production
ImgNum=41
db=#109#0%db.example.org%%%%-1%-1%%bastion.example.org%22%jump%0%0%0%%%-1#MobaFont#0# #-1
broken=#109#0%%22%x
";

    fn fixture() -> Import {
        parse(
            FIXTURE,
            Paths {
                home: Some(Path::new("C:\\Users\\me")),
            },
        )
    }

    #[test]
    fn folders_are_kept() {
        let import = fixture();
        let names: Vec<_> = import.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["Production", "Web"]);
        assert_eq!(import.folders[1].parent, Some(import.folders[0].id));
        let web = &import
            .sessions
            .iter()
            .find(|s| s.session.name == "web#1")
            .unwrap()
            .session;
        assert_eq!(web.folder, Some(import.folders[1].id));
        let db = &import
            .sessions
            .iter()
            .find(|s| s.session.name == "db")
            .unwrap()
            .session;
        assert_eq!(db.folder, Some(import.folders[0].id));
        let top = &import.sessions[0].session;
        assert_eq!(top.name, "Top box");
        assert_eq!(top.folder, None);
    }

    #[test]
    fn ssh_fields_are_read() {
        let import = fixture();
        let top = &import.sessions[0];
        assert_eq!(
            (
                top.session.host.as_str(),
                top.session.port,
                top.session.user.as_str()
            ),
            ("10.0.0.1", 22, "root")
        );
        assert_eq!(top.session.auth, Auth::Auto);
        assert_eq!(top.missing, vec![Missing::Country]);

        let web = &import
            .sessions
            .iter()
            .find(|s| s.session.name == "web#1")
            .unwrap()
            .session;
        assert_eq!((web.host.as_str(), web.port), ("web1.example.org", 2222));
        assert_eq!(web.on_login.command.as_deref(), Some("uptime"));
        let Auth::Key {
            key: KeyRef::File(path),
            ..
        } = &web.auth
        else {
            panic!("expected a key file");
        };
        assert!(path.starts_with(Path::new("C:\\Users\\me")));
        assert!(path.to_string_lossy().ends_with("id_ed25519"));
    }

    #[test]
    fn gateways_become_shared_jump_sessions() {
        let import = fixture();
        let jump = import
            .sessions
            .iter()
            .find(|s| s.session.host == "bastion.example.org")
            .unwrap();
        assert_eq!(jump.session.user, "jump");
        let users: Vec<_> = import
            .sessions
            .iter()
            .filter(|s| s.session.network.jump == vec![jump.session.id])
            .map(|s| s.session.name.as_str())
            .collect();
        assert_eq!(users, vec!["web#1", "db"]);
        let db = import
            .sessions
            .iter()
            .find(|s| s.session.name == "db")
            .unwrap();
        assert_eq!(db.missing, vec![Missing::Country, Missing::User]);
    }

    #[test]
    fn non_ssh_and_broken_entries_are_skipped() {
        let import = fixture();
        let skipped: Vec<_> = import
            .skipped
            .iter()
            .map(|s| (s.name.as_str(), s.reason))
            .collect();
        assert_eq!(
            skipped,
            vec![
                ("desktop", SkipReason::NotSsh),
                ("broken", SkipReason::NoHost)
            ]
        );
        assert_eq!(import.sessions.len(), 4);
        assert!(!format!("{:?}", import.skipped).contains("desktop"));
    }
}

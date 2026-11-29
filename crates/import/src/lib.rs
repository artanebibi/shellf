//! `shellf-import`: session import (spec F10). Pure parsers, no file or registry access:
//!
//! - [`mobaxterm::parse`]: a MobaXterm `.mxtsessions` export, keeping its folders.
//! - [`ssh_config::parse`]: an OpenSSH `~/.ssh/config` (Host, HostName, User, Port,
//!   IdentityFile, ProxyJump).
//! - [`putty::parse`]: PuTTY sessions as registry key/value data. The registry read itself
//!   is `shellf_win::registry::putty_sessions` (Windows only); the UI converts its values
//!   into [`putty::PuttySession`].
//!
//! Imports know no country, which shellf requires (spec F1): every imported session gets the
//! placeholder [`unknown_country`] and lists [`Missing::Country`], so the UI asks before
//! saving. Jump hosts become their own sessions, linked by id.

pub mod mobaxterm;
pub mod putty;
pub mod ssh_config;

use std::fmt;
use std::path::{Path, PathBuf};

use shellf_core::{Auth, CountryCode, Folder, KeyRef, Location, Session, SessionId};

/// The placeholder country of imported sessions: ISO 3166 `ZZ`, "unknown or unspecified".
/// Never a real country; the UI must replace it (see [`Missing::Country`]).
pub const UNKNOWN_COUNTRY: &str = "ZZ";

/// [`UNKNOWN_COUNTRY`] as a [`CountryCode`].
pub fn unknown_country() -> CountryCode {
    // `ZZ` is two ASCII letters, so parsing cannot fail.
    CountryCode::parse(UNKNOWN_COUNTRY).unwrap_or_else(|_| unreachable!())
}

/// A required field the source did not give; the UI asks the user before saving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// Always set: no import format has a country.
    Country,
    /// The source names no user (for example an ssh config Host without `User`).
    User,
}

/// One imported session and what the user still has to fill in.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedSession {
    pub session: Session,
    pub missing: Vec<Missing>,
}

/// Why an entry was left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Telnet, RDP, serial and the like: shellf is SSH only.
    NotSsh,
    /// No host name.
    NoHost,
    /// A line the parser could not read.
    Unreadable,
    /// An ssh config `Include` (not followed: the UI can import that file separately).
    Include,
    /// An ssh config `Match` block (conditions shellf cannot evaluate).
    Match,
}

/// An entry that was not imported, shown to the user after the import.
#[derive(Clone, PartialEq)]
pub struct Skipped {
    /// The entry's name or line as written in the source (machine data: not in `Debug`).
    pub name: String,
    pub reason: SkipReason,
}

impl fmt::Debug for Skipped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Skipped")
            .field("reason", &self.reason)
            .finish_non_exhaustive()
    }
}

/// The result of one import. Folders come parents first; sessions point at them by id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Import {
    pub folders: Vec<Folder>,
    pub sessions: Vec<ImportedSession>,
    pub skipped: Vec<Skipped>,
}

/// Where the user's home folder is, to expand `~` and MobaXterm's `_ProfileDir_` in key
/// paths. `None` leaves them as written.
#[derive(Debug, Clone, Copy, Default)]
pub struct Paths<'a> {
    pub home: Option<&'a Path>,
}

impl Paths<'_> {
    /// Expands a leading `~` or `_ProfileDir_` (followed by a separator or nothing).
    fn expand(&self, path: &str) -> PathBuf {
        if let Some(home) = self.home {
            for prefix in ["~", "_ProfileDir_"] {
                if let Some(rest) = path.strip_prefix(prefix)
                    && (rest.is_empty() || rest.starts_with(['/', '\\']))
                {
                    return home.join(rest.trim_start_matches(['/', '\\']));
                }
            }
        }
        PathBuf::from(path)
    }
}

/// A target such as `user@host:port`, from a jump host setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub user: String,
    pub host: String,
    pub port: u16,
}

impl Target {
    /// Parses `[user@]host[:port]`, also `[v6addr]:port`.
    pub fn parse(text: &str, default_port: u16) -> Option<Self> {
        let text = text.trim();
        let (user, rest) = match text.rsplit_once('@') {
            Some((user, rest)) => (user.to_owned(), rest),
            None => (String::new(), text),
        };
        let (host, port) = if let Some(v6) = rest.strip_prefix('[') {
            let (host, after) = v6.split_once(']')?;
            let port = match after.strip_prefix(':') {
                Some(port) => port.parse().ok()?,
                None if after.is_empty() => default_port,
                None => return None,
            };
            (host, port)
        } else {
            match rest.split_once(':') {
                Some((host, port)) if !port.contains(':') => (host, port.parse().ok()?),
                _ => (rest, default_port),
            }
        };
        (!host.is_empty()).then(|| Self {
            user,
            host: host.to_owned(),
            port,
        })
    }
}

/// Builds imported sessions and folders, sharing jump-host sessions between entries.
#[derive(Default)]
pub(crate) struct Builder {
    import: Import,
}

impl Builder {
    /// A new session with the placeholder country; `Missing` is filled in from the data.
    pub fn session(
        &mut self,
        name: &str,
        target: &Target,
        auth: Auth,
        folder: Option<shellf_core::FolderId>,
    ) -> &mut Session {
        let mut session = Session::new(
            name.trim(),
            target.host.clone(),
            target.user.clone(),
            Location::country(unknown_country()),
            auth,
        );
        session.port = target.port;
        session.folder = folder;
        let mut missing = vec![Missing::Country];
        if target.user.is_empty() {
            missing.push(Missing::User);
        }
        self.import
            .sessions
            .push(ImportedSession { session, missing });
        let last = self.import.sessions.len() - 1;
        &mut self.import.sessions[last].session
    }

    /// The id of a session for this jump target: an existing one with the same host, port
    /// and user, or a new one named after the target.
    pub fn jump(&mut self, target: &Target) -> SessionId {
        let existing = self.import.sessions.iter().find(|s| {
            s.session.host.eq_ignore_ascii_case(&target.host)
                && s.session.port == target.port
                && s.session.user == target.user
        });
        if let Some(found) = existing {
            return found.session.id;
        }
        let name = if target.user.is_empty() {
            target.host.clone()
        } else {
            format!("{}@{}", target.user, target.host)
        };
        self.session(&name, target, Auth::Auto, None).id
    }

    /// The folder at `path` (outermost first), creating any that are missing.
    pub fn folder(&mut self, path: &[&str]) -> Option<shellf_core::FolderId> {
        let mut parent = None;
        for name in path.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
            let existing = self
                .import
                .folders
                .iter()
                .find(|f| f.parent == parent && f.name == name)
                .map(|f| f.id);
            parent = Some(existing.unwrap_or_else(|| {
                let folder = Folder::new(name, parent);
                let id = folder.id;
                self.import.folders.push(folder);
                id
            }));
        }
        parent
    }

    pub fn skip(&mut self, name: &str, reason: SkipReason) {
        self.import.skipped.push(Skipped {
            name: name.to_owned(),
            reason,
        });
    }

    pub fn finish(self) -> Import {
        self.import
    }
}

/// Key-file login, or [`Auth::Auto`] when no key file is given.
pub(crate) fn key_auth(key: Option<PathBuf>) -> Auth {
    match key {
        Some(path) => Auth::Key {
            key: KeyRef::File(path),
            use_agent: false,
            passphrase: None,
        },
        None => Auth::Auto,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_parse() {
        let t = Target::parse("admin@bastion:2222", 22).unwrap();
        assert_eq!(
            (t.user.as_str(), t.host.as_str(), t.port),
            ("admin", "bastion", 2222)
        );
        let t = Target::parse("[2001:db8::1]:23", 22).unwrap();
        assert_eq!((t.host.as_str(), t.port), ("2001:db8::1", 23));
        let t = Target::parse("2001:db8::1", 22).unwrap();
        assert_eq!((t.host.as_str(), t.port), ("2001:db8::1", 22));
        assert!(Target::parse("", 22).is_none());
        assert!(Target::parse("h:notaport", 22).is_none());
    }

    #[test]
    fn paths_expand_home_and_profile_dir() {
        let paths = Paths {
            home: Some(Path::new("/home/me")),
        };
        assert_eq!(paths.expand("~/.ssh/id"), Path::new("/home/me/.ssh/id"));
        assert_eq!(
            paths.expand("_ProfileDir_\\.ssh"),
            Path::new("/home/me/.ssh")
        );
        assert_eq!(paths.expand("~other/x"), Path::new("~other/x"));
        assert_eq!(Paths::default().expand("~/x"), Path::new("~/x"));
    }

    #[test]
    fn folders_are_shared_and_jumps_deduplicated() {
        let mut b = Builder::default();
        let a = b.folder(&["Prod", "Web"]);
        let again = b.folder(&["Prod", "Web"]);
        assert_eq!(a, again);
        assert_eq!(b.folder(&[]), None);
        let t = Target::parse("j", 22).unwrap();
        assert_eq!(b.jump(&t), b.jump(&t));
        let import = b.finish();
        assert_eq!(import.folders.len(), 2);
        assert_eq!(import.sessions.len(), 1);
        assert_eq!(
            import.sessions[0].missing,
            vec![Missing::Country, Missing::User]
        );
        assert_eq!(
            import.sessions[0].session.location.country,
            unknown_country()
        );
    }
}

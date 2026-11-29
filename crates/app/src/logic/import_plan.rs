//! Turning a parsed import (spec F10, `shellf_import`) into folders and sessions for the
//! vault: every session gets the country the user picked (one for all, with per-row
//! changes) and a user where the source had none, and everything goes into one new folder.

use shellf_core::{CountryCode, Folder, Location, Session};
use shellf_import::{Import, Missing};

/// Where the sessions come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    MobaXterm,
    SshConfig,
    Putty,
}

impl Source {
    /// The name of the new folder the import goes into.
    pub fn folder_name(self) -> &'static str {
        match self {
            Source::MobaXterm => "Imported from MobaXterm",
            Source::SshConfig => "Imported from OpenSSH config",
            Source::Putty => "Imported from PuTTY",
        }
    }
}

/// The user's choice for one imported session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowChoice {
    pub country: Option<CountryCode>,
    /// Changed on this row: the "country for all" choice no longer applies to it.
    pub own: bool,
}

/// The "country for all" picker changed: every row without its own choice follows it.
pub fn set_country_for_all(rows: &mut [RowChoice], country: Option<CountryCode>) {
    for row in rows.iter_mut().filter(|r| !r.own) {
        row.country = country;
    }
}

/// Sessions that still need a user (the source named none).
pub fn needs_user(import: &Import) -> usize {
    import
        .sessions
        .iter()
        .filter(|s| s.missing.contains(&Missing::User))
        .count()
}

/// Why the import cannot be saved yet, in plain words; `None` when it can.
pub fn blocker(import: &Import, rows: &[RowChoice], user: &str) -> Option<&'static str> {
    if import.sessions.is_empty() {
        return Some("There is nothing to import.");
    }
    let missing_country =
        rows.len() != import.sessions.len() || rows.iter().any(|r| r.country.is_none());
    if missing_country {
        return Some("Choose a country for every session (one for all, or per row).");
    }
    if needs_user(import) > 0 && user.trim().is_empty() {
        return Some("Some sessions name no user: type the user they log in as.");
    }
    None
}

/// The folders and sessions to add to the vault: a new top folder named `folder_name`,
/// the source's own folders under it, and the sessions with their choices applied.
/// `None` while [`blocker`] says it cannot be saved.
pub fn build(
    import: Import,
    rows: &[RowChoice],
    user: &str,
    folder_name: &str,
) -> Option<(Vec<Folder>, Vec<Session>)> {
    if blocker(&import, rows, user).is_some() {
        return None;
    }
    let top = Folder::new(folder_name, None);
    let top_id = top.id;
    let mut folders = vec![top];
    for mut folder in import.folders {
        folder.parent.get_or_insert(top_id);
        folders.push(folder);
    }
    let mut sessions = Vec::with_capacity(import.sessions.len());
    for (imported, row) in import.sessions.into_iter().zip(rows) {
        let mut session = imported.session;
        session.location = Location::country(row.country?);
        if imported.missing.contains(&Missing::User) || session.user.trim().is_empty() {
            session.user = user.trim().to_string();
        }
        session.folder.get_or_insert(top_id);
        sessions.push(session);
    }
    Some((folders, sessions))
}

#[cfg(test)]
mod tests {
    use super::*;
    use shellf_import::Paths;

    const CONFIG: &str =
        "Host web\n  HostName 10.0.0.5\n  User deploy\n\nHost db\n  HostName db.example\n";

    fn code(c: &str) -> CountryCode {
        CountryCode::parse(c).unwrap()
    }

    #[test]
    fn countries_and_users_are_required() {
        let import = shellf_import::ssh_config::parse(CONFIG, Paths::default());
        assert_eq!(import.sessions.len(), 2);
        assert_eq!(needs_user(&import), 1);
        let mut rows = vec![RowChoice::default(); 2];
        assert!(blocker(&import, &rows, "").unwrap().contains("country"));
        set_country_for_all(&mut rows, Some(code("DE")));
        assert!(blocker(&import, &rows, " ").unwrap().contains("user"));
        assert_eq!(blocker(&import, &rows, "admin"), None);
        // A row's own choice survives a later "for all" change.
        rows[1] = RowChoice {
            country: Some(code("FI")),
            own: true,
        };
        set_country_for_all(&mut rows, Some(code("FR")));
        assert_eq!(rows[0].country, Some(code("FR")));
        assert_eq!(rows[1].country, Some(code("FI")));
        assert!(build(import.clone(), &rows, "", "x").is_none());

        let (folders, sessions) = build(import, &rows, " admin ", "Imported").unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].name, "Imported");
        assert!(sessions.iter().all(|s| s.folder == Some(folders[0].id)));
        assert_eq!(sessions[0].user, "deploy");
        assert_eq!(sessions[1].user, "admin");
        assert_eq!(sessions[0].location.country, code("FR"));
        assert_eq!(sessions[1].location.country, code("FI"));
    }

    #[test]
    fn source_folders_go_under_the_new_one() {
        let text = "[Bookmarks]\nSubRep=\nImgNum=42\n\n[Bookmarks_1]\nSubRep=Prod\\Web\nImgNum=41\nweb1=#109#0%10.0.0.1%22%root%%-1%-1%%%%%0%0%0%%%-1%0%0%0%%1080%%0%0%1\n";
        let import = shellf_import::mobaxterm::parse(text, Paths::default());
        assert!(!import.sessions.is_empty());
        let mut rows = vec![RowChoice::default(); import.sessions.len()];
        set_country_for_all(&mut rows, Some(code("NL")));
        let (folders, sessions) = build(import, &rows, "", "Imported").unwrap();
        let top = folders[0].id;
        assert!(folders[1..].iter().all(|f| f.parent.is_some()));
        assert!(folders[1..].iter().any(|f| f.parent == Some(top)));
        assert!(
            sessions
                .iter()
                .all(|s| s.folder.is_some() && s.folder != Some(top))
        );
    }
}

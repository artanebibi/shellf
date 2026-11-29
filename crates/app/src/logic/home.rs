//! The home screen's session cards (decision 142): recently opened saved sessions first
//! (newest first, from the vault), then other saved sessions by name to fill the row.

use shellf_core::{RgbColor, SessionId, VaultData};

/// One card. Machine data: copied out of the vault for display only, cleared on lock.
#[derive(Clone, PartialEq)]
pub struct Card {
    pub id: SessionId,
    pub name: String,
    /// `user@host`.
    pub detail: String,
    pub icon: Option<String>,
    pub color: Option<RgbColor>,
    /// When it was last opened (seconds since 1970), if it is a recent one.
    pub opened: Option<u64>,
}

impl std::fmt::Debug for Card {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Card(..)")
    }
}

/// At most `max` cards, and the number of saved sessions.
pub fn cards(data: &VaultData, max: usize) -> (Vec<Card>, usize) {
    let card = |s: &shellf_core::Session, opened| Card {
        id: s.id,
        name: s.name.clone(),
        detail: if s.user.is_empty() {
            s.host.clone()
        } else {
            format!("{}@{}", s.user, s.host)
        },
        icon: s.icon.clone(),
        color: s.color,
        opened,
    };
    let mut out: Vec<Card> = data
        .recent
        .iter()
        .filter_map(|r| {
            let s = data.sessions.iter().find(|s| s.id == r.session)?;
            Some(card(s, Some(r.at)))
        })
        .take(max)
        .collect();
    if out.len() < max {
        let mut rest: Vec<&shellf_core::Session> = data
            .sessions
            .iter()
            .filter(|s| !out.iter().any(|c| c.id == s.id))
            .collect();
        rest.sort_by_key(|s| s.name.to_lowercase());
        let room = max - out.len();
        out.extend(rest.into_iter().take(room).map(|s| card(s, None)));
    }
    (out, data.sessions.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(name: &str) -> shellf_core::Session {
        shellf_core::Session::new(
            name,
            "host.example",
            "me",
            shellf_core::Location::country(shellf_core::CountryCode::parse("DE").expect("code")),
            shellf_core::Auth::Agent,
        )
    }

    #[test]
    fn recent_first_then_by_name() {
        let (a, b, c) = (session("b-web"), session("a-db"), session("c-gone"));
        let mut data = VaultData {
            sessions: vec![a.clone(), b.clone(), c.clone()],
            ..VaultData::default()
        };
        data.note_opened(SessionId::new(), 5); // deleted since: skipped
        data.note_opened(c.id, 9);
        let (cards, total) = cards(&data, 2);
        assert_eq!(total, 3);
        assert_eq!(cards.len(), 2);
        assert_eq!((cards[0].id, cards[0].opened), (c.id, Some(9)));
        assert_eq!((cards[1].id, cards[1].opened), (b.id, None));
        assert_eq!(cards[1].detail, "me@host.example");
        assert_eq!(format!("{:?}", cards[0]), "Card(..)");
    }
}

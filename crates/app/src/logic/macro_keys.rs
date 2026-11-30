//! Macros (spec F8): which typed keys a recording keeps, and which terminal key each macro
//! key presses on replay. Pure, so it is tested on any system.

use shellf_core::macros::MacroKey;

use super::keymap::{KeyMods, TermKey};

/// What a recording keeps of one key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recorded {
    /// A character typed as text.
    Char(char),
    Key(MacroKey),
}

/// The recorded form of a key the terminal encoded, or `None` for keys the macro language
/// cannot write (Ctrl+arrows, Shift+Tab, F13 and up...): they reach the shell but are
/// left out of the macro.
pub fn record_key(key: TermKey, mods: KeyMods) -> Option<Recorded> {
    let plain = !(mods.ctrl || mods.alt || mods.shift);
    Some(match key {
        TermKey::Char(c) if !mods.ctrl && !mods.alt => Recorded::Char(c),
        TermKey::Char(c) if mods.ctrl && !mods.alt && c.is_ascii_alphabetic() => {
            Recorded::Key(MacroKey::Ctrl(c.to_ascii_lowercase()))
        }
        TermKey::Char(c)
            if mods.alt && !mods.ctrl && c.is_ascii_graphic() && c != '{' && c != '}' =>
        {
            Recorded::Key(MacroKey::Alt(c))
        }
        TermKey::Char(_) => return None,
        _ if !plain => return None,
        TermKey::Enter => Recorded::Key(MacroKey::Enter),
        TermKey::Tab => Recorded::Key(MacroKey::Tab),
        TermKey::Backspace => Recorded::Key(MacroKey::Backspace),
        TermKey::Escape => Recorded::Key(MacroKey::Esc),
        TermKey::Up => Recorded::Key(MacroKey::Up),
        TermKey::Down => Recorded::Key(MacroKey::Down),
        TermKey::Left => Recorded::Key(MacroKey::Left),
        TermKey::Right => Recorded::Key(MacroKey::Right),
        TermKey::Home => Recorded::Key(MacroKey::Home),
        TermKey::End => Recorded::Key(MacroKey::End),
        TermKey::PageUp => Recorded::Key(MacroKey::PageUp),
        TermKey::PageDown => Recorded::Key(MacroKey::PageDown),
        TermKey::Insert => Recorded::Key(MacroKey::Insert),
        TermKey::Delete => Recorded::Key(MacroKey::Delete),
        TermKey::F(n @ 1..=12) => Recorded::Key(MacroKey::F(n)),
        TermKey::F(_) => return None,
    })
}

/// The terminal key and modifiers a macro key presses on replay.
pub fn replay_key(key: MacroKey) -> (TermKey, KeyMods) {
    let none = KeyMods::default();
    match key {
        MacroKey::Enter => (TermKey::Enter, none),
        MacroKey::Tab => (TermKey::Tab, none),
        MacroKey::Esc => (TermKey::Escape, none),
        MacroKey::Backspace => (TermKey::Backspace, none),
        MacroKey::Delete => (TermKey::Delete, none),
        MacroKey::Up => (TermKey::Up, none),
        MacroKey::Down => (TermKey::Down, none),
        MacroKey::Left => (TermKey::Left, none),
        MacroKey::Right => (TermKey::Right, none),
        MacroKey::Home => (TermKey::Home, none),
        MacroKey::End => (TermKey::End, none),
        MacroKey::PageUp => (TermKey::PageUp, none),
        MacroKey::PageDown => (TermKey::PageDown, none),
        MacroKey::Insert => (TermKey::Insert, none),
        MacroKey::F(n) => (TermKey::F(n), none),
        MacroKey::Ctrl(c) => (TermKey::Char(c), KeyMods { ctrl: true, ..none }),
        MacroKey::Alt(c) => (TermKey::Char(c), KeyMods { alt: true, ..none }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: KeyMods = KeyMods {
        shift: false,
        ctrl: true,
        alt: false,
    };

    #[test]
    fn recording_keeps_what_the_language_can_write() {
        let none = KeyMods::default();
        assert_eq!(
            record_key(TermKey::Char('A'), none),
            Some(Recorded::Char('A'))
        );
        assert_eq!(
            record_key(TermKey::Char('C'), CTRL),
            Some(Recorded::Key(MacroKey::Ctrl('c')))
        );
        assert_eq!(record_key(TermKey::Char('['), CTRL), None);
        assert_eq!(record_key(TermKey::Up, CTRL), None);
        assert_eq!(
            record_key(
                TermKey::Tab,
                KeyMods {
                    shift: true,
                    ..none
                }
            ),
            None
        );
        assert_eq!(record_key(TermKey::F(13), none), None);
        assert_eq!(
            record_key(TermKey::Enter, none),
            Some(Recorded::Key(MacroKey::Enter))
        );
    }

    #[test]
    fn every_recorded_key_replays_as_itself() {
        let keys = [
            TermKey::Enter,
            TermKey::Tab,
            TermKey::Backspace,
            TermKey::Escape,
            TermKey::Up,
            TermKey::Down,
            TermKey::Left,
            TermKey::Right,
            TermKey::Home,
            TermKey::End,
            TermKey::PageUp,
            TermKey::PageDown,
            TermKey::Insert,
            TermKey::Delete,
            TermKey::F(7),
        ];
        for key in keys {
            let Some(Recorded::Key(k)) = record_key(key, KeyMods::default()) else {
                panic!("{key:?} not recorded");
            };
            assert_eq!(replay_key(k), (key, KeyMods::default()));
        }
        assert_eq!(replay_key(MacroKey::Ctrl('d')), (TermKey::Char('d'), CTRL));
    }
}

//! Which keystrokes the terminal encodes itself, and which it leaves to the platform's text
//! input (typed characters, dead keys, AltGr and the IME arrive there as text).
//!
//! App shortcuts all use Ctrl+Shift and are matched by GPUI's key bindings before this runs,
//! so plain Ctrl keys (Ctrl+C, Ctrl+R, Ctrl+B...) always reach the shell (spec "UI layout").

/// A key the terminal encodes; mirrors `shellf_term::input::Key`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermKey {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// F1 to F24.
    F(u8),
}

/// Modifiers held with a key; mirrors `shellf_term::input::Mods`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyMods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// What to do with one key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyDecision {
    /// Encode it with `encode_key` and send it; the key is consumed.
    Encode(TermKey, KeyMods),
    /// Let it through: the platform turns it into text for the input handler.
    TextInput,
    /// Not a terminal key (for example the Windows key); let it through.
    Ignore,
}

fn named_key(key: &str) -> Option<TermKey> {
    Some(match key {
        "enter" => TermKey::Enter,
        "tab" => TermKey::Tab,
        "backspace" => TermKey::Backspace,
        "escape" => TermKey::Escape,
        "up" => TermKey::Up,
        "down" => TermKey::Down,
        "left" => TermKey::Left,
        "right" => TermKey::Right,
        "home" => TermKey::Home,
        "end" => TermKey::End,
        "pageup" => TermKey::PageUp,
        "pagedown" => TermKey::PageDown,
        "insert" => TermKey::Insert,
        "delete" => TermKey::Delete,
        _ => {
            let n: u8 = key.strip_prefix('f')?.parse().ok()?;
            if (1..=24).contains(&n) {
                TermKey::F(n)
            } else {
                return None;
            }
        }
    })
}

/// Decides for a GPUI keystroke: `key` is the key name (`"a"`, `"enter"`, `"f5"`...),
/// `key_char` the text the layout would type, if any.
pub fn decide(
    key: &str,
    key_char: Option<&str>,
    shift: bool,
    ctrl: bool,
    alt: bool,
    platform: bool,
) -> KeyDecision {
    if platform {
        return KeyDecision::Ignore;
    }
    let mods = KeyMods { shift, ctrl, alt };
    if let Some(named) = named_key(key) {
        return KeyDecision::Encode(named, mods);
    }
    if key == "space" {
        return if ctrl || alt {
            KeyDecision::Encode(TermKey::Char(' '), mods)
        } else {
            KeyDecision::TextInput
        };
    }
    let mut chars = key.chars();
    let (Some(base), None) = (chars.next(), chars.next()) else {
        return KeyDecision::Ignore;
    };
    let typed = key_char.and_then(|t| {
        let mut c = t.chars();
        match (c.next(), c.next()) {
            (Some(ch), None) if !ch.is_control() => Some(ch),
            _ => None,
        }
    });
    match (ctrl, alt) {
        // AltGr is Ctrl+Alt on Windows: when it types a character (@, €, {...), that
        // character is what the user wants.
        (true, true) if typed.is_some() => KeyDecision::TextInput,
        (true, _) => KeyDecision::Encode(TermKey::Char(base.to_ascii_lowercase()), mods),
        (false, true) => {
            let ch = typed.unwrap_or(if shift {
                base.to_ascii_uppercase()
            } else {
                base
            });
            KeyDecision::Encode(TermKey::Char(ch), mods)
        }
        (false, false) => KeyDecision::TextInput,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(key: &str, key_char: Option<&str>, shift: bool, ctrl: bool, alt: bool) -> KeyDecision {
        decide(key, key_char, shift, ctrl, alt, false)
    }

    const NONE: KeyMods = KeyMods {
        shift: false,
        ctrl: false,
        alt: false,
    };
    const CTRL: KeyMods = KeyMods {
        shift: false,
        ctrl: true,
        alt: false,
    };
    const ALT: KeyMods = KeyMods {
        shift: false,
        ctrl: false,
        alt: true,
    };

    #[test]
    fn plain_typing_goes_through_text_input() {
        assert_eq!(
            d("a", Some("a"), false, false, false),
            KeyDecision::TextInput
        );
        assert_eq!(
            d("a", Some("A"), true, false, false),
            KeyDecision::TextInput
        );
        assert_eq!(
            d("space", None, false, false, false),
            KeyDecision::TextInput
        );
        assert_eq!(
            d("2", Some("\""), true, false, false),
            KeyDecision::TextInput
        );
    }

    #[test]
    fn ctrl_keys_reach_the_shell() {
        assert_eq!(
            d("c", None, false, true, false),
            KeyDecision::Encode(TermKey::Char('c'), CTRL)
        );
        assert_eq!(
            d("r", None, false, true, false),
            KeyDecision::Encode(TermKey::Char('r'), CTRL)
        );
        assert_eq!(
            d("b", None, false, true, false),
            KeyDecision::Encode(TermKey::Char('b'), CTRL)
        );
        assert_eq!(
            d("space", None, false, true, false),
            KeyDecision::Encode(TermKey::Char(' '), CTRL)
        );
    }

    #[test]
    fn altgr_types_its_character() {
        assert_eq!(d("q", Some("@"), false, true, true), KeyDecision::TextInput);
        // Ctrl+Alt+key that types nothing is a real Ctrl+Alt combination.
        assert_eq!(
            d("x", None, false, true, true),
            KeyDecision::Encode(
                TermKey::Char('x'),
                KeyMods {
                    shift: false,
                    ctrl: true,
                    alt: true
                }
            )
        );
    }

    #[test]
    fn alt_prefixes() {
        assert_eq!(
            d("b", None, false, false, true),
            KeyDecision::Encode(TermKey::Char('b'), ALT)
        );
        assert_eq!(
            d("b", None, true, false, true),
            KeyDecision::Encode(
                TermKey::Char('B'),
                KeyMods {
                    shift: true,
                    ctrl: false,
                    alt: true
                }
            )
        );
    }

    #[test]
    fn named_keys() {
        assert_eq!(
            d("enter", None, false, false, false),
            KeyDecision::Encode(TermKey::Enter, NONE)
        );
        assert_eq!(
            d("f12", None, false, false, false),
            KeyDecision::Encode(TermKey::F(12), NONE)
        );
        assert_eq!(d("f25", None, false, false, false), KeyDecision::Ignore);
        assert_eq!(
            d("up", None, true, false, false),
            KeyDecision::Encode(
                TermKey::Up,
                KeyMods {
                    shift: true,
                    ctrl: false,
                    alt: false
                }
            )
        );
        assert_eq!(d("menu", None, false, false, false), KeyDecision::Ignore);
        assert_eq!(
            decide("a", Some("a"), false, false, false, true),
            KeyDecision::Ignore
        );
    }
}

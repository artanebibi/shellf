//! Best-effort tracking of the line being typed at the shell prompt, for command
//! autocomplete (decision 161, owner feedback item 4).
//!
//! shellf cannot see the shell's own line editor, so it follows the keys it sends: typed
//! text is added, Backspace and Ctrl+W remove, Enter, Ctrl+C and Ctrl+U start a new line.
//! Any key that may change the line in a way shellf cannot follow (Tab completion, history
//! keys, cursor movement, other control keys) makes the line *unknown* until the next new
//! line; nothing is suggested meanwhile. The typed line is machine data: it is wiped on
//! drop and never logged.

use std::fmt;

use zeroize::Zeroizing;

use super::keymap::{KeyMods, TermKey};

/// The line typed since the last Enter, if shellf could follow it.
pub struct LineTracker {
    line: Zeroizing<String>,
    known: bool,
}

impl Default for LineTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for LineTracker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LineTracker")
            .field("known", &self.known)
            .finish_non_exhaustive()
    }
}

/// What a key did to the line.
#[derive(PartialEq, Eq)]
pub enum KeyEffect {
    /// Nothing worth noting (or the line changed in a way that was followed).
    None,
    /// Enter ran this line (known and not blank). Machine data: record it, never log it.
    Ran(Zeroizing<String>),
}

impl fmt::Debug for KeyEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Ran(_) => f.write_str("Ran(<redacted>)"),
        }
    }
}

impl LineTracker {
    /// A tracker at an empty prompt.
    pub fn new() -> Self {
        Self {
            line: Zeroizing::new(String::new()),
            known: true,
        }
    }

    /// The line typed so far, when shellf could follow it.
    pub fn current(&self) -> Option<&str> {
        self.known.then_some(self.line.as_str())
    }

    /// The line can no longer be followed (until the next new line).
    pub fn lose_track(&mut self) {
        self.known = false;
        self.line.clear();
    }

    /// Starts over at an empty, known line.
    pub fn reset(&mut self) {
        self.known = true;
        self.line.clear();
    }

    /// Typed or pasted text. Text with a line break ran something shellf did not follow
    /// key by key, so the line starts over without recording.
    pub fn text(&mut self, text: &str) {
        if text.contains(['\r', '\n']) {
            self.reset();
            return;
        }
        if text.chars().any(char::is_control) {
            self.lose_track();
            return;
        }
        if self.known {
            self.line.push_str(text);
        }
    }

    /// A key the terminal encoded and sent.
    pub fn key(&mut self, key: TermKey, mods: KeyMods) -> KeyEffect {
        let plain = !mods.ctrl && !mods.alt;
        match key {
            TermKey::Enter if plain => {
                let ran = std::mem::replace(&mut self.line, Zeroizing::new(String::new()));
                let was_known = self.known;
                self.known = true;
                if was_known && !ran.trim().is_empty() {
                    return KeyEffect::Ran(ran);
                }
            }
            TermKey::Char(c) if mods.ctrl && !mods.alt => match c.to_ascii_lowercase() {
                'c' | 'u' => self.reset(),
                'w' => {
                    if self.known {
                        let kept = self.line.trim_end().len();
                        self.line.truncate(kept);
                        let word = self.line.rfind(' ').map_or(0, |i| i + 1);
                        self.line.truncate(word);
                    }
                }
                // Clearing the screen keeps the line.
                'l' => {}
                _ => self.lose_track(),
            },
            TermKey::Backspace if plain => {
                if self.known {
                    self.line.pop();
                }
            }
            // At the end of the line these change nothing.
            TermKey::Right | TermKey::End | TermKey::Delete if plain => {}
            TermKey::PageUp | TermKey::PageDown | TermKey::F(_) | TermKey::Insert => {}
            _ => self.lose_track(),
        }
        KeyEffect::None
    }

    /// The user accepted a suggestion: `append` was sent to the shell.
    pub fn accept(&mut self, append: &str) {
        if self.known {
            self.line.push_str(append);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO: KeyMods = KeyMods {
        shift: false,
        ctrl: false,
        alt: false,
    };
    const CTRL: KeyMods = KeyMods {
        shift: false,
        ctrl: true,
        alt: false,
    };

    fn ran(effect: KeyEffect) -> Option<String> {
        match effect {
            KeyEffect::Ran(line) => Some(line.to_string()),
            KeyEffect::None => None,
        }
    }

    #[test]
    fn typing_and_enter() {
        let mut t = LineTracker::new();
        t.text("ls -");
        t.text("la");
        assert_eq!(t.current(), Some("ls -la"));
        t.key(TermKey::Backspace, NO);
        assert_eq!(t.current(), Some("ls -l"));
        assert_eq!(ran(t.key(TermKey::Enter, NO)).as_deref(), Some("ls -l"));
        assert_eq!(t.current(), Some(""));
        // A blank line records nothing.
        t.text("   ");
        assert_eq!(ran(t.key(TermKey::Enter, NO)), None);
    }

    #[test]
    fn control_keys() {
        let mut t = LineTracker::new();
        t.text("git commit -m");
        t.key(TermKey::Char('w'), CTRL);
        assert_eq!(t.current(), Some("git commit "));
        t.key(TermKey::Char('w'), CTRL);
        assert_eq!(t.current(), Some("git "));
        t.key(TermKey::Char('c'), CTRL);
        assert_eq!(t.current(), Some(""));
        t.text("abc");
        t.key(TermKey::Char('u'), CTRL);
        assert_eq!(t.current(), Some(""));
        t.text("abc");
        t.key(TermKey::Char('l'), CTRL);
        assert_eq!(t.current(), Some("abc"));
    }

    #[test]
    fn untracked_keys_lose_the_line_until_a_new_one() {
        for key in [TermKey::Tab, TermKey::Up, TermKey::Left, TermKey::Home] {
            let mut t = LineTracker::new();
            t.text("sys");
            t.key(key, NO);
            assert_eq!(t.current(), None);
            t.text("x");
            assert_eq!(t.current(), None);
            // The line ran unseen: nothing is recorded, and the next line is known.
            assert_eq!(ran(t.key(TermKey::Enter, NO)), None);
            assert_eq!(t.current(), Some(""));
        }
        let mut t = LineTracker::new();
        t.key(TermKey::Char('r'), CTRL);
        assert_eq!(t.current(), None);
        t.key(TermKey::Char('c'), CTRL);
        assert_eq!(t.current(), Some(""));
    }

    #[test]
    fn paste_and_accept() {
        let mut t = LineTracker::new();
        t.text("echo one\necho two");
        assert_eq!(t.current(), Some(""));
        t.text("\u{1b}[A");
        assert_eq!(t.current(), None);
        t.reset();
        t.text("doc");
        t.accept("ker ps");
        assert_eq!(t.current(), Some("docker ps"));
        t.key(TermKey::End, NO);
        assert_eq!(t.current(), Some("docker ps"));
        assert_eq!(format!("{t:?}"), "LineTracker { known: true, .. }");
    }
}

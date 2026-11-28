//! "Follow terminal folder" (spec F6, decision 122): finds the shell's current folder in
//! the terminal output, without changing anything the terminal sees.
//!
//! Two sources, best first:
//! - **OSC 7** (`ESC ] 7 ; file://host/path BEL`), sent by fish, by zsh/bash with a small
//!   prompt hook, and by VTE's `vte.sh`;
//! - the **window title** (OSC 0 or 2) in the `user@host: folder` form that the default
//!   `.bashrc` of Debian and Ubuntu sets for xterm-like terminals.
//!
//! Once an OSC 7 has been seen, titles are ignored for that session.

/// The longest OSC payload kept; longer ones are skipped.
const MAX_OSC: usize = 4096;

/// A folder the shell reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CwdReport {
    /// An absolute path (from OSC 7).
    Path(String),
    /// From the title: absolute, or `~` / `~/...` (resolve with
    /// [`crate::path::resolve_reported`]).
    Title(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    Osc,
    OscEsc,
}

/// Scans terminal output chunk by chunk; sequences may be split across chunks.
#[derive(Debug)]
pub struct CwdTracker {
    state: State,
    buffer: Vec<u8>,
    overflow: bool,
    seen_osc7: bool,
}

impl Default for CwdTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl CwdTracker {
    pub fn new() -> Self {
        Self {
            state: State::Ground,
            buffer: Vec::new(),
            overflow: false,
            seen_osc7: false,
        }
    }

    /// Feeds output bytes; returns the last folder reported in them, if any.
    pub fn feed(&mut self, data: &[u8]) -> Option<CwdReport> {
        let mut found = None;
        for &byte in data {
            match self.state {
                State::Ground => {
                    if byte == 0x1b {
                        self.state = State::Esc;
                    }
                }
                State::Esc => {
                    self.state = if byte == b']' {
                        self.buffer.clear();
                        self.overflow = false;
                        State::Osc
                    } else if byte == 0x1b {
                        State::Esc
                    } else {
                        State::Ground
                    };
                }
                State::Osc => match byte {
                    0x07 => {
                        if let Some(report) = self.finish() {
                            found = Some(report);
                        }
                        self.state = State::Ground;
                    }
                    0x1b => self.state = State::OscEsc,
                    // CAN and SUB abort a sequence.
                    0x18 | 0x1a => self.state = State::Ground,
                    _ => self.push(byte),
                },
                State::OscEsc => {
                    if byte == b'\\' {
                        if let Some(report) = self.finish() {
                            found = Some(report);
                        }
                        self.state = State::Ground;
                    } else if byte == b']' {
                        // A new OSC right away.
                        self.buffer.clear();
                        self.overflow = false;
                        self.state = State::Osc;
                    } else {
                        self.state = State::Ground;
                    }
                }
            }
        }
        found
    }

    fn push(&mut self, byte: u8) {
        if self.buffer.len() < MAX_OSC {
            self.buffer.push(byte);
        } else {
            self.overflow = true;
        }
    }

    fn finish(&mut self) -> Option<CwdReport> {
        if self.overflow {
            return None;
        }
        let text = String::from_utf8_lossy(&self.buffer).into_owned();
        self.buffer.clear();
        let (code, rest) = text.split_once(';')?;
        match code {
            "7" => {
                let path = osc7_path(rest)?;
                self.seen_osc7 = true;
                Some(CwdReport::Path(path))
            }
            "0" | "2" if !self.seen_osc7 => title_folder(rest).map(CwdReport::Title),
            _ => None,
        }
    }
}

/// The path of an OSC 7 URL: `file://host/some%20path` gives `/some path`.
fn osc7_path(url: &str) -> Option<String> {
    let (_, after) = url.split_once("://")?;
    let slash = after.find('/')?;
    let decoded = percent_decode(&after[slash..])?;
    Some(decoded)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let path = String::from_utf8(out).ok()?;
    (!path.contains('\0')).then_some(path)
}

/// The folder of a `user@host: folder` title (Debian/Ubuntu's default bash prompt).
fn title_folder(title: &str) -> Option<String> {
    let (left, folder) = title.split_once(": ")?;
    let (user, host) = left.split_once('@')?;
    let plain = |s: &str| !s.is_empty() && !s.chars().any(char::is_whitespace);
    // A chroot name in parentheses may come first.
    let user = user.rsplit(')').next().unwrap_or(user);
    if !plain(user) || !plain(host) {
        return None;
    }
    let folder = folder.trim_end();
    (folder == "~" || folder.starts_with("~/") || folder.starts_with('/'))
        .then(|| folder.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc7_with_bel_and_st() {
        let mut t = CwdTracker::new();
        assert_eq!(
            t.feed(b"x\x1b]7;file://box/home/u/my%20dir\x07$ "),
            Some(CwdReport::Path("/home/u/my dir".into()))
        );
        assert_eq!(
            t.feed(b"\x1b]7;file://box/etc\x1b\\"),
            Some(CwdReport::Path("/etc".into()))
        );
        assert_eq!(t.feed(b"plain output"), None);
    }

    #[test]
    fn split_across_chunks() {
        let mut t = CwdTracker::new();
        assert_eq!(t.feed(b"abc\x1b"), None);
        assert_eq!(t.feed(b"]7;file://h/v"), None);
        assert_eq!(t.feed(b"ar/log\x1b"), None);
        assert_eq!(t.feed(b"\\"), Some(CwdReport::Path("/var/log".into())));
    }

    #[test]
    fn ubuntu_title() {
        let mut t = CwdTracker::new();
        assert_eq!(
            t.feed(b"\x1b]0;deploy@web-01: ~/app\x07"),
            Some(CwdReport::Title("~/app".into()))
        );
        assert_eq!(
            t.feed(b"\x1b]2;(jail)root@db: /var/lib\x07"),
            Some(CwdReport::Title("/var/lib".into()))
        );
        // Not a folder title.
        assert_eq!(t.feed(b"\x1b]0;vim README.md\x07"), None);
        assert_eq!(t.feed(b"\x1b]0;top - 10:00: up 3 days\x07"), None);
    }

    #[test]
    fn titles_are_ignored_after_osc7() {
        let mut t = CwdTracker::new();
        t.feed(b"\x1b]7;file://h/srv\x07");
        assert_eq!(t.feed(b"\x1b]0;u@h: ~/x\x07"), None);
    }

    #[test]
    fn bad_and_huge_sequences_are_skipped() {
        let mut t = CwdTracker::new();
        assert_eq!(t.feed(b"\x1b]7;file://h/a%zz\x07"), None);
        assert_eq!(t.feed(b"\x1b]7;nonsense\x07"), None);
        let mut huge = b"\x1b]7;file://h/".to_vec();
        huge.extend(std::iter::repeat_n(b'a', 10_000));
        huge.push(0x07);
        assert_eq!(t.feed(&huge), None);
        // Still works afterwards; CAN aborts.
        assert_eq!(t.feed(b"\x1b]7;file://h/x\x18\x07"), None);
        assert_eq!(
            t.feed(b"\x1b]7;file://h/ok\x07"),
            Some(CwdReport::Path("/ok".into()))
        );
    }
}

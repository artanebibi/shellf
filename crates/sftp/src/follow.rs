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
//!
//! Many shells send neither, so the app also asks the server after each command
//! ([`CWD_PROBE`], decision 196): over a side channel of the same SSH connection it reads, in
//! Linux's `/proc`, the folder of whatever runs in the front of the terminal. That needs no
//! shell setup and also sees nested shells.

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

    /// An OSC 7 was seen: the shell reports its folder itself after every prompt.
    pub fn saw_osc7(&self) -> bool {
        self.seen_osc7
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

/// The shell script run on the server (through `sh -c`) to find the terminal's folder.
///
/// It walks up from itself to the SSH server process of this connection (`sshd` or
/// `sshd-session`), finds that process's child that owns a terminal (the login shell), and
/// prints the folder of the terminal's foreground process group: the innermost shell at a
/// prompt (after `bash`, `su` or `cd`), or the running program. Prints nothing when that
/// folder cannot be read (another user's shell after `sudo -i`, or no `/proc`).
pub const CWD_PROBE: &str = r#"p=$$
while [ "$p" -gt 1 ]; do
  case "$(cat /proc/$p/comm 2>/dev/null)" in sshd*) break ;; esac
  p=$(sed 's/.*) //' /proc/$p/stat 2>/dev/null | cut -d' ' -f2)
  [ -n "$p" ] || exit 1
done
[ "$p" -gt 1 ] || exit 1
kids=$(cat /proc/$p/task/*/children 2>/dev/null)
if [ -z "$kids" ]; then
  for d in /proc/[0-9]*; do
    s=$(sed 's/.*) //' "$d/stat" 2>/dev/null) || continue
    set -- $s
    [ "$2" = "$p" ] && kids="$kids ${d#/proc/}"
  done
fi
for k in $kids; do
  s=$(sed 's/.*) //' "/proc/$k/stat" 2>/dev/null) || continue
  set -- $s
  if [ "$5" != 0 ] && [ "$6" -gt 0 ] 2>/dev/null; then
    readlink "/proc/$6/cwd" && exit 0
  fi
done
exit 1"#;

/// [`CWD_PROBE`] wrapped for an SSH exec request: one `sh -c` word, whatever the login
/// shell is.
pub fn cwd_probe_command() -> String {
    format!("sh -c '{}'", CWD_PROBE.replace('\'', "'\\''"))
}

/// Asks the server for the terminal's folder ([`CWD_PROBE`]) on a side channel of the
/// same connection as `handle`'s shell. `None` when it cannot tell (not Linux, another
/// user's shell after `sudo -i`, or no answer within 5 seconds).
pub async fn probe_cwd(handle: &shellf_ssh::SessionHandle) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let limit = std::time::Duration::from_secs(5);
    let open = handle.open_exec(cwd_probe_command());
    let mut stream = tokio::time::timeout(limit, open).await.ok()?.ok()?;
    let mut out = Vec::new();
    let mut buf = [0u8; 1024];
    let read = async {
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    out.extend_from_slice(&buf[..n]);
                    if out.len() > 8192 {
                        break;
                    }
                }
            }
        }
    };
    tokio::time::timeout(limit, read).await.ok()?;
    parse_probe(&out)
}

/// The folder in the probe's output: its first line, if it is an absolute path.
pub fn parse_probe(output: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(output).ok()?;
    let line = text.lines().next()?.trim_end_matches('\r');
    (line.starts_with('/') && !line.contains('\0')).then(|| line.to_owned())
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
    #[test]
    fn probe_output_is_parsed() {
        assert_eq!(
            parse_probe(b"/home/ann/src\n"),
            Some("/home/ann/src".to_owned())
        );
        assert_eq!(parse_probe(b"/srv/a b\r\n"), Some("/srv/a b".to_owned()));
        assert_eq!(parse_probe(b""), None);
        assert_eq!(parse_probe(b"readlink: Permission denied\n"), None);
        assert_eq!(parse_probe(b"relative\n"), None);
    }

    /// The probe is valid shell and, outside an SSH session, prints nothing and fails
    /// quietly (the real case is checked against OpenSSH, see decision 196).
    #[cfg(unix)]
    #[test]
    fn probe_script_runs_quietly_without_sshd() {
        let syntax = std::process::Command::new("sh")
            .args(["-n", "-c", CWD_PROBE])
            .output()
            .expect("sh");
        assert!(syntax.status.success(), "{:?}", syntax);
        let command = cwd_probe_command();
        assert!(command.starts_with("sh -c '"));
        let run = std::process::Command::new("sh")
            .args(["-c", &command])
            .output()
            .expect("sh");
        assert!(run.stdout.is_empty() || parse_probe(&run.stdout).is_some());
        assert!(
            run.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
    }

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

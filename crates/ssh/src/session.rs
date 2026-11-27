//! One SSH session: connect, verify the host key, authenticate, open a PTY and a shell,
//! then pump data until it closes.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use shellf_core::{KnownHost, SecretString};
use tokio::sync::{mpsc, oneshot};

/// Everything needed to open one session. `Debug` hides the host, user and secrets.
pub struct ConnectParams {
    /// Short label for log lines (for example the session id). Never the host or user.
    pub label: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthPlan,
    /// The `TERM` value sent with the PTY request (spec F3: `xterm-256color`).
    pub term: String,
    pub pty: PtySize,
    /// Snapshot of the vault's known hosts, used to verify the server's key.
    pub known_hosts: Vec<KnownHost>,
    pub timeouts: Timeouts,
    /// Also offer old algorithms (SHA-1 signatures and key exchange, CBC ciphers, `hmac-sha1`).
    /// Off by default (spec "Security": only through a per-session switch with a warning).
    pub allow_legacy: bool,
}

impl fmt::Debug for ConnectParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectParams")
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

/// How to log in (spec F2 "Auth").
pub enum AuthPlan {
    /// A password: the saved one, or asked for with [`Prompt::Password`] when `None` (and
    /// again after a wrong one).
    Password(Option<SecretString>),
    /// A private key; its passphrase is asked for with [`Prompt::KeyPassphrase`] if needed.
    Key(KeySource),
    /// Keys from the Windows OpenSSH agent (`\\.\pipe\openssh-ssh-agent`), then Pageant.
    Agent,
    /// Server-driven prompts, for example two-factor codes ([`Prompt::KeyboardInteractive`]).
    KeyboardInteractive,
    /// What OpenSSH does without options, for quick connect: agent keys, then the default
    /// key files in `%USERPROFILE%\.ssh`, then keyboard-interactive, then a password prompt.
    Auto,
}

impl fmt::Debug for AuthPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Password(_) => "AuthPlan::Password",
            Self::Key(_) => "AuthPlan::Key",
            Self::Agent => "AuthPlan::Agent",
            Self::KeyboardInteractive => "AuthPlan::KeyboardInteractive",
            Self::Auto => "AuthPlan::Auto",
        })
    }
}

/// Where a private key comes from.
pub enum KeySource {
    /// A key stored in the vault (OpenSSH private key text).
    Vault(SecretString),
    /// A key file on disk.
    File(PathBuf),
}

/// The PTY size: cells, and pixels of the whole text area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PtySize {
    pub cols: u16,
    pub rows: u16,
    pub width_px: u16,
    pub height_px: u16,
}

/// Time limits (spec F2 "Connection": connect timeout, keepalive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    /// TCP connect plus key exchange.
    pub connect: Duration,
    /// Keepalive interval; `None` turns keepalives off.
    pub keepalive: Option<Duration>,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(15),
            keepalive: Some(Duration::from_secs(30)),
        }
    }
}

/// Where the session is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Authenticating,
    /// Shell running; output flows.
    Connected,
}

/// One keyboard-interactive prompt line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KbdPrompt {
    pub text: String,
    /// `false` for secrets: show the answer masked.
    pub echo: bool,
}

/// A question for the user. Answer through `reply`; dropping it counts as Cancel. While a
/// prompt is open the session waits (its connect timeout is paused).
pub enum Prompt {
    /// First connection to this host (or a new key type): show the SHA-256 fingerprint and
    /// ask whether to trust it. `true` trusts it; the session then sends [`Event::NewHostKey`].
    UnknownHostKey {
        host: String,
        port: u16,
        key_type: String,
        fingerprint: String,
        other_types_known: bool,
        reply: oneshot::Sender<bool>,
    },
    /// The password for `user`; `retry` after a wrong one. `None` cancels.
    Password {
        user: String,
        retry: bool,
        reply: oneshot::Sender<Option<SecretString>>,
    },
    /// The passphrase of a private key; `key` names it (a file name, or "stored key").
    KeyPassphrase {
        key: String,
        retry: bool,
        reply: oneshot::Sender<Option<SecretString>>,
    },
    /// Server prompts (for example a one-time code). Answer each prompt in order.
    KeyboardInteractive {
        name: String,
        instructions: String,
        prompts: Vec<KbdPrompt>,
        reply: oneshot::Sender<Option<Vec<SecretString>>>,
    },
}

impl fmt::Debug for Prompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownHostKey { .. } => "Prompt::UnknownHostKey",
            Self::Password { .. } => "Prompt::Password",
            Self::KeyPassphrase { .. } => "Prompt::KeyPassphrase",
            Self::KeyboardInteractive { .. } => "Prompt::KeyboardInteractive",
        })
    }
}

/// Why a session ended. `Display` gives one plain sentence for the tab.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CloseReason {
    #[error("The remote shell ended.")]
    Exited,
    #[error("You closed the session.")]
    ByUser,
    #[error("Login failed: {0}")]
    AuthFailed(String),
    #[error("You did not trust the server's host key.")]
    HostKeyRejected,
    #[error("The server's host key has changed. The connection was blocked to keep you safe.")]
    HostKeyChanged,
    #[error("The server could not be reached in time.")]
    Timeout,
    #[error("The connection was lost: {0}")]
    Network(String),
    #[error("{0}")]
    Other(String),
}

/// Something that happened in a session.
#[derive(Debug)]
pub enum Event {
    Status(Status),
    Prompt(Prompt),
    /// The server's pre-login banner, as plain text.
    Banner(String),
    /// The user trusted a new host key: save it in the vault's known hosts.
    NewHostKey(KnownHost),
    /// The server offered a different key than the known one; the connection was refused.
    /// Show both fingerprints in a red warning (spec F9).
    HostKeyChanged {
        host: String,
        port: u16,
        key_type: String,
        known_fingerprint: String,
        offered_fingerprint: String,
    },
    /// The remote command or shell exited with this status.
    ExitStatus(u32),
    /// The session is over; no more events follow.
    Closed(CloseReason),
}

/// Receives server output (stdout and stderr of the shell, in order). Called on the
/// session's task; keep it quick (the terminal parser is fine).
pub trait OutputSink: Send + Sync + 'static {
    fn output(&self, data: &[u8]);
}

/// Sends commands to a running session. Cheap to clone. Commands after the session closed
/// are ignored.
#[derive(Clone)]
pub struct SessionHandle {
    _private: Arc<()>,
}

impl fmt::Debug for SessionHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionHandle")
    }
}

impl SessionHandle {
    /// Sends bytes to the shell: keyboard input, pasted text, terminal replies.
    pub fn send(&self, bytes: Vec<u8>) {
        let _ = bytes;
        unimplemented!("ssh worker")
    }

    /// Tells the server the new PTY size (spec F3: "Terminal resize sends the new size to the
    /// server immediately").
    pub fn resize(&self, size: PtySize) {
        let _ = size;
        unimplemented!("ssh worker")
    }

    /// Closes the session (the receiver then gets `Closed(ByUser)`).
    pub fn close(&self) {
        unimplemented!("ssh worker")
    }

    /// True once the session has ended.
    pub fn is_closed(&self) -> bool {
        unimplemented!("ssh worker")
    }
}

/// Starts one session task on `runtime`. Events arrive on the returned receiver, starting
/// with `Status(Connecting)` and always ending with exactly one `Closed`.
pub fn start(
    runtime: &tokio::runtime::Handle,
    params: ConnectParams,
    output: Arc<dyn OutputSink>,
) -> (SessionHandle, mpsc::UnboundedReceiver<Event>) {
    let _ = (runtime, params, output);
    unimplemented!("ssh worker")
}

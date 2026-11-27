//! One SSH session: connect, verify the host key, authenticate, open a PTY and a shell,
//! then pump data until it closes.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use shellf_core::{KnownHost, SecretString};
use tokio::sync::{Notify, mpsc, oneshot};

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
    shared: Arc<Shared>,
}

/// State shared between the handles and the session task.
pub(crate) struct Shared {
    pub(crate) commands: mpsc::UnboundedSender<Command>,
    pub(crate) closed: AtomicBool,
    pub(crate) close: Notify,
}

/// A command for the session task, in the order the app sent it.
pub(crate) enum Command {
    Input(Vec<u8>),
    Resize(PtySize),
}

impl fmt::Debug for SessionHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionHandle")
    }
}

impl SessionHandle {
    /// Sends bytes to the shell: keyboard input, pasted text, terminal replies.
    pub fn send(&self, bytes: Vec<u8>) {
        if !self.is_closed() {
            let _ = self.shared.commands.send(Command::Input(bytes));
        }
    }

    /// Tells the server the new PTY size (spec F3: "Terminal resize sends the new size to the
    /// server immediately").
    pub fn resize(&self, size: PtySize) {
        if !self.is_closed() {
            let _ = self.shared.commands.send(Command::Resize(size));
        }
    }

    /// Closes the session (the receiver then gets `Closed(ByUser)`).
    pub fn close(&self) {
        // `notify_one` keeps a permit, so a close before the task waits is not lost.
        self.shared.close.notify_one();
    }

    /// True once the session has ended.
    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }
}

/// Starts one session task on `runtime`. Events arrive on the returned receiver, starting
/// with `Status(Connecting)` and always ending with exactly one `Closed`.
pub fn start(
    runtime: &tokio::runtime::Handle,
    params: ConnectParams,
    output: Arc<dyn OutputSink>,
) -> (SessionHandle, mpsc::UnboundedReceiver<Event>) {
    let (events, receiver) = mpsc::unbounded_channel();
    let (commands, command_rx) = mpsc::unbounded_channel();
    let shared = Arc::new(Shared {
        commands,
        closed: AtomicBool::new(false),
        close: Notify::new(),
    });
    let _ = events.send(Event::Status(Status::Connecting));
    runtime.spawn(crate::task::run(
        params,
        output,
        events,
        command_rx,
        Arc::clone(&shared),
    ));
    (SessionHandle { shared }, receiver)
}

/// A plain sentence for a connection error, without host names or addresses.
pub(crate) fn russh_error_message(error: &russh::Error) -> String {
    use russh::Error as E;
    match error {
        E::IO(e) => io_error_message(e),
        E::Disconnect | E::HUP | E::RecvError | E::SendError => {
            "The server closed the connection.".to_owned()
        }
        E::KeepaliveTimeout | E::ConnectionTimeout | E::InactivityTimeout => {
            "The server stopped responding.".to_owned()
        }
        E::NoCommonAlgo { kind, .. } => format!(
            "The server offers no {} algorithm shellf accepts. Turning on \"allow legacy \
             algorithms\" for this session may help.",
            match kind {
                russh::AlgorithmKind::Kex => "key exchange",
                russh::AlgorithmKind::Key => "host key",
                russh::AlgorithmKind::Cipher => "cipher",
                russh::AlgorithmKind::Compression => "compression",
                russh::AlgorithmKind::Mac => "MAC",
            }
        ),
        E::Version => "The server did not answer like an SSH server.".to_owned(),
        E::WrongServerSig | E::PacketAuth | E::DecryptionError => {
            "The connection failed a security check.".to_owned()
        }
        _ => "An SSH protocol error occurred.".to_owned(),
    }
}

/// A plain sentence for a socket error (the OS text can name the address, so it is not used).
pub(crate) fn io_error_message(error: &std::io::Error) -> String {
    use std::io::ErrorKind as K;
    match error.kind() {
        K::ConnectionRefused => "The server refused the connection.",
        K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe | K::UnexpectedEof => {
            "The server closed the connection."
        }
        K::TimedOut => "The server stopped responding.",
        K::HostUnreachable | K::NetworkUnreachable | K::AddrNotAvailable => {
            "The server cannot be reached from this network."
        }
        K::NetworkDown => "The network is down.",
        _ => "A network error occurred.",
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_hides_machine_data_and_secrets() {
        let params = ConnectParams {
            label: "session-7".into(),
            host: "secret-host.example.com".into(),
            port: 22,
            user: "alice-user".into(),
            auth: AuthPlan::Password(Some(SecretString::from("hunter2-pass"))),
            term: "xterm-256color".into(),
            pty: PtySize {
                cols: 80,
                rows: 24,
                width_px: 0,
                height_px: 0,
            },
            known_hosts: vec![KnownHost {
                host: "secret-host.example.com".into(),
                port: 22,
                key_type: "ssh-ed25519".into(),
                public_key: "AAAAKEYDATA".into(),
                added_unix_ms: 0,
            }],
            timeouts: Timeouts::default(),
            allow_legacy: false,
        };
        let printed = format!("{params:?}");
        assert!(printed.contains("session-7"), "{printed}");
        for leak in ["secret-host", "alice-user", "hunter2", "AAAAKEYDATA"] {
            assert!(!printed.contains(leak), "{printed}");
        }

        let plans = [
            AuthPlan::Password(Some(SecretString::from("hunter2-pass"))),
            AuthPlan::Key(KeySource::Vault(SecretString::from("-----BEGIN hunter2"))),
            AuthPlan::Key(KeySource::File("C:/Users/alice-user/.ssh/id".into())),
            AuthPlan::Agent,
            AuthPlan::KeyboardInteractive,
            AuthPlan::Auto,
        ];
        for plan in &plans {
            let printed = format!("{plan:?}");
            assert!(printed.starts_with("AuthPlan::"), "{printed}");
            assert!(!printed.contains("hunter2") && !printed.contains("alice"));
        }

        let (tx, _rx) = oneshot::channel();
        let prompt = Prompt::UnknownHostKey {
            host: "secret-host".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            fingerprint: "SHA256:abc".into(),
            other_types_known: false,
            reply: tx,
        };
        assert_eq!(format!("{prompt:?}"), "Prompt::UnknownHostKey");
        let (tx, _rx) = oneshot::channel();
        let prompt = Prompt::Password {
            user: "alice-user".into(),
            retry: true,
            reply: tx,
        };
        assert_eq!(format!("{prompt:?}"), "Prompt::Password");
        let (tx, _rx) = oneshot::channel();
        let prompt = Prompt::KeyboardInteractive {
            name: "n".into(),
            instructions: "alice-user".into(),
            prompts: vec![KbdPrompt {
                text: "Code".into(),
                echo: false,
            }],
            reply: tx,
        };
        assert_eq!(format!("{prompt:?}"), "Prompt::KeyboardInteractive");
        let event = Event::Prompt(prompt);
        assert!(!format!("{event:?}").contains("alice"));
    }

    #[test]
    fn error_messages_never_carry_the_os_text() {
        let e = std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "connect to 10.1.2.3 failed",
        );
        assert_eq!(io_error_message(&e), "The server refused the connection.");
        let e = russh::Error::IO(std::io::Error::other("10.1.2.3"));
        assert!(!russh_error_message(&e).contains("10.1.2.3"));
    }

    #[tokio::test]
    async fn handle_commands_after_close_are_ignored() {
        let (commands, mut rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            commands,
            closed: AtomicBool::new(true),
            close: Notify::new(),
        });
        let handle = SessionHandle { shared };
        handle.send(b"ls".to_vec());
        handle.resize(PtySize {
            cols: 1,
            rows: 1,
            width_px: 0,
            height_px: 0,
        });
        assert!(handle.is_closed());
        assert!(rx.try_recv().is_err());
    }
}

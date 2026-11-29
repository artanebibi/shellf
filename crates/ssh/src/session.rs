//! One SSH session: connect, verify the host key, authenticate, open a PTY and a shell,
//! then pump data until it closes.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use shellf_core::{KnownHost, SecretString};
use tokio::sync::{Notify, mpsc, oneshot, watch};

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
    /// Ask the server for zlib compression (spec F2 "Connection"). Off by default.
    pub compression: bool,
    /// What to do once logged in (spec F2 "On login").
    pub on_login: LoginActions,
    /// Jump hosts, first one first (like OpenSSH's `ProxyJump`). Each hop is reached through
    /// a `direct-tcpip` channel of the one before; the target through the last one.
    pub jumps: Vec<Hop>,
    /// A proxy for the first hop (the first jump host, or the target without jumps).
    pub proxy: Option<crate::proxy::Proxy>,
}

/// One jump host: its own address, login and host key check.
pub struct Hop {
    /// The saved session's name, used in error texts the user sees (never in logs).
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthPlan,
    pub allow_legacy: bool,
}

impl fmt::Debug for Hop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Hop")
    }
}

/// Spec F2 "On login". The default opens a login shell. `Debug` hides the command and the
/// variables (machine data).
#[derive(Clone, Default)]
pub struct LoginActions {
    /// Remote environment variables (name, value), sent before the shell or command starts.
    /// Servers ignore names their `AcceptEnv` does not allow; that is not an error.
    pub env: Vec<(String, String)>,
    /// Run this command (an `exec` request with the PTY) instead of the login shell.
    pub command: Option<String>,
    /// After the command ends, open a login shell on the same connection instead of
    /// closing the session.
    pub stay_open: bool,
}

impl fmt::Debug for LoginActions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginActions")
            .field("env", &self.env.len())
            .field("command", &self.command.as_ref().map(|_| "[masked]"))
            .field("stay_open", &self.stay_open)
            .finish()
    }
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
        /// The wrong one was the saved password (not one the user typed).
        saved_rejected: bool,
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
    /// A server round trip during login took longer than the connect timeout.
    #[error("The server stopped answering during login.")]
    LoginTimeout,
    /// The "On login" command ended (without "stay open"): its exit status, or `None` when
    /// the server sent none (for example, the command was killed by a signal).
    #[error("{}", command_exited_message(*.0))]
    CommandExited(Option<u32>),
    #[error("The connection was lost: {0}")]
    Network(String),
    /// The proxy handshake failed (one plain sentence).
    #[error("Proxy: {0}")]
    Proxy(String),
    /// A jump host failed; `name` is its saved session's name.
    #[error("Jump host \"{name}\": {reason}")]
    Jump {
        name: String,
        reason: Box<CloseReason>,
    },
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
    /// The prompts and host key events that follow are for this jump host (by name), or for
    /// the target itself (`None`). Sent before each hop when the session has jump hosts.
    Hop(Option<String>),
    /// The session is over; no more events follow.
    Closed(CloseReason),
}

/// The logged-in connection, shared with tunnels and file transfers.
pub(crate) type ConnHandle = Arc<russh::client::Handle<crate::task::Client>>;

/// Where the connection is, for tunnels and the file panel.
#[derive(Clone)]
pub(crate) enum Conn {
    /// Not logged in yet.
    Pending,
    /// Logged in.
    Up(ConnHandle),
    /// The session has ended.
    Ended,
}

/// A byte stream to the server's SFTP subsystem (spec F6), for `shellf-sftp`.
pub type SubsystemStream = russh::ChannelStream<russh::client::Msg>;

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

/// The most input bytes that may wait for the server (see [`Shared::queue_input`]).
pub(crate) const MAX_PENDING_INPUT: usize = 1024 * 1024;

/// State shared between the handles and the session task.
pub(crate) struct Shared {
    /// The session label, for log lines.
    pub(crate) label: String,
    pub(crate) commands: mpsc::UnboundedSender<Command>,
    pub(crate) closed: AtomicBool,
    pub(crate) close: Notify,
    /// Input bytes queued by [`SessionHandle::send`] and not yet handed to the connection.
    pub(crate) pending_input: AtomicUsize,
    /// Set once the "input dropped" warning was logged.
    pub(crate) overflow_logged: AtomicBool,
    /// The connection once logged in.
    pub(crate) conn: watch::Sender<Conn>,
    /// The remote forwards the user asked for.
    pub(crate) forwards: crate::tunnel::Forwards,
    pub(crate) runtime: tokio::runtime::Handle,
}

impl Shared {
    pub(crate) fn new(
        label: String,
        commands: mpsc::UnboundedSender<Command>,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self {
            conn: watch::channel(Conn::Pending).0,
            forwards: Arc::default(),
            runtime,
            label,
            commands,
            closed: AtomicBool::new(false),
            close: Notify::new(),
            pending_input: AtomicUsize::new(0),
            overflow_logged: AtomicBool::new(false),
        }
    }

    /// Queues input for the writer task. A server that floods terminal queries (each one
    /// makes the terminal send a reply) while never reading could otherwise grow the queue
    /// without bound, so input is dropped while [`MAX_PENDING_INPUT`] bytes are already
    /// waiting. A single larger send (a big paste) is still accepted when nothing is waiting.
    /// Returns whether the bytes were queued.
    pub(crate) fn queue_input(&self, bytes: Vec<u8>) -> bool {
        let len = bytes.len();
        let reserved =
            self.pending_input
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |pending| {
                    (pending == 0 || pending.saturating_add(len) <= MAX_PENDING_INPUT)
                        .then(|| pending.saturating_add(len))
                });
        if reserved.is_err() {
            if !self.overflow_logged.swap(true, Ordering::AcqRel) {
                log::warn!(
                    "[{}] the server is not reading input; dropping input until it does",
                    self.label
                );
            }
            return false;
        }
        if self.commands.send(Command::Input(bytes)).is_err() {
            self.input_sent(len);
            return false;
        }
        true
    }

    /// The writer task handed `len` queued bytes to the connection.
    pub(crate) fn input_sent(&self, len: usize) {
        let _ = self
            .pending_input
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |pending| {
                Some(pending.saturating_sub(len))
            });
    }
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
    ///
    /// While the server is not reading and 1 MiB is already waiting, further input is
    /// dropped (this protects against a server that floods terminal queries).
    pub fn send(&self, bytes: Vec<u8>) {
        if !self.is_closed() && !bytes.is_empty() {
            self.shared.queue_input(bytes);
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

    /// Starts a tunnel on this session's connection (spec F7). It waits for the login, runs
    /// until stopped (or the handle is dropped) and ends with the session.
    pub fn start_tunnel(&self, spec: crate::tunnel::TunnelSpec) -> crate::tunnel::TunnelHandle {
        crate::tunnel::start(
            &self.shared.runtime,
            self.shared.label.clone(),
            self.shared.conn.subscribe(),
            Arc::clone(&self.shared.forwards),
            spec,
        )
    }

    /// Opens a channel to the server's SFTP subsystem (spec F6) once the session is logged
    /// in. Errors are plain sentences. Run it on the tokio runtime.
    pub fn open_sftp(
        &self,
    ) -> impl std::future::Future<Output = Result<SubsystemStream, String>> + Send + 'static {
        let mut conn = self.shared.conn.subscribe();
        let label = self.shared.label.clone();
        async move {
            let Some(handle) = crate::tunnel::connection(&mut conn).await else {
                return Err("The session has ended.".to_owned());
            };
            let opened = tokio::time::timeout(Duration::from_secs(30), async {
                let mut channel = handle.channel_open_session().await.ok()?;
                channel.request_subsystem(true, "sftp").await.ok()?;
                loop {
                    match channel.wait().await? {
                        russh::ChannelMsg::Success => return Some(channel),
                        russh::ChannelMsg::Failure | russh::ChannelMsg::Close => return None,
                        _ => {}
                    }
                }
            })
            .await;
            match opened {
                Ok(Some(channel)) => {
                    log::info!("[{label}] file transfer channel open");
                    Ok(channel.into_stream())
                }
                Ok(None) => Err("The server does not offer SFTP file transfer.".to_owned()),
                Err(_) => Err("The server did not answer the file transfer request.".to_owned()),
            }
        }
    }
}

impl SessionHandle {
    /// Runs `command` in a new channel on this session's connection once it is logged in
    /// (remote monitoring, decision 141) and returns its output stream (stdout). The channel
    /// closes when the stream is dropped or the session ends. Errors are plain sentences.
    pub fn open_exec(
        &self,
        command: String,
    ) -> impl std::future::Future<Output = Result<SubsystemStream, String>> + Send + 'static {
        let mut conn = self.shared.conn.subscribe();
        async move {
            let Some(handle) = crate::tunnel::connection(&mut conn).await else {
                return Err("The session has ended.".to_owned());
            };
            let opened = tokio::time::timeout(Duration::from_secs(30), async {
                let channel = handle.channel_open_session().await.ok()?;
                channel.exec(true, command).await.ok()?;
                let mut channel = channel;
                loop {
                    match channel.wait().await? {
                        russh::ChannelMsg::Success => return Some(channel),
                        russh::ChannelMsg::Failure | russh::ChannelMsg::Close => return None,
                        _ => {}
                    }
                }
            })
            .await;
            match opened {
                Ok(Some(channel)) => Ok(channel.into_stream()),
                Ok(None) => Err("The server refused to run the command.".to_owned()),
                Err(_) => Err("The server did not answer the command request.".to_owned()),
            }
        }
    }

    /// Asks the server to open a TCP connection to `host:port` and closes it again (spec
    /// F14: a machine behind this jump host is checked through its open connection).
    /// `None` while the session is not logged in (or has ended): nothing was tried.
    /// `Some(Ok(time))` when the server reached the port, `Some(Err(()))` when it could not
    /// or did not answer within `timeout`.
    pub fn probe_port(
        &self,
        host: String,
        port: u16,
        timeout: Duration,
    ) -> impl std::future::Future<Output = Option<Result<Duration, ()>>> + Send + 'static {
        let conn = self.shared.conn.subscribe();
        async move {
            let handle = match &*conn.borrow() {
                Conn::Up(handle) => Arc::clone(handle),
                Conn::Pending | Conn::Ended => return None,
            };
            let started = std::time::Instant::now();
            let opened = tokio::time::timeout(
                timeout,
                handle.channel_open_direct_tcpip(host, u32::from(port), "127.0.0.1", 0),
            )
            .await;
            match opened {
                Ok(Ok(channel)) => {
                    let elapsed = started.elapsed();
                    let _ = channel.close().await;
                    Some(Ok(elapsed))
                }
                Ok(Err(_)) | Err(_) => Some(Err(())),
            }
        }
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
    let shared = Arc::new(Shared::new(params.label.clone(), commands, runtime.clone()));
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

/// The tab text for [`CloseReason::CommandExited`].
fn command_exited_message(status: Option<u32>) -> String {
    match status {
        Some(0) => "The login command finished (exit status 0).".to_owned(),
        Some(code) => format!("The login command ended with exit status {code}."),
        None => "The login command ended without an exit status.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_and_login_close_reasons_read_plainly() {
        assert_eq!(
            CloseReason::CommandExited(Some(0)).to_string(),
            "The login command finished (exit status 0)."
        );
        assert_eq!(
            CloseReason::CommandExited(Some(3)).to_string(),
            "The login command ended with exit status 3."
        );
        assert_eq!(
            CloseReason::CommandExited(None).to_string(),
            "The login command ended without an exit status."
        );
        assert_eq!(
            CloseReason::LoginTimeout.to_string(),
            "The server stopped answering during login."
        );
    }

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
            compression: false,
            on_login: LoginActions::default(),
            jumps: Vec::new(),
            proxy: None,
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
            saved_rejected: false,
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

    fn queued_bytes(rx: &mut mpsc::UnboundedReceiver<Command>) -> Vec<usize> {
        let mut sizes = Vec::new();
        while let Ok(command) = rx.try_recv() {
            if let Command::Input(bytes) = command {
                sizes.push(bytes.len());
            }
        }
        sizes
    }

    fn test_shared(commands: mpsc::UnboundedSender<Command>) -> Shared {
        let rt = Box::leak(Box::new(
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("runtime"),
        ));
        Shared::new("test".into(), commands, rt.handle().clone())
    }

    #[test]
    fn input_waiting_for_the_server_is_capped() {
        let (commands, mut rx) = mpsc::unbounded_channel();
        let shared = Arc::new(test_shared(commands));
        let handle = SessionHandle {
            shared: Arc::clone(&shared),
        };
        // A flood of small terminal replies while the server never reads.
        for _ in 0..200_000 {
            handle.send(b"\x1b[?1;2c".to_vec());
        }
        let queued: usize = queued_bytes(&mut rx).iter().sum();
        assert!(queued <= MAX_PENDING_INPUT, "{queued}");
        assert!(queued > MAX_PENDING_INPUT - 16, "{queued}");
        assert!(shared.overflow_logged.load(Ordering::Acquire));

        // Once the writer has sent the queued bytes, input flows again.
        shared.input_sent(queued);
        handle.send(b"ls\r".to_vec());
        assert_eq!(queued_bytes(&mut rx), [3]);
    }

    #[test]
    fn a_big_paste_goes_through_when_nothing_is_waiting() {
        let (commands, mut rx) = mpsc::unbounded_channel();
        let handle = SessionHandle {
            shared: Arc::new(test_shared(commands)),
        };
        handle.send(vec![b'x'; 3 * MAX_PENDING_INPUT]);
        // While it waits, more input is dropped...
        handle.send(b"y".to_vec());
        assert_eq!(queued_bytes(&mut rx), [3 * MAX_PENDING_INPUT]);
        // ...and keystrokes work again once it was sent.
        handle.shared.input_sent(3 * MAX_PENDING_INPUT);
        handle.send(b"y".to_vec());
        assert_eq!(queued_bytes(&mut rx), [1]);
    }

    #[test]
    fn keystrokes_queue_normally() {
        let (commands, mut rx) = mpsc::unbounded_channel();
        let handle = SessionHandle {
            shared: Arc::new(test_shared(commands)),
        };
        for key in [b"l", b"s", b"\r"] {
            handle.send(key.to_vec());
        }
        assert_eq!(queued_bytes(&mut rx), [1, 1, 1]);
    }

    #[tokio::test]
    async fn handle_commands_after_close_are_ignored() {
        let (commands, mut rx) = mpsc::unbounded_channel();
        let shared = Arc::new(test_shared(commands));
        shared.closed.store(true, Ordering::Release);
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

//! The session task: connect (with a connect timeout that pauses while the user answers a
//! prompt), check the host key, log in, open the PTY and shell, then pump data.

use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh::client::{self, ChannelOpenHandle, Msg};
use russh::keys::{PublicKeyBase64, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, ChannelWriteHalf, Disconnect};
use shellf_core::KnownHost;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::auth::{self, AuthContext};
use crate::known_hosts::{HostKeyCheck, check_host_key, fingerprint_sha256};
use crate::session::{
    CloseReason, Command, ConnectParams, Event, OutputSink, Prompt, PtySize, Shared, Status,
    io_error_message, russh_error_message,
};

/// The russh client handler: checks the host key and passes the banner on.
struct Client {
    label: String,
    host: String,
    port: u16,
    known_hosts: Vec<KnownHost>,
    events: mpsc::UnboundedSender<Event>,
    /// True while a prompt is open: the connect timeout is paused.
    paused: watch::Sender<bool>,
    /// Why the host key was refused, read by the task when the connect fails.
    refusal: Arc<Mutex<Option<CloseReason>>>,
}

impl Client {
    fn refuse(&self, reason: CloseReason) -> Result<bool, russh::Error> {
        if let Ok(mut slot) = self.refusal.lock() {
            *slot = Some(reason);
        }
        Ok(false)
    }
}

/// Refuses a channel the server tried to open. shellf never asks for agent or X11 forwarding
/// or remote port forwards, so a server has no reason to open any channel towards us.
async fn refuse_channel(label: &str, kind: &str, reply: ChannelOpenHandle) {
    log::warn!("[{label}] refused a {kind} channel opened by the server");
    reply
        .reject(ChannelOpenFailure::AdministrativelyProhibited)
        .await;
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

impl client::Handler for Client {
    type Error = russh::Error;

    // Channels opened by the server. russh accepts these by default; shellf refuses all of
    // them (unknown channel types are already refused by russh).

    async fn server_channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        refuse_channel(&self.label, "session", reply).await;
        Ok(())
    }

    async fn server_channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        _host_to_connect: &str,
        _port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        refuse_channel(&self.label, "direct-tcpip", reply).await;
        Ok(())
    }

    async fn server_channel_open_direct_streamlocal(
        &mut self,
        _channel: Channel<Msg>,
        _socket_path: &str,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        refuse_channel(&self.label, "direct-streamlocal", reply).await;
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        _channel: Channel<Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        refuse_channel(&self.label, "X11", reply).await;
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        _connected_address: &str,
        _connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        refuse_channel(&self.label, "forwarded-tcpip", reply).await;
        Ok(())
    }

    async fn server_channel_open_forwarded_streamlocal(
        &mut self,
        _channel: Channel<Msg>,
        _socket_path: &str,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        refuse_channel(&self.label, "forwarded-streamlocal", reply).await;
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        _channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        refuse_channel(&self.label, "agent", reply).await;
        Ok(())
    }

    async fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let _ = self.events.send(Event::Banner(banner.to_owned()));
        Ok(())
    }

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = server_public_key else {
            // We never ask for host certificates, so a server should not send one.
            return self.refuse(CloseReason::Other(
                "The server sent a host certificate, which shellf does not support yet.".to_owned(),
            ));
        };
        let key_type = key.algorithm().as_str().to_owned();
        let public_key = key.public_key_base64();
        let offered_fingerprint = fingerprint_sha256(&public_key).unwrap_or_default();
        match check_host_key(
            &self.known_hosts,
            &self.host,
            self.port,
            &key_type,
            &public_key,
        ) {
            HostKeyCheck::Trusted => Ok(true),
            HostKeyCheck::Unknown { other_types_known } => {
                log::info!("[{}] unknown host key, asking the user", self.label);
                let (reply, answer) = oneshot::channel();
                let _ = self.paused.send(true);
                let sent = self.events.send(Event::Prompt(Prompt::UnknownHostKey {
                    host: self.host.clone(),
                    port: self.port,
                    key_type: key_type.clone(),
                    fingerprint: offered_fingerprint,
                    other_types_known,
                    reply,
                }));
                let trusted = sent.is_ok() && answer.await.unwrap_or(false);
                let _ = self.paused.send(false);
                if !trusted {
                    log::info!("[{}] host key rejected", self.label);
                    return self.refuse(CloseReason::HostKeyRejected);
                }
                let _ = self.events.send(Event::NewHostKey(KnownHost {
                    host: self.host.clone(),
                    port: self.port,
                    key_type,
                    public_key,
                    added_unix_ms: now_unix_ms(),
                }));
                Ok(true)
            }
            HostKeyCheck::Changed { known } => {
                log::warn!("[{}] host key changed, connection blocked", self.label);
                let _ = self.events.send(Event::HostKeyChanged {
                    host: self.host.clone(),
                    port: self.port,
                    key_type,
                    known_fingerprint: fingerprint_sha256(&known.public_key).unwrap_or_default(),
                    offered_fingerprint,
                });
                self.refuse(CloseReason::HostKeyChanged)
            }
        }
    }
}

/// Runs `fut` with a time limit that does not count while `paused` is true. `None` on timeout.
pub(crate) async fn with_pausable_timeout<F: Future>(
    fut: F,
    limit: Duration,
    mut paused: watch::Receiver<bool>,
) -> Option<F::Output> {
    tokio::pin!(fut);
    let mut remaining = limit;
    let mut watching = true;
    loop {
        if watching && *paused.borrow_and_update() {
            tokio::select! {
                out = &mut fut => return Some(out),
                changed = paused.changed() => watching = changed.is_ok(),
            }
            continue;
        }
        let started = Instant::now();
        tokio::select! {
            out = &mut fut => return Some(out),
            () = tokio::time::sleep(remaining) => return None,
            changed = paused.changed(), if watching => {
                watching = changed.is_ok();
                remaining = remaining.saturating_sub(started.elapsed());
            }
        }
    }
}

/// The task body: always sends exactly one `Closed` at the end.
pub(crate) async fn run(
    params: ConnectParams,
    output: Arc<dyn OutputSink>,
    events: mpsc::UnboundedSender<Event>,
    commands: mpsc::UnboundedReceiver<Command>,
    shared: Arc<Shared>,
) {
    let label = params.label.clone();
    log::info!("[{label}] connecting");
    let mut slot: Option<client::Handle<Client>> = None;
    let reason = {
        let session = session(params, output, &events, commands, &shared, &mut slot);
        tokio::pin!(session);
        tokio::select! {
            reason = &mut session => reason,
            () = shared.close.notified() => CloseReason::ByUser,
        }
    };
    if let Some(handle) = slot.take() {
        // Say goodbye politely, but never hang on it.
        let bye = handle.disconnect(Disconnect::ByApplication, "", "en");
        let _ = tokio::time::timeout(Duration::from_secs(2), bye).await;
    }
    log::info!("[{label}] closed: {reason:?}");
    shared.closed.store(true, Ordering::Release);
    let _ = events.send(Event::Closed(reason));
}

async fn session(
    params: ConnectParams,
    output: Arc<dyn OutputSink>,
    events: &mpsc::UnboundedSender<Event>,
    commands: mpsc::UnboundedReceiver<Command>,
    shared: &Arc<Shared>,
    slot: &mut Option<client::Handle<Client>>,
) -> CloseReason {
    match session_inner(params, output, events, commands, shared, slot).await {
        Ok(reason) | Err(reason) => reason,
    }
}

async fn session_inner(
    params: ConnectParams,
    output: Arc<dyn OutputSink>,
    events: &mpsc::UnboundedSender<Event>,
    commands: mpsc::UnboundedReceiver<Command>,
    shared: &Arc<Shared>,
    slot: &mut Option<client::Handle<Client>>,
) -> Result<CloseReason, CloseReason> {
    let ConnectParams {
        label,
        host,
        port,
        user,
        auth: plan,
        term,
        pty,
        known_hosts,
        timeouts,
        allow_legacy,
        compression,
        on_login,
    } = params;

    let config = Arc::new(client::Config {
        preferred: crate::algorithms::preferred(allow_legacy, compression),
        keepalive_interval: timeouts.keepalive,
        keepalive_max: 3,
        nodelay: true,
        ..Default::default()
    });
    let (paused, paused_rx) = watch::channel(false);
    let refusal = Arc::new(Mutex::new(None));
    let handler = Client {
        label: label.clone(),
        host: host.clone(),
        port,
        known_hosts,
        events: events.clone(),
        paused,
        refusal: Arc::clone(&refusal),
    };

    // IPv6 literals may come with brackets; the resolver wants them without.
    let connect_host = host
        .trim()
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host.trim())
        .to_owned();
    let connect = async {
        let addrs: Vec<_> = tokio::net::lookup_host((connect_host.as_str(), port))
            .await
            .map_err(|_| CloseReason::Network("The server name could not be found.".to_owned()))?
            .collect();
        if addrs.is_empty() {
            return Err(CloseReason::Network(
                "The server name could not be found.".to_owned(),
            ));
        }
        let stream = tokio::net::TcpStream::connect(&addrs[..])
            .await
            .map_err(|e| CloseReason::Network(io_error_message(&e)))?;
        if stream.set_nodelay(true).is_err() {
            log::debug!("[{label}] could not turn off Nagle");
        }
        log::info!("[{label}] TCP connected, key exchange");
        client::connect_stream(config, stream, handler)
            .await
            .map_err(|e| {
                refusal
                    .lock()
                    .ok()
                    .and_then(|mut r| r.take())
                    .unwrap_or_else(|| CloseReason::Network(russh_error_message(&e)))
            })
    };
    let handle = match with_pausable_timeout(connect, timeouts.connect, paused_rx).await {
        None => return Err(CloseReason::Timeout),
        Some(result) => result?,
    };
    let handle = slot.insert(handle);

    let _ = events.send(Event::Status(Status::Authenticating));
    log::info!("[{label}] authenticating");
    let ctx = AuthContext {
        events,
        user: &user,
        label: &label,
        allow_legacy,
        limit: timeouts.connect,
    };
    auth::authenticate(handle, plan, &ctx).await?;

    let env = valid_env(&on_login.env);
    if !on_login.env.is_empty() {
        log::info!(
            "[{label}] sending {} environment variable(s), skipped {}",
            env.len(),
            on_login.env.len() - env.len()
        );
    }
    // The writer task owns the receiver while a channel is open; a lock lets the login shell
    // after a command ("stay open") take it over, with any input typed in between.
    let commands = Arc::new(tokio::sync::Mutex::new(commands));
    let size = Arc::new(Mutex::new(pty));
    let mut start = match on_login.command.as_deref() {
        Some(command) => Start::Command(command),
        None => Start::Shell,
    };
    loop {
        let current = size.lock().map(|s| *s).unwrap_or(pty);
        // The channel and its requests get the connect timeout too (decision 066).
        let channel = tokio::time::timeout(
            timeouts.connect,
            open_channel(handle, &term, current, &env, start),
        )
        .await
        .map_err(|_| stalled(&label))??;
        let (mut read, write) = channel.split();
        let writer = tokio::spawn(writer(
            write,
            Arc::clone(&commands),
            Arc::clone(&size),
            Arc::clone(shared),
        ));
        let result = pump(
            &label,
            handle,
            &mut read,
            events,
            &*output,
            start,
            timeouts.connect,
        )
        .await;
        writer.abort();
        let _ = writer.await;
        let reason = match (start, result.reason) {
            (Start::Command(_), CloseReason::Exited)
                if on_login.stay_open && !result.session_ended =>
            {
                log::info!("[{label}] login command ended, opening a login shell");
                start = Start::Shell;
                continue;
            }
            (Start::Command(_), CloseReason::Exited) => {
                CloseReason::CommandExited(result.exit_status)
            }
            (_, reason) => reason,
        };
        if result.session_ended {
            *slot = None;
        }
        return Ok(reason);
    }
}

/// The server stopped answering after the login, before the shell ran.
fn stalled(label: &str) -> CloseReason {
    log::warn!("[{label}] the server stopped answering while opening the terminal");
    CloseReason::LoginTimeout
}

/// What a session channel runs.
#[derive(Clone, Copy)]
enum Start<'a> {
    /// The login shell.
    Shell,
    /// The "On login" command (an `exec` request).
    Command(&'a str),
}

/// True for an environment variable name a shell accepts: `[A-Za-z_][A-Za-z0-9_]*`.
fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The variables worth sending: valid names, values without NUL.
fn valid_env(env: &[(String, String)]) -> Vec<(&str, &str)> {
    env.iter()
        .filter(|(name, value)| valid_env_name(name) && !value.contains('\0'))
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

/// Opens a session channel with a PTY, sends the variables and starts the shell or command.
/// The replies to the PTY and start requests arrive in [`pump`].
async fn open_channel(
    handle: &client::Handle<Client>,
    term: &str,
    pty: PtySize,
    env: &[(&str, &str)],
    start: Start<'_>,
) -> Result<Channel<Msg>, CloseReason> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|e| auth::network(&e))?;
    channel
        .request_pty(
            true,
            term,
            u32::from(pty.cols),
            u32::from(pty.rows),
            u32::from(pty.width_px),
            u32::from(pty.height_px),
            &[],
        )
        .await
        .map_err(|e| auth::network(&e))?;
    // No reply wanted: a server whose `AcceptEnv` refuses a name just ignores it.
    for (name, value) in env {
        channel
            .set_env(false, *name, *value)
            .await
            .map_err(|e| auth::network(&e))?;
    }
    match start {
        Start::Shell => channel.request_shell(true).await,
        Start::Command(command) => channel.exec(true, command).await,
    }
    .map_err(|e| auth::network(&e))?;
    Ok(channel)
}

/// Sends input and resizes in order. Its own task, so waiting for the server's window to
/// open never stops output from being read. Remembers the latest size for the next channel.
async fn writer(
    write: ChannelWriteHalf<Msg>,
    commands: Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<Command>>>,
    size: Arc<Mutex<PtySize>>,
    shared: Arc<Shared>,
) {
    let mut commands = commands.lock().await;
    while let Some(command) = commands.recv().await {
        let sent = match command {
            Command::Input(bytes) => {
                let len = bytes.len();
                let sent = write.data_bytes(bytes).await;
                shared.input_sent(len);
                sent
            }
            Command::Resize(new_size) => {
                if let Ok(mut current) = size.lock() {
                    *current = new_size;
                }
                let size = new_size;
                write
                    .window_change(
                        u32::from(size.cols),
                        u32::from(size.rows),
                        u32::from(size.width_px),
                        u32::from(size.height_px),
                    )
                    .await
            }
        };
        if sent.is_err() {
            break;
        }
    }
}

struct PumpResult {
    reason: CloseReason,
    /// The exit status the server reported, if any.
    exit_status: Option<u32>,
    /// The russh connection task has finished (no disconnect message to send).
    session_ended: bool,
}

/// Reads the channel until it closes.
async fn pump(
    label: &str,
    handle: &mut client::Handle<Client>,
    read: &mut russh::ChannelReadHalf,
    events: &mpsc::UnboundedSender<Event>,
    output: &dyn OutputSink,
    start: Start<'_>,
    reply_limit: Duration,
) -> PumpResult {
    // Replies still expected: the PTY request, then the shell or exec request. They must
    // arrive within `reply_limit` (decision 066).
    let mut pending_replies = 2u8;
    let replies_due = tokio::time::sleep(reply_limit);
    tokio::pin!(replies_due);
    let mut exited = false;
    let mut exit_status = None;
    let started = match start {
        Start::Shell => "shell running",
        Start::Command(_) => "login command running",
    };
    let result = |reason, session_ended, exit_status| PumpResult {
        reason,
        exit_status,
        session_ended,
    };
    loop {
        tokio::select! {
            msg = read.wait() => match msg {
                Some(ChannelMsg::Data { data }) => output.output(&data),
                Some(ChannelMsg::ExtendedData { data, .. }) => output.output(&data),
                Some(ChannelMsg::Success) => {
                    pending_replies = pending_replies.saturating_sub(1);
                    if pending_replies == 0 {
                        log::info!("[{label}] {started}");
                        let _ = events.send(Event::Status(Status::Connected));
                    }
                }
                Some(ChannelMsg::Failure) => {
                    let message = match (pending_replies, start) {
                        (2, _) => "The server refused to open a terminal.",
                        (_, Start::Shell) => "The server refused to open a shell.",
                        (_, Start::Command(_)) => "The server refused to run the login command.",
                    };
                    return result(CloseReason::Other(message.to_owned()), false, exit_status);
                }
                Some(ChannelMsg::ExitStatus { exit_status: code }) => {
                    exited = true;
                    exit_status = Some(code);
                    let _ = events.send(Event::ExitStatus(code));
                }
                Some(ChannelMsg::ExitSignal { .. }) => exited = true,
                Some(ChannelMsg::Close) => {
                    return result(CloseReason::Exited, false, exit_status);
                }
                Some(_) => {}
                None => {
                    // The channel is gone without a close: find out whether the connection
                    // dropped.
                    if exited {
                        return result(CloseReason::Exited, false, exit_status);
                    }
                    return match tokio::time::timeout(Duration::from_secs(2), &mut *handle).await {
                        Ok(Ok(())) => result(
                            CloseReason::Network("The server closed the connection.".to_owned()),
                            true,
                            exit_status,
                        ),
                        Ok(Err(e)) => {
                            result(CloseReason::Network(russh_error_message(&e)), true, exit_status)
                        }
                        Err(_) => result(CloseReason::Exited, false, exit_status),
                    };
                }
            },
            () = &mut replies_due, if pending_replies > 0 => {
                return result(stalled(label), false, exit_status);
            }
            ended = &mut *handle => {
                let reason = match ended {
                    _ if exited => CloseReason::Exited,
                    Ok(()) => CloseReason::Network("The server closed the connection.".to_owned()),
                    Err(e) => CloseReason::Network(russh_error_message(&e)),
                };
                return result(reason, true, exit_status);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A russh server in the same process that logs anyone in and then tries to open every
    /// kind of channel towards the client.
    #[tokio::test]
    async fn channels_opened_by_the_server_are_refused() {
        use russh::keys::PrivateKey;
        use russh::keys::ssh_key::private::Ed25519Keypair;
        use russh::server;

        struct Server;
        impl server::Handler for Server {
            type Error = russh::Error;
            async fn auth_none(&mut self, _user: &str) -> Result<server::Auth, Self::Error> {
                Ok(server::Auth::Accept)
            }
        }

        let host_key = PrivateKey::from(Ed25519Keypair::from_seed(&[7; 32]));
        let known = KnownHost {
            host: "test.invalid".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            public_key: host_key.public_key().public_key_base64(),
            added_unix_ms: 0,
        };
        let server_config = Arc::new(server::Config {
            keys: vec![host_key],
            ..Default::default()
        });
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        let running = tokio::spawn(server::run_stream(server_config, server_io, Server));

        let (events, _events_rx) = mpsc::unbounded_channel();
        let (paused, _paused_rx) = watch::channel(false);
        let client = Client {
            label: "test".into(),
            host: "test.invalid".into(),
            port: 22,
            known_hosts: vec![known],
            events,
            paused,
            refusal: Arc::new(Mutex::new(None)),
        };
        let config = Arc::new(client::Config {
            preferred: crate::algorithms::preferred(false, false),
            ..Default::default()
        });
        let mut handle = client::connect_stream(config, client_io, client)
            .await
            .expect("key exchange");
        let running = running.await.expect("join").expect("server session");
        let login = handle.authenticate_none("someone").await.expect("login");
        assert!(login.success());

        let server = running.handle();
        let refused = |result: Result<russh::Channel<server::Msg>, russh::Error>| {
            matches!(
                result,
                Err(russh::Error::ChannelOpenFailure(
                    ChannelOpenFailure::AdministrativelyProhibited
                ))
            )
        };
        assert!(refused(server.channel_open_session().await));
        assert!(refused(server.channel_open_agent().await));
        assert!(refused(server.channel_open_x11("127.0.0.1", 6010).await));
        assert!(refused(
            server
                .channel_open_forwarded_tcpip("127.0.0.1", 8080, "127.0.0.1", 50000)
                .await
        ));
        assert!(refused(
            server
                .channel_open_direct_tcpip("127.0.0.1", 22, "127.0.0.1", 50000)
                .await
        ));
        assert!(refused(
            server
                .channel_open_forwarded_streamlocal("/tmp/x.sock")
                .await
        ));
        assert!(refused(
            server.channel_open_direct_streamlocal("/tmp/x.sock").await
        ));
        // Refusing a channel does not end the connection.
        assert!(!handle.is_closed());
    }

    /// How the login test server behaves.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Behaviour {
        /// Never answers a password (a server that stopped answering).
        StallLogin,
        /// Rejects every password at once.
        Reject,
        /// Accepts the password, then never answers the channel open.
        StallChannel,
    }

    /// A russh server on a local TCP port that rejects `none` and answers as `behaviour`
    /// says.
    async fn login_test_server(behaviour: Behaviour) -> (u16, KnownHost) {
        use russh::keys::PrivateKey;
        use russh::keys::ssh_key::private::Ed25519Keypair;
        use russh::server;

        struct Server {
            behaviour: Behaviour,
        }
        impl server::Handler for Server {
            type Error = russh::Error;
            async fn auth_none(&mut self, _user: &str) -> Result<server::Auth, Self::Error> {
                Ok(server::Auth::reject())
            }
            async fn auth_password(
                &mut self,
                _user: &str,
                _password: &str,
            ) -> Result<server::Auth, Self::Error> {
                match self.behaviour {
                    Behaviour::StallLogin => std::future::pending::<()>().await,
                    Behaviour::StallChannel => return Ok(server::Auth::Accept),
                    Behaviour::Reject => {}
                }
                Ok(server::Auth::Reject {
                    proceed_with_methods: Some(russh::MethodSet::from(
                        &[russh::MethodKind::Password][..],
                    )),
                    partial_success: false,
                })
            }
            async fn channel_open_session(
                &mut self,
                _channel: russh::Channel<server::Msg>,
                _reply: server::ChannelOpenHandle,
                _session: &mut server::Session,
            ) -> Result<(), Self::Error> {
                std::future::pending::<()>().await;
                Ok(())
            }
        }

        let host_key = PrivateKey::from(Ed25519Keypair::from_seed(&[9; 32]));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("address").port();
        let known = KnownHost {
            host: "127.0.0.1".into(),
            port,
            key_type: "ssh-ed25519".into(),
            public_key: host_key.public_key().public_key_base64(),
            added_unix_ms: 0,
        };
        let config = Arc::new(server::Config {
            keys: vec![host_key],
            methods: russh::MethodSet::from(&[russh::MethodKind::Password][..]),
            auth_rejection_time: Duration::ZERO,
            auth_rejection_time_initial: Some(Duration::ZERO),
            ..Default::default()
        });
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            if let Ok(running) = server::run_stream(config, stream, Server { behaviour }).await {
                let _ = running.await;
            }
        });
        (port, known)
    }

    fn login_test_params(port: u16, known: KnownHost, saved: Option<&str>) -> ConnectParams {
        ConnectParams {
            label: "login-test".into(),
            host: "127.0.0.1".into(),
            port,
            user: "someone".into(),
            auth: crate::AuthPlan::Password(saved.map(shellf_core::SecretString::from)),
            term: "xterm-256color".into(),
            pty: PtySize {
                cols: 80,
                rows: 24,
                width_px: 0,
                height_px: 0,
            },
            known_hosts: vec![known],
            timeouts: crate::Timeouts {
                connect: Duration::from_millis(500),
                keepalive: None,
            },
            allow_legacy: false,
            compression: false,
            on_login: crate::LoginActions::default(),
        }
    }

    struct NoOutput;
    impl OutputSink for NoOutput {
        fn output(&self, _data: &[u8]) {}
    }

    /// Decision 065: a server that stops answering during login closes the session plainly.
    #[tokio::test]
    async fn a_server_that_stalls_during_login_times_out() {
        let (port, known) = login_test_server(Behaviour::StallLogin).await;
        let params = login_test_params(port, known, Some("pw"));
        let (_handle, mut events) = crate::start(
            &tokio::runtime::Handle::current(),
            params,
            Arc::new(NoOutput),
        );
        let closed = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(event) = events.recv().await {
                if let Event::Closed(reason) = event {
                    return reason;
                }
            }
            panic!("no Closed event");
        })
        .await
        .expect("the login phase has a time limit");
        assert_eq!(closed, CloseReason::LoginTimeout);
        assert_eq!(
            closed.to_string(),
            "The server stopped answering during login."
        );
    }

    /// Decision 066: a server that never opens the terminal after the login closes the
    /// session plainly instead of staying in "Authenticating".
    #[tokio::test]
    async fn a_server_that_stalls_after_login_times_out() {
        let (port, known) = login_test_server(Behaviour::StallChannel).await;
        let params = login_test_params(port, known, Some("pw"));
        let (_handle, mut events) = crate::start(
            &tokio::runtime::Handle::current(),
            params,
            Arc::new(NoOutput),
        );
        let closed = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(event) = events.recv().await {
                match event {
                    Event::Status(Status::Connected) => panic!("never connected"),
                    Event::Closed(reason) => return reason,
                    _ => {}
                }
            }
            panic!("no Closed event");
        })
        .await
        .expect("opening the terminal has a time limit");
        assert_eq!(closed, CloseReason::LoginTimeout);
    }

    /// Decision 065: time the user spends on a password prompt does not count.
    #[tokio::test]
    async fn time_on_the_password_prompt_does_not_count_toward_the_login_limit() {
        let (port, known) = login_test_server(Behaviour::Reject).await;
        let params = login_test_params(port, known, None);
        let (_handle, mut events) = crate::start(
            &tokio::runtime::Handle::current(),
            params,
            Arc::new(NoOutput),
        );
        let mut prompts = 0;
        let closed = tokio::time::timeout(Duration::from_secs(20), async {
            while let Some(event) = events.recv().await {
                match event {
                    Event::Prompt(Prompt::Password { reply, .. }) => {
                        prompts += 1;
                        if prompts == 1 {
                            // The user thinks for three times the limit, then answers.
                            tokio::time::sleep(Duration::from_millis(1500)).await;
                            let _ = reply.send(Some(shellf_core::SecretString::from("wrong")));
                        } else {
                            let _ = reply.send(None); // cancel
                        }
                    }
                    Event::Closed(reason) => return reason,
                    _ => {}
                }
            }
            panic!("no Closed event");
        })
        .await
        .expect("closed");
        assert_eq!(prompts, 2, "{closed:?}");
        assert!(matches!(closed, CloseReason::AuthFailed(_)), "{closed:?}");
    }

    #[test]
    fn only_valid_environment_variables_are_sent() {
        let env: Vec<(String, String)> = [
            ("LANG", "en_GB.UTF-8"),
            ("_X1", ""),
            ("1BAD", "x"),
            ("BAD-NAME", "x"),
            ("", "x"),
            ("NÄME", "x"),
            ("WITH_NUL", "a\0b"),
            ("lower_ok", "a=b c"),
        ]
        .iter()
        .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
        .collect();
        assert_eq!(
            valid_env(&env),
            [("LANG", "en_GB.UTF-8"), ("_X1", ""), ("lower_ok", "a=b c")]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_fires_without_a_prompt() {
        let (_tx, rx) = watch::channel(false);
        let out = with_pausable_timeout(
            tokio::time::sleep(Duration::from_secs(10)),
            Duration::from_secs(1),
            rx,
        )
        .await;
        assert!(out.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn finished_work_beats_the_timeout() {
        let (_tx, rx) = watch::channel(false);
        let out = with_pausable_timeout(async { 7 }, Duration::from_secs(1), rx).await;
        assert_eq!(out, Some(7));
    }

    #[tokio::test(start_paused = true)]
    async fn time_spent_on_a_prompt_does_not_count() {
        let (tx, rx) = watch::channel(false);
        let work = async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let _ = tx.send(true); // prompt opens
            tokio::time::sleep(Duration::from_secs(60)).await;
            let _ = tx.send(false); // user answered
            tokio::time::sleep(Duration::from_millis(400)).await;
            "done"
        };
        let out = with_pausable_timeout(work, Duration::from_secs(1), rx).await;
        assert_eq!(out, Some("done"));
    }

    #[tokio::test(start_paused = true)]
    async fn the_limit_still_applies_after_a_prompt() {
        let (tx, rx) = watch::channel(false);
        let work = async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let _ = tx.send(true);
            tokio::time::sleep(Duration::from_secs(60)).await;
            let _ = tx.send(false);
            tokio::time::sleep(Duration::from_millis(600)).await;
            "too late"
        };
        let out = with_pausable_timeout(work, Duration::from_secs(1), rx).await;
        assert_eq!(out, None);
    }
}

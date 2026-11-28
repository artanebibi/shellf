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
use crate::proxy::Proxy;
use crate::session::{
    AuthPlan, CloseReason, Command, Conn, ConnHandle, ConnectParams, Event, OutputSink, Prompt,
    PtySize, Shared, Status, Timeouts, io_error_message, russh_error_message,
};
use crate::tunnel::Forwards;

/// The russh client handler: checks the host key and passes the banner on.
pub(crate) struct Client {
    label: String,
    host: String,
    port: u16,
    known_hosts: Vec<KnownHost>,
    events: mpsc::UnboundedSender<Event>,
    /// True while a prompt is open: the connect timeout is paused.
    paused: PauseFlag,
    /// Why the host key was refused, read by the task when the connect fails.
    refusal: Arc<Mutex<Option<CloseReason>>>,
    /// The remote forwards the user asked for (the target only; jump hosts get `None`).
    forwards: Option<Forwards>,
    /// Why the connection ended, set when it does.
    ended: watch::Sender<Option<CloseReason>>,
}

impl Client {
    fn refuse(&self, reason: CloseReason) -> Result<bool, russh::Error> {
        if let Ok(mut slot) = self.refusal.lock() {
            *slot = Some(reason);
        }
        Ok(false)
    }
}

/// Refuses a channel the server tried to open. shellf never asks for agent or X11 forwarding,
/// so a server has no reason to open any channel towards us except a `forwarded-tcpip`
/// channel for a remote forward the user started (see [`Forwards`]).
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
        channel: Channel<Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        // Only for a forward the user asked for: same bind address and port.
        let tunnel = self.forwards.as_ref().and_then(|forwards| {
            forwards
                .lock()
                .ok()?
                .get(&(connected_address.to_owned(), connected_port))
                .cloned()
        });
        match tunnel {
            Some(tunnel) => {
                reply.accept().await;
                if tunnel.send(channel).is_err() {
                    log::info!(
                        "[{}] a remote forward ended before its connection",
                        self.label
                    );
                }
            }
            None => refuse_channel(&self.label, "forwarded-tcpip", reply).await,
        }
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

    async fn disconnected(
        &mut self,
        reason: client::DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        match reason {
            client::DisconnectReason::ReceivedDisconnect(_) => {
                self.ended.send_replace(Some(CloseReason::Network(
                    "The server closed the connection.".to_owned(),
                )));
                Ok(())
            }
            client::DisconnectReason::Error(e) => {
                self.ended
                    .send_replace(Some(CloseReason::Network(russh_error_message(&e))));
                Err(e)
            }
        }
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
    let mut slot: Vec<ConnHandle> = Vec::new();
    let reason = {
        let session = session(params, output, &events, commands, &shared, &mut slot);
        tokio::pin!(session);
        tokio::select! {
            reason = &mut session => reason,
            () = shared.close.notified() => CloseReason::ByUser,
        }
    };
    // Tunnels and file transfers stop first.
    shared.conn.send_replace(Conn::Ended);
    // Say goodbye politely (the target first, then each jump host), but never hang on it.
    while let Some(handle) = slot.pop() {
        let bye = handle.disconnect(Disconnect::ByApplication, "", "en");
        let _ = tokio::time::timeout(Duration::from_secs(2), bye).await;
    }
    match &reason {
        // The jump host's name is machine data: log only that a jump host failed.
        CloseReason::Jump { reason, .. } => log::info!("[{label}] closed: jump host: {reason:?}"),
        other => log::info!("[{label}] closed: {other:?}"),
    }
    shared.closed.store(true, Ordering::Release);
    let _ = events.send(Event::Closed(reason));
}

async fn session(
    params: ConnectParams,
    output: Arc<dyn OutputSink>,
    events: &mpsc::UnboundedSender<Event>,
    commands: mpsc::UnboundedReceiver<Command>,
    shared: &Arc<Shared>,
    slot: &mut Vec<ConnHandle>,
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
    slot: &mut Vec<ConnHandle>,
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
        jumps,
        proxy,
    } = params;

    let (paused, paused_rx) = watch::channel(false);
    let paused = Arc::new(paused);
    let target = HopTarget {
        name: None,
        host,
        port,
        user,
        auth: plan,
        allow_legacy,
    };
    let hops: Vec<HopTarget> = jumps
        .into_iter()
        .map(|hop| HopTarget {
            name: Some(hop.name),
            host: hop.host,
            port: hop.port,
            user: hop.user,
            auth: hop.auth,
            allow_legacy: hop.allow_legacy,
        })
        .chain(std::iter::once(target))
        .collect();
    let count = hops.len();
    let mut ended_rx = watch::channel(None).1;
    for (index, hop) in hops.into_iter().enumerate() {
        let last = index + 1 == count;
        let name = hop.name.clone();
        if count > 1 {
            let _ = events.send(Event::Hop(name.clone()));
            if last {
                log::info!(
                    "[{label}] reaching the target through {} jump host(s)",
                    count - 1
                );
            } else {
                log::info!("[{label}] jump host {} of {}", index + 1, count - 1);
            }
        }
        let hop_ctx = HopContext {
            label: &label,
            events,
            known_hosts: &known_hosts,
            paused: &paused,
            paused_rx: &paused_rx,
            timeouts,
            compression: compression && last,
            forwards: last.then(|| Arc::clone(&shared.forwards)),
            proxy: if index == 0 { proxy.as_ref() } else { None },
        };
        let previous = slot.last().cloned();
        let (handle, ended) = connect_hop(&hop_ctx, hop, previous.as_deref())
            .await
            .map_err(|reason| match name {
                Some(name) => CloseReason::Jump {
                    name,
                    reason: Box::new(reason),
                },
                None => reason,
            })?;
        slot.push(Arc::new(handle));
        ended_rx = ended;
    }
    let handle = Arc::clone(
        slot.last()
            .ok_or_else(|| CloseReason::Other(String::new()))?,
    );
    shared.conn.send_replace(Conn::Up(Arc::clone(&handle)));
    let handle = &*handle;
    let mut ended = ended_rx;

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
            (handle, &mut ended),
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
            slot.pop();
        }
        return Ok(reason);
    }
}

/// One hop on the way: a jump host (with its saved session's name) or the target.
struct HopTarget {
    name: Option<String>,
    host: String,
    port: u16,
    user: String,
    auth: AuthPlan,
    allow_legacy: bool,
}

/// What every hop shares.
struct HopContext<'a> {
    label: &'a str,
    events: &'a mpsc::UnboundedSender<Event>,
    known_hosts: &'a [KnownHost],
    paused: &'a Arc<watch::Sender<bool>>,
    paused_rx: &'a watch::Receiver<bool>,
    timeouts: Timeouts,
    compression: bool,
    forwards: Option<Forwards>,
    /// The proxy, for the first hop only.
    proxy: Option<&'a Proxy>,
}

/// The paused flag of the connect timeout, shared by the handlers of all hops.
struct PauseFlag(Arc<watch::Sender<bool>>);

impl PauseFlag {
    fn send(&self, value: bool) -> Result<(), watch::error::SendError<bool>> {
        self.0.send(value)
    }
}

/// Connects to one hop (directly, through the proxy, or through a `direct-tcpip` channel
/// of the hop before), checks its host key and logs in.
async fn connect_hop(
    ctx: &HopContext<'_>,
    hop: HopTarget,
    previous: Option<&client::Handle<Client>>,
) -> Result<(client::Handle<Client>, watch::Receiver<Option<CloseReason>>), CloseReason> {
    let label = ctx.label;
    let (ended, ended_rx) = watch::channel(None);
    let config = Arc::new(client::Config {
        preferred: crate::algorithms::preferred(hop.allow_legacy, ctx.compression),
        keepalive_interval: ctx.timeouts.keepalive,
        keepalive_max: 3,
        nodelay: true,
        ..Default::default()
    });
    let refusal = Arc::new(Mutex::new(None));
    let handler = Client {
        label: label.to_owned(),
        host: hop.host.clone(),
        port: hop.port,
        known_hosts: ctx.known_hosts.to_vec(),
        events: ctx.events.clone(),
        paused: PauseFlag(Arc::clone(ctx.paused)),
        refusal: Arc::clone(&refusal),
        forwards: ctx.forwards.clone(),
        ended,
    };
    let host = bare_host(&hop.host);
    let refused = |e: &russh::Error| {
        refusal
            .lock()
            .ok()
            .and_then(|mut r| r.take())
            .unwrap_or_else(|| CloseReason::Network(russh_error_message(e)))
    };
    let connect = async {
        match previous {
            Some(previous) => {
                let channel = previous
                    .channel_open_direct_tcpip(host.clone(), u32::from(hop.port), "127.0.0.1", 0)
                    .await
                    .map_err(|_| {
                        CloseReason::Network(
                            "The jump host could not open a connection to the next server."
                                .to_owned(),
                        )
                    })?;
                log::info!("[{label}] channel through the jump host open, key exchange");
                client::connect_stream(config, channel.into_stream(), handler)
                    .await
                    .map_err(|e| refused(&e))
            }
            None => {
                let stream = match ctx.proxy {
                    Some(proxy) => {
                        let mut stream = tcp_connect(label, &bare_host(&proxy.host), proxy.port)
                            .await
                            .map_err(|reason| match reason {
                                CloseReason::Network(text) => CloseReason::Proxy(text),
                                other => other,
                            })?;
                        crate::proxy::handshake(&mut stream, proxy, &host, hop.port)
                            .await
                            .map_err(|e| CloseReason::Proxy(e.0))?;
                        log::info!("[{label}] proxy connected");
                        stream
                    }
                    None => tcp_connect(label, &host, hop.port).await?,
                };
                log::info!("[{label}] TCP connected, key exchange");
                client::connect_stream(config, stream, handler)
                    .await
                    .map_err(|e| refused(&e))
            }
        }
    };
    let mut handle =
        match with_pausable_timeout(connect, ctx.timeouts.connect, ctx.paused_rx.clone()).await {
            None => return Err(CloseReason::Timeout),
            Some(result) => result?,
        };
    let _ = ctx.events.send(Event::Status(Status::Authenticating));
    log::info!("[{label}] authenticating");
    let auth_ctx = AuthContext {
        events: ctx.events,
        user: &hop.user,
        label,
        allow_legacy: hop.allow_legacy,
        limit: ctx.timeouts.connect,
    };
    auth::authenticate(&mut handle, hop.auth, &auth_ctx).await?;
    Ok((handle, ended_rx))
}

/// Resolves once the connection has ended: when the handler saw the end, or (should russh
/// end without telling it) when the handle reports it closed.
async fn connection_end(
    handle: &client::Handle<Client>,
    ended: &mut watch::Receiver<Option<CloseReason>>,
) -> CloseReason {
    let mut check = tokio::time::interval(Duration::from_millis(500));
    loop {
        if let Some(reason) = ended.borrow_and_update().clone() {
            return reason;
        }
        if handle.is_closed() {
            // Give the handler a moment to say why.
            let _ = tokio::time::timeout(Duration::from_millis(200), ended.changed()).await;
            return ended.borrow().clone().unwrap_or_else(|| {
                CloseReason::Network("The server closed the connection.".to_owned())
            });
        }
        tokio::select! {
            changed = ended.changed() => {
                if changed.is_err() {
                    check.tick().await;
                }
            }
            _ = check.tick() => {}
        }
    }
}

/// IPv6 literals may come with brackets; the resolver and `direct-tcpip` want them without.
fn bare_host(host: &str) -> String {
    let host = host.trim();
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
        .to_owned()
}

/// Name lookup and TCP connect, with plain errors.
async fn tcp_connect(
    label: &str,
    host: &str,
    port: u16,
) -> Result<tokio::net::TcpStream, CloseReason> {
    let addrs: Vec<_> = tokio::net::lookup_host((host, port))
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
    Ok(stream)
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
    (handle, ended): (
        &client::Handle<Client>,
        &mut watch::Receiver<Option<CloseReason>>,
    ),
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
                    return match tokio::time::timeout(Duration::from_secs(2), connection_end(handle, ended)).await {
                        Ok(reason) => result(reason, true, exit_status),
                        Err(_) => result(CloseReason::Exited, false, exit_status),
                    };
                }
            },
            () = &mut replies_due, if pending_replies > 0 => {
                return result(stalled(label), false, exit_status);
            }
            reason = connection_end(handle, ended) => {
                let reason = if exited { CloseReason::Exited } else { reason };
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
        // One remote forward the user asked for: 127.0.0.1:9000.
        let forwards: Forwards = Arc::default();
        let (tunnel, mut tunnel_rx) = mpsc::unbounded_channel();
        forwards
            .lock()
            .expect("lock")
            .insert(("127.0.0.1".to_owned(), 9000), tunnel);
        let client = Client {
            label: "test".into(),
            host: "test.invalid".into(),
            port: 22,
            known_hosts: vec![known],
            events,
            paused: PauseFlag(Arc::new(paused)),
            refusal: Arc::new(Mutex::new(None)),
            forwards: Some(Arc::clone(&forwards)),
            ended: watch::channel(None).0,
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
        // Another address with the requested port is refused too.
        assert!(refused(
            server
                .channel_open_forwarded_tcpip("0.0.0.0", 9000, "127.0.0.1", 50000)
                .await
        ));
        // Only the requested forward is accepted, and its channel reaches the tunnel.
        assert!(
            server
                .channel_open_forwarded_tcpip("127.0.0.1", 9000, "127.0.0.1", 50000)
                .await
                .is_ok()
        );
        assert!(tunnel_rx.recv().await.is_some());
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
            jumps: Vec::new(),
            proxy: None,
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

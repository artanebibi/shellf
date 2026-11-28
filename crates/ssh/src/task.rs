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
    CloseReason, Command, ConnectParams, Event, OutputSink, Prompt, Shared, Status,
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
        // TODO(P-008): the ssh worker turns these on in M2 (compression, env, command).
        compression: _,
        on_login: _,
    } = params;

    let config = Arc::new(client::Config {
        preferred: crate::algorithms::preferred(allow_legacy),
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
    };
    auth::authenticate(handle, plan, &ctx).await?;

    let channel = handle
        .channel_open_session()
        .await
        .map_err(|e| auth::network(&e))?;
    channel
        .request_pty(
            true,
            &term,
            u32::from(pty.cols),
            u32::from(pty.rows),
            u32::from(pty.width_px),
            u32::from(pty.height_px),
            &[],
        )
        .await
        .map_err(|e| auth::network(&e))?;
    channel
        .request_shell(true)
        .await
        .map_err(|e| auth::network(&e))?;
    let (mut read, write) = channel.split();
    let writer = tokio::spawn(writer(write, commands, Arc::clone(shared)));

    let result = pump(&label, handle, &mut read, events, &*output).await;
    writer.abort();
    if result.session_ended {
        *slot = None;
    }
    Ok(result.reason)
}

/// Sends input and resizes in order. Its own task, so waiting for the server's window to
/// open never stops output from being read.
async fn writer(
    write: ChannelWriteHalf<Msg>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    shared: Arc<Shared>,
) {
    while let Some(command) = commands.recv().await {
        let sent = match command {
            Command::Input(bytes) => {
                let len = bytes.len();
                let sent = write.data_bytes(bytes).await;
                shared.input_sent(len);
                sent
            }
            Command::Resize(size) => {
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
) -> PumpResult {
    // Replies still expected: the PTY request, then the shell request.
    let mut pending_replies = 2u8;
    let mut exited = false;
    loop {
        tokio::select! {
            msg = read.wait() => match msg {
                Some(ChannelMsg::Data { data }) => output.output(&data),
                Some(ChannelMsg::ExtendedData { data, .. }) => output.output(&data),
                Some(ChannelMsg::Success) => {
                    pending_replies = pending_replies.saturating_sub(1);
                    if pending_replies == 0 {
                        log::info!("[{label}] shell running");
                        let _ = events.send(Event::Status(Status::Connected));
                    }
                }
                Some(ChannelMsg::Failure) => {
                    let what = if pending_replies == 2 { "a terminal" } else { "a shell" };
                    return PumpResult {
                        reason: CloseReason::Other(format!("The server refused to open {what}.")),
                        session_ended: false,
                    };
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    exited = true;
                    let _ = events.send(Event::ExitStatus(exit_status));
                }
                Some(ChannelMsg::ExitSignal { .. }) => exited = true,
                Some(ChannelMsg::Close) => {
                    return PumpResult { reason: CloseReason::Exited, session_ended: false };
                }
                Some(_) => {}
                None => {
                    // The channel is gone without a close: find out whether the connection
                    // dropped.
                    if exited {
                        return PumpResult { reason: CloseReason::Exited, session_ended: false };
                    }
                    return match tokio::time::timeout(Duration::from_secs(2), &mut *handle).await {
                        Ok(Ok(())) => PumpResult {
                            reason: CloseReason::Network("The server closed the connection.".to_owned()),
                            session_ended: true,
                        },
                        Ok(Err(e)) => PumpResult {
                            reason: CloseReason::Network(russh_error_message(&e)),
                            session_ended: true,
                        },
                        Err(_) => PumpResult { reason: CloseReason::Exited, session_ended: false },
                    };
                }
            },
            ended = &mut *handle => {
                let reason = match ended {
                    _ if exited => CloseReason::Exited,
                    Ok(()) => CloseReason::Network("The server closed the connection.".to_owned()),
                    Err(e) => CloseReason::Network(russh_error_message(&e)),
                };
                return PumpResult { reason, session_ended: true };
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
            preferred: crate::algorithms::preferred(false),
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

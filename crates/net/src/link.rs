//! The running sockets of the playground: a TCP client ([`tcp_connect`]), a TCP server
//! ([`tcp_listen`]) and a UDP socket ([`udp_open`]).
//!
//! Each link is one task on the tokio runtime. Commands go in through a [`LinkHandle`];
//! events come back on an unbounded receiver, ending with [`NetEvent::Stopped`].

use std::collections::HashMap;
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use futures::channel::mpsc as fmpsc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::READ_BUFFER;
use crate::resolve::{io_words, resolve};
use crate::telnet::TelnetFilter;

/// Identifies one connection of a link: the TCP client is 1, server clients count up from
/// 1, UDP uses 0.
pub type ConnId = u64;

/// The most clients a server accepts at once; more are refused at once.
pub const MAX_CLIENTS: usize = 256;

/// How long a UDP send may spend looking up its target.
const UDP_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

/// What a link reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetEvent {
    /// TCP client connected, or a client connected to our server. `local` is our side.
    Connected {
        conn: ConnId,
        peer: SocketAddr,
        local: SocketAddr,
    },
    /// A server or UDP socket is listening on `local`.
    Listening { local: SocketAddr },
    /// Bytes received (telnet negotiation already removed when that option is on).
    Received {
        conn: ConnId,
        peer: SocketAddr,
        data: Vec<u8>,
    },
    /// Bytes actually written; `auto` is true for echo and telnet replies.
    Sent {
        conn: ConnId,
        peer: SocketAddr,
        data: Vec<u8>,
        auto: bool,
    },
    /// A connection ended. `reason` is plain words with no host, address or payload in it.
    Closed {
        conn: ConnId,
        peer: SocketAddr,
        reason: String,
    },
    /// Plain words, never a host name, address or payload.
    Error(String),
    /// The link stopped (after stop(), drop, or a fatal error). Always the last event.
    Stopped,
}

/// Where a send goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendTarget {
    /// Every connection (UDP: the last sender).
    All,
    /// One connection (UDP: the last sender).
    Conn(ConnId),
    /// UDP only: this host and port, looked up on each send.
    To { host: String, port: u16 },
}

/// Options that can change while a link runs.
#[derive(Clone, Debug, Default)]
pub struct LinkOptions {
    /// Server and UDP: send every received chunk straight back to its sender.
    pub echo: bool,
    /// TCP client and server: filter telnet negotiation with TelnetFilter (strip it from
    /// Received, send the refusals as auto Sent).
    pub telnet: bool,
}

enum Cmd {
    Send(SendTarget, Vec<u8>),
    Disconnect(ConnId),
    SetOptions(LinkOptions),
    Stop,
}

/// Commands to one TCP connection task.
enum ConnCmd {
    Write(Vec<u8>),
    Options(LinkOptions),
    Close,
}

/// Controls a running link. Dropping every clone, or calling [`LinkHandle::stop`], closes
/// every socket of the link, which then ends with [`NetEvent::Stopped`].
#[derive(Clone)]
pub struct LinkHandle {
    tx: mpsc::UnboundedSender<Cmd>,
}

impl fmt::Debug for LinkHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkHandle")
            .field("running", &!self.tx.is_closed())
            .finish()
    }
}

impl LinkHandle {
    /// Sends bytes; the link reports [`NetEvent::Sent`] or [`NetEvent::Error`].
    pub fn send(&self, target: SendTarget, data: Vec<u8>) {
        let _ = self.tx.send(Cmd::Send(target, data));
    }

    /// Server: drops that client. Client: closes the connection.
    pub fn disconnect(&self, conn: ConnId) {
        let _ = self.tx.send(Cmd::Disconnect(conn));
    }

    /// Changes the echo and telnet options.
    pub fn set_options(&self, options: LinkOptions) {
        let _ = self.tx.send(Cmd::SetOptions(options));
    }

    /// Closes every socket of the link.
    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Stop);
    }

    /// True once the link's task has ended.
    pub fn is_stopped(&self) -> bool {
        self.tx.is_closed()
    }
}

/// Sends events, ignoring a receiver that is gone.
#[derive(Clone)]
struct Events(fmpsc::UnboundedSender<NetEvent>);

impl Events {
    fn emit(&self, event: NetEvent) {
        let _ = self.0.unbounded_send(event);
    }
}

fn channels() -> (
    LinkHandle,
    mpsc::UnboundedReceiver<Cmd>,
    Events,
    fmpsc::UnboundedReceiver<NetEvent>,
) {
    let (tx, rx) = mpsc::unbounded_channel();
    let (etx, erx) = fmpsc::unbounded();
    (LinkHandle { tx }, rx, Events(etx), erx)
}

/// Connects to `host:port` (name lookup and connect within `timeout`). The connection is
/// [`ConnId`] 1; the link stops when it closes.
pub fn tcp_connect(
    rt: &tokio::runtime::Handle,
    host: String,
    port: u16,
    timeout: Duration,
    options: LinkOptions,
) -> (LinkHandle, fmpsc::UnboundedReceiver<NetEvent>) {
    let (handle, cmds, events, rx) = channels();
    rt.spawn(client_task(host, port, timeout, options, cmds, events));
    (handle, rx)
}

/// Binds bind_ip:port (port 0 = any free port), accepts up to MAX_CLIENTS (256; more are
/// refused at once).
pub fn tcp_listen(
    rt: &tokio::runtime::Handle,
    bind_ip: IpAddr,
    port: u16,
    options: LinkOptions,
) -> (LinkHandle, fmpsc::UnboundedReceiver<NetEvent>) {
    let (handle, cmds, events, rx) = channels();
    rt.spawn(server_task(
        SocketAddr::new(bind_ip, port),
        options,
        cmds,
        events,
    ));
    (handle, rx)
}

/// Binds a UDP socket on bind_ip:port (0 = any). Received datagrams come as Received with
/// conn 0 and the sender as peer. Sends need SendTarget::To (resolved each send; "All" and
/// "Conn" send to the last peer that sent us something, else Error("no address to send
/// to")).
pub fn udp_open(
    rt: &tokio::runtime::Handle,
    bind_ip: IpAddr,
    port: u16,
    options: LinkOptions,
) -> (LinkHandle, fmpsc::UnboundedReceiver<NetEvent>) {
    let (handle, cmds, events, rx) = channels();
    rt.spawn(udp_task(
        SocketAddr::new(bind_ip, port),
        options,
        cmds,
        events,
    ));
    (handle, rx)
}

/// Tries every address of `host` in turn; plain-words error from the last attempt.
async fn connect_any(host: &str, port: u16) -> Result<TcpStream, String> {
    let mut last = String::from("name not found");
    for addr in resolve(host, port).await? {
        match TcpStream::connect(addr).await {
            Ok(s) => return Ok(s),
            Err(e) => last = io_words(&e),
        }
    }
    Err(last)
}

/// Waits for a stop (or a dropped handle) while connecting; other commands are answered
/// or remembered.
async fn wait_for_stop(
    cmds: &mut mpsc::UnboundedReceiver<Cmd>,
    options: &mut LinkOptions,
    events: &Events,
) {
    loop {
        match cmds.recv().await {
            None | Some(Cmd::Stop) | Some(Cmd::Disconnect(_)) => return,
            Some(Cmd::SetOptions(o)) => *options = o,
            Some(Cmd::Send(..)) => events.emit(NetEvent::Error("not connected yet".into())),
        }
    }
}

async fn client_task(
    host: String,
    port: u16,
    timeout: Duration,
    mut options: LinkOptions,
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
    events: Events,
) {
    log::debug!("net: tcp client starting");
    let connect = async {
        tokio::time::timeout(timeout, connect_any(&host, port))
            .await
            .unwrap_or_else(|_| Err("timed out".into()))
    };
    let result = tokio::select! {
        r = connect => Some(r),
        () = wait_for_stop(&mut cmds, &mut options, &events) => None,
    };
    let stream = match result {
        Some(Ok(s)) => s,
        Some(Err(words)) => {
            log::debug!("net: tcp client could not connect: {words}");
            events.emit(NetEvent::Error(words));
            events.emit(NetEvent::Stopped);
            return;
        }
        None => {
            events.emit(NetEvent::Stopped);
            return;
        }
    };
    let (peer, local) = match (stream.peer_addr(), stream.local_addr()) {
        (Ok(p), Ok(l)) => (p, l),
        (Err(e), _) | (_, Err(e)) => {
            events.emit(NetEvent::Error(io_words(&e)));
            events.emit(NetEvent::Stopped);
            return;
        }
    };
    const CONN: ConnId = 1;
    events.emit(NetEvent::Connected {
        conn: CONN,
        peer,
        local,
    });
    let (tx, rx) = mpsc::unbounded_channel();
    let mut task = tokio::spawn(conn_task(
        CONN,
        stream,
        peer,
        options,
        rx,
        events.clone(),
        false,
    ));
    loop {
        tokio::select! {
            _ = &mut task => break,
            cmd = cmds.recv() => match cmd {
                None | Some(Cmd::Stop) => {
                    let _ = tx.send(ConnCmd::Close);
                    let _ = task.await;
                    break;
                }
                Some(Cmd::Send(SendTarget::To { .. }, _)) => events.emit(NetEvent::Error(
                    "sending to an address works only for UDP".into(),
                )),
                Some(Cmd::Send(_, data)) => {
                    let _ = tx.send(ConnCmd::Write(data));
                }
                Some(Cmd::Disconnect(_)) => {
                    let _ = tx.send(ConnCmd::Close);
                }
                Some(Cmd::SetOptions(o)) => {
                    let _ = tx.send(ConnCmd::Options(o));
                }
            },
        }
    }
    log::debug!("net: tcp client stopped");
    events.emit(NetEvent::Stopped);
}

/// Writes bytes and reports them; plain-words error on failure.
async fn write_out(
    wr: &mut OwnedWriteHalf,
    events: &Events,
    conn: ConnId,
    peer: SocketAddr,
    data: Vec<u8>,
    auto: bool,
) -> Result<(), String> {
    if data.is_empty() {
        return Ok(());
    }
    wr.write_all(&data).await.map_err(|e| io_words(&e))?;
    events.emit(NetEvent::Sent {
        conn,
        peer,
        data,
        auto,
    });
    Ok(())
}

/// Runs one TCP connection until it closes; reports Received, Sent and finally Closed.
async fn conn_task(
    conn: ConnId,
    stream: TcpStream,
    peer: SocketAddr,
    mut options: LinkOptions,
    mut cmds: mpsc::UnboundedReceiver<ConnCmd>,
    events: Events,
    echo_allowed: bool,
) -> ConnId {
    let (mut rd, mut wr) = stream.into_split();
    let mut buf = vec![0u8; READ_BUFFER];
    let mut telnet = TelnetFilter::default();
    let reason = loop {
        tokio::select! {
            r = rd.read(&mut buf) => match r {
                Ok(0) => break "closed by the other side".to_string(),
                Ok(n) => {
                    let (data, replies) = if options.telnet {
                        telnet.feed(&buf[..n])
                    } else {
                        (buf[..n].to_vec(), Vec::new())
                    };
                    if let Err(w) = write_out(&mut wr, &events, conn, peer, replies, true).await {
                        break w;
                    }
                    if data.is_empty() {
                        continue;
                    }
                    let echo = (echo_allowed && options.echo).then(|| data.clone());
                    events.emit(NetEvent::Received { conn, peer, data });
                    if let Some(echo) = echo
                        && let Err(w) = write_out(&mut wr, &events, conn, peer, echo, true).await
                    {
                        break w;
                    }
                }
                Err(e) => break io_words(&e),
            },
            cmd = cmds.recv() => match cmd {
                Some(ConnCmd::Write(data)) => {
                    if let Err(w) = write_out(&mut wr, &events, conn, peer, data, false).await {
                        break w;
                    }
                }
                Some(ConnCmd::Options(o)) => options = o,
                Some(ConnCmd::Close) | None => {
                    let _ = wr.shutdown().await;
                    break "closed".to_string();
                }
            },
        }
    };
    events.emit(NetEvent::Closed { conn, peer, reason });
    conn
}

async fn server_task(
    bind: SocketAddr,
    mut options: LinkOptions,
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
    events: Events,
) {
    let listener = match TcpListener::bind(bind).await {
        Ok(l) => l,
        Err(e) => {
            events.emit(NetEvent::Error(io_words(&e)));
            events.emit(NetEvent::Stopped);
            return;
        }
    };
    let local = listener.local_addr().unwrap_or(bind);
    log::debug!("net: tcp server listening");
    events.emit(NetEvent::Listening { local });
    let mut conns: HashMap<ConnId, mpsc::UnboundedSender<ConnCmd>> = HashMap::new();
    let mut tasks = JoinSet::new();
    let mut next_id: ConnId = 1;
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    conns.retain(|_, tx| !tx.is_closed());
                    if conns.len() >= MAX_CLIENTS {
                        drop(stream);
                        events.emit(NetEvent::Error(format!(
                            "a client was refused: at most {MAX_CLIENTS} clients"
                        )));
                        continue;
                    }
                    let conn = next_id;
                    next_id += 1;
                    let our_side = stream.local_addr().unwrap_or(local);
                    events.emit(NetEvent::Connected { conn, peer, local: our_side });
                    let (tx, rx) = mpsc::unbounded_channel();
                    conns.insert(conn, tx);
                    tasks.spawn(conn_task(
                        conn,
                        stream,
                        peer,
                        options.clone(),
                        rx,
                        events.clone(),
                        true,
                    ));
                    log::debug!("net: tcp server has {} clients", conns.len());
                }
                Err(e) => {
                    events.emit(NetEvent::Error(io_words(&e)));
                    // Errors like "too many open files" repeat at once; do not spin.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {
                conns.retain(|_, tx| !tx.is_closed());
            }
            cmd = cmds.recv() => match cmd {
                None | Some(Cmd::Stop) => break,
                Some(Cmd::Send(target, data)) => {
                    conns.retain(|_, tx| !tx.is_closed());
                    match target {
                        SendTarget::All if conns.is_empty() => {
                            events.emit(NetEvent::Error("no clients connected".into()));
                        }
                        SendTarget::All => {
                            let mut ids: Vec<_> = conns.keys().copied().collect();
                            ids.sort_unstable();
                            for id in ids {
                                if let Some(tx) = conns.get(&id) {
                                    let _ = tx.send(ConnCmd::Write(data.clone()));
                                }
                            }
                        }
                        SendTarget::Conn(id) => match conns.get(&id) {
                            Some(tx) => {
                                let _ = tx.send(ConnCmd::Write(data));
                            }
                            None => events.emit(NetEvent::Error("no such connection".into())),
                        },
                        SendTarget::To { .. } => events.emit(NetEvent::Error(
                            "sending to an address works only for UDP".into(),
                        )),
                    }
                }
                Some(Cmd::Disconnect(id)) => match conns.get(&id) {
                    Some(tx) => {
                        let _ = tx.send(ConnCmd::Close);
                    }
                    None => events.emit(NetEvent::Error("no such connection".into())),
                },
                Some(Cmd::SetOptions(o)) => {
                    for tx in conns.values() {
                        let _ = tx.send(ConnCmd::Options(o.clone()));
                    }
                    options = o;
                }
            },
        }
    }
    drop(listener);
    for tx in conns.values() {
        let _ = tx.send(ConnCmd::Close);
    }
    while tasks.join_next().await.is_some() {}
    log::debug!("net: tcp server stopped");
    events.emit(NetEvent::Stopped);
}

/// Picks the first address of the socket's family, else the first one.
fn pick_family(addrs: &[SocketAddr], local: SocketAddr) -> Option<SocketAddr> {
    addrs
        .iter()
        .find(|a| a.is_ipv4() == local.is_ipv4())
        .or_else(|| addrs.first())
        .copied()
}

async fn udp_task(
    bind: SocketAddr,
    mut options: LinkOptions,
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
    events: Events,
) {
    let socket = match UdpSocket::bind(bind).await {
        Ok(s) => s,
        Err(e) => {
            events.emit(NetEvent::Error(io_words(&e)));
            events.emit(NetEvent::Stopped);
            return;
        }
    };
    let local = socket.local_addr().unwrap_or(bind);
    log::debug!("net: udp socket open");
    events.emit(NetEvent::Listening { local });
    let mut buf = vec![0u8; READ_BUFFER];
    let mut last_peer: Option<SocketAddr> = None;
    loop {
        tokio::select! {
            r = socket.recv_from(&mut buf) => match r {
                Ok((n, peer)) => {
                    last_peer = Some(peer);
                    let data = buf[..n].to_vec();
                    let echo = options.echo.then(|| data.clone());
                    events.emit(NetEvent::Received { conn: 0, peer, data });
                    if let Some(echo) = echo {
                        match socket.send_to(&echo, peer).await {
                            Ok(_) => events.emit(NetEvent::Sent {
                                conn: 0,
                                peer,
                                data: echo,
                                auto: true,
                            }),
                            Err(e) => events.emit(NetEvent::Error(io_words(&e))),
                        }
                    }
                }
                // Windows reports an earlier send's "port unreachable" here; not fatal.
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
                Err(e) => {
                    events.emit(NetEvent::Error(io_words(&e)));
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            cmd = cmds.recv() => match cmd {
                None | Some(Cmd::Stop) => break,
                Some(Cmd::Send(target, data)) => {
                    let dest = match target {
                        SendTarget::To { host, port } => {
                            match tokio::time::timeout(UDP_LOOKUP_TIMEOUT, resolve(&host, port))
                                .await
                            {
                                Ok(Ok(addrs)) => pick_family(&addrs, local)
                                    .ok_or_else(|| "name not found".to_string()),
                                Ok(Err(w)) => Err(w),
                                Err(_) => Err("timed out".to_string()),
                            }
                        }
                        SendTarget::All | SendTarget::Conn(_) => {
                            last_peer.ok_or_else(|| "no address to send to".to_string())
                        }
                    };
                    match dest {
                        Ok(peer) => match socket.send_to(&data, peer).await {
                            Ok(_) => events.emit(NetEvent::Sent {
                                conn: 0,
                                peer,
                                data,
                                auto: false,
                            }),
                            Err(e) => events.emit(NetEvent::Error(io_words(&e))),
                        },
                        Err(w) => events.emit(NetEvent::Error(w)),
                    }
                }
                Some(Cmd::Disconnect(_)) => {}
                Some(Cmd::SetOptions(o)) => options = o,
            },
        }
    }
    log::debug!("net: udp socket closed");
    events.emit(NetEvent::Stopped);
}

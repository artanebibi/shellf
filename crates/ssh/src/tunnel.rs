//! SSH tunnels (spec F7): local (`-L`), remote (`-R`) and dynamic SOCKS5 (`-D`) forwards
//! that run on a session's connection. Each tunnel is its own tokio task; it waits for the
//! session to finish its login, runs until it is stopped (or its handle dropped) or the
//! session ends, and reports its state through a watch channel.
//!
//! Logging: kind and counts only, never addresses or ports.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use russh::Channel;
use russh::client::Msg;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use crate::session::{Conn, ConnHandle};

/// The remote forwards the user asked for: `(bind address, port)` to the tunnel that takes
/// the server's `forwarded-tcpip` channels. Every other server-opened channel is refused.
pub(crate) type Forwards = Arc<Mutex<HashMap<(String, u32), mpsc::UnboundedSender<Channel<Msg>>>>>;

/// What a tunnel forwards. `Debug` shows only the kind.
#[derive(Clone, PartialEq, Eq)]
pub enum TunnelSpec {
    /// Listen on `listen:listen_port` here; each connection goes to `target:target_port`
    /// as seen from the server.
    Local {
        listen: String,
        listen_port: u16,
        target: String,
        target_port: u16,
    },
    /// The server listens on `bind:bind_port`; each connection there comes to
    /// `target:target_port` as seen from this computer.
    Remote {
        bind: String,
        bind_port: u16,
        target: String,
        target_port: u16,
    },
    /// A SOCKS5 proxy on `listen:listen_port` here; the server connects to whatever the
    /// SOCKS client asks for.
    Dynamic { listen: String, listen_port: u16 },
}

impl fmt::Debug for TunnelSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Local { .. } => "TunnelSpec::Local",
            Self::Remote { .. } => "TunnelSpec::Remote",
            Self::Dynamic { .. } => "TunnelSpec::Dynamic",
        })
    }
}

/// Where a tunnel is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TunnelState {
    /// Waiting for the session to log in.
    Waiting,
    /// Forwarding. `port` is the listening port (the one the server chose for a remote
    /// forward on port 0); `open` counts the connections going through it now.
    Running { port: u16, open: usize },
    /// It could not start or broke; one plain sentence.
    Failed(String),
    /// Stopped by the user, or the session ended.
    Stopped,
}

/// Controls one running tunnel. Dropping it stops the tunnel.
pub struct TunnelHandle {
    stop: watch::Sender<bool>,
    state: watch::Receiver<TunnelState>,
}

impl fmt::Debug for TunnelHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TunnelHandle")
            .field("state", &*self.state.borrow())
            .finish()
    }
}

impl TunnelHandle {
    /// Stops the tunnel and closes its connections.
    pub fn stop(&self) {
        let _ = self.stop.send(true);
    }

    /// The current state.
    pub fn state(&self) -> TunnelState {
        self.state.borrow().clone()
    }

    /// A receiver that sees every state change (for the UI to await).
    pub fn watch(&self) -> watch::Receiver<TunnelState> {
        self.state.clone()
    }
}

/// Starts a tunnel task on `runtime` for the connection behind `conn`.
pub(crate) fn start(
    runtime: &tokio::runtime::Handle,
    label: String,
    conn: watch::Receiver<Conn>,
    forwards: Forwards,
    spec: TunnelSpec,
) -> TunnelHandle {
    let (stop, stop_rx) = watch::channel(false);
    let (state_tx, state) = watch::channel(TunnelState::Waiting);
    runtime.spawn(run(
        label,
        conn,
        forwards,
        spec,
        stop_rx,
        Arc::new(state_tx),
    ));
    TunnelHandle { stop, state }
}

type State = Arc<watch::Sender<TunnelState>>;

/// Resolves once the user stops the tunnel or drops its handle.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    while !*stop.borrow_and_update() {
        if stop.changed().await.is_err() {
            return;
        }
    }
}

/// Resolves once the session has ended.
async fn ended(conn: &mut watch::Receiver<Conn>) {
    loop {
        if matches!(*conn.borrow_and_update(), Conn::Ended) {
            return;
        }
        if conn.changed().await.is_err() {
            return;
        }
    }
}

/// Waits for the logged-in connection; `None` if the session ended first.
pub(crate) async fn connection(conn: &mut watch::Receiver<Conn>) -> Option<ConnHandle> {
    loop {
        match &*conn.borrow_and_update() {
            Conn::Up(handle) => return Some(Arc::clone(handle)),
            Conn::Ended => return None,
            Conn::Pending => {}
        }
        if conn.changed().await.is_err() {
            return None;
        }
    }
}

async fn run(
    label: String,
    mut conn: watch::Receiver<Conn>,
    forwards: Forwards,
    spec: TunnelSpec,
    mut stop: watch::Receiver<bool>,
    state: State,
) {
    let handle = tokio::select! {
        h = connection(&mut conn) => h,
        () = stopped(&mut stop) => None,
    };
    let Some(handle) = handle else {
        let _ = state.send(TunnelState::Stopped);
        return;
    };
    let kind = format!("{spec:?}");
    log::info!("[{label}] starting a tunnel ({kind})");
    let mut connections = JoinSet::new();
    let result = tokio::select! {
        r = serve(&label, &handle, &forwards, &spec, &state, &mut connections) => r,
        () = stopped(&mut stop) => Ok(()),
        () = ended(&mut conn) => Ok(()),
    };
    connections.abort_all();
    if let TunnelSpec::Remote {
        bind, bind_port, ..
    } = &spec
    {
        let port = match *state.borrow() {
            TunnelState::Running { port, .. } => u32::from(port),
            _ => u32::from(*bind_port),
        };
        let registered = forwards
            .lock()
            .ok()
            .and_then(|mut f| f.remove(&(bind.clone(), port)))
            .is_some();
        if registered && !matches!(*conn.borrow(), Conn::Ended) {
            let cancel = handle.cancel_tcpip_forward(bind.clone(), port);
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), cancel).await;
        }
    }
    log::info!("[{label}] tunnel ended ({kind})");
    let _ = state.send(match result {
        Ok(()) => TunnelState::Stopped,
        Err(text) => TunnelState::Failed(text),
    });
}

fn running(state: &State, port: u16) {
    let _ = state.send(TunnelState::Running { port, open: 0 });
}

/// Counts an open connection while alive.
struct Open(State);

impl Open {
    fn new(state: &State) -> Self {
        state.send_modify(|s| {
            if let TunnelState::Running { open, .. } = s {
                *open += 1;
            }
        });
        Self(Arc::clone(state))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.send_modify(|s| {
            if let TunnelState::Running { open, .. } = s {
                *open = open.saturating_sub(1);
            }
        });
    }
}

async fn bind(listen: &str, port: u16) -> Result<TcpListener, String> {
    let host = listen.trim_start_matches('[').trim_end_matches(']');
    TcpListener::bind((host, port)).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            "The local port is already in use.".to_owned()
        } else {
            "The local port could not be opened.".to_owned()
        }
    })
}

/// Runs the tunnel until it fails; stopping is handled by the caller.
async fn serve(
    label: &str,
    handle: &ConnHandle,
    forwards: &Forwards,
    spec: &TunnelSpec,
    state: &State,
    connections: &mut JoinSet<()>,
) -> Result<(), String> {
    match spec {
        TunnelSpec::Local {
            listen,
            listen_port,
            target,
            target_port,
        } => {
            let listener = bind(listen, *listen_port).await?;
            running(state, listener.local_addr().map_or(0, |a| a.port()));
            loop {
                let (stream, peer) = listener
                    .accept()
                    .await
                    .map_err(|_| "The local port stopped accepting connections.".to_owned())?;
                let handle = Arc::clone(handle);
                let (target, port) = (target.clone(), u32::from(*target_port));
                let open = Open::new(state);
                let label = label.to_owned();
                connections.spawn(async move {
                    let _open = open;
                    let channel = handle
                        .channel_open_direct_tcpip(
                            target,
                            port,
                            peer.ip().to_string(),
                            u32::from(peer.port()),
                        )
                        .await;
                    match channel {
                        Ok(channel) => pipe(stream, channel).await,
                        Err(_) => log::info!("[{label}] the server refused a tunnel connection"),
                    }
                });
                reap(connections);
            }
        }
        TunnelSpec::Dynamic {
            listen,
            listen_port,
        } => {
            let listener = bind(listen, *listen_port).await?;
            running(state, listener.local_addr().map_or(0, |a| a.port()));
            loop {
                let (stream, peer) = listener
                    .accept()
                    .await
                    .map_err(|_| "The local port stopped accepting connections.".to_owned())?;
                let handle = Arc::clone(handle);
                let open = Open::new(state);
                let label = label.to_owned();
                connections.spawn(async move {
                    let _open = open;
                    socks_connection(&label, &handle, stream, peer).await;
                });
                reap(connections);
            }
        }
        TunnelSpec::Remote {
            bind,
            bind_port,
            target,
            target_port,
        } => {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let key = |port: u32| (bind.clone(), port);
            if *bind_port != 0 {
                register(forwards, key(u32::from(*bind_port)), tx.clone());
            }
            let granted = handle
                .tcpip_forward(bind.clone(), u32::from(*bind_port))
                .await
                .map_err(|_| {
                    "The server refused the remote forward (the port may be in use, or \
                     forwarding is turned off on the server)."
                        .to_owned()
                })?;
            let port = if *bind_port == 0 {
                let port = u16::try_from(granted).unwrap_or(0);
                register(forwards, key(granted), tx);
                port
            } else {
                drop(tx);
                *bind_port
            };
            running(state, port);
            while let Some(channel) = rx.recv().await {
                let (target, target_port) = (target.clone(), *target_port);
                let open = Open::new(state);
                let label = label.to_owned();
                connections.spawn(async move {
                    let _open = open;
                    let host = target.trim_start_matches('[').trim_end_matches(']');
                    match TcpStream::connect((host, target_port)).await {
                        Ok(stream) => pipe(stream, channel).await,
                        Err(_) => {
                            log::info!("[{label}] a remote forward could not reach its target");
                            let _ = channel.close().await;
                        }
                    }
                });
                reap(connections);
            }
            Err("The session stopped taking forwarded connections.".to_owned())
        }
    }
}

fn register(forwards: &Forwards, key: (String, u32), tx: mpsc::UnboundedSender<Channel<Msg>>) {
    if let Ok(mut map) = forwards.lock() {
        map.insert(key, tx);
    }
}

/// Drops finished connection tasks so the set does not grow.
fn reap(connections: &mut JoinSet<()>) {
    while connections.try_join_next().is_some() {}
}

/// Copies bytes both ways until either side closes.
async fn pipe(mut stream: TcpStream, channel: Channel<Msg>) {
    let _ = stream.set_nodelay(true);
    let mut channel = channel.into_stream();
    let _ = tokio::io::copy_bidirectional(&mut stream, &mut channel).await;
}

/// One SOCKS5 client of a dynamic tunnel.
async fn socks_connection(
    label: &str,
    handle: &ConnHandle,
    mut stream: TcpStream,
    peer: std::net::SocketAddr,
) {
    let request = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        socks5_request(&mut stream),
    )
    .await;
    let Ok(Ok((host, port))) = request else {
        log::info!("[{label}] a SOCKS client sent a request shellf cannot serve");
        return;
    };
    let channel = handle
        .channel_open_direct_tcpip(
            host,
            u32::from(port),
            peer.ip().to_string(),
            u32::from(peer.port()),
        )
        .await;
    match channel {
        Ok(channel) => {
            if stream.write_all(&socks5_reply(0)).await.is_ok() {
                pipe(stream, channel).await;
            }
        }
        Err(_) => {
            let _ = stream.write_all(&socks5_reply(5)).await;
        }
    }
}

/// The SOCKS5 reply with status `code` (0 = success, 5 = refused) and an empty address.
fn socks5_reply(code: u8) -> [u8; 10] {
    [5, code, 0, 1, 0, 0, 0, 0, 0, 0]
}

/// Reads a SOCKS5 greeting (no login) and CONNECT request: the target host and port.
/// Answers the greeting; anything else gets an error reply and `Err`.
pub(crate) async fn socks5_request<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
) -> std::io::Result<(String, u16)> {
    let bad = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut head = [0u8; 2];
    stream.read_exact(&mut head).await?;
    if head[0] != 5 {
        return Err(bad());
    }
    let mut methods = vec![0u8; usize::from(head[1])];
    stream.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        stream.write_all(&[5, 0xff]).await?;
        return Err(bad());
    }
    stream.write_all(&[5, 0]).await?;
    let mut req = [0u8; 4];
    stream.read_exact(&mut req).await?;
    if req[0] != 5 || req[1] != 1 {
        // Only CONNECT (no BIND, no UDP).
        stream.write_all(&socks5_reply(7)).await?;
        return Err(bad());
    }
    let host = match req[3] {
        1 => {
            let mut ip = [0u8; 4];
            stream.read_exact(&mut ip).await?;
            std::net::Ipv4Addr::from(ip).to_string()
        }
        4 => {
            let mut ip = [0u8; 16];
            stream.read_exact(&mut ip).await?;
            std::net::Ipv6Addr::from(ip).to_string()
        }
        3 => {
            let len = stream.read_u8().await?;
            let mut name = vec![0u8; usize::from(len)];
            stream.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| bad())?
        }
        _ => {
            stream.write_all(&socks5_reply(8)).await?;
            return Err(bad());
        }
    };
    let port = stream.read_u16().await?;
    Ok((host, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_shows_only_the_kind() {
        let spec = TunnelSpec::Local {
            listen: "127.0.0.1".into(),
            listen_port: 8080,
            target: "db.internal".into(),
            target_port: 5432,
        };
        assert_eq!(format!("{spec:?}"), "TunnelSpec::Local");
    }

    #[tokio::test]
    async fn socks5_request_by_name_ip_and_refusals() {
        let (mut client, mut server) = tokio::io::duplex(1024);
        let task = tokio::spawn(async move { socks5_request(&mut server).await });
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut answer = [0u8; 2];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(answer, [5, 0]);
        client
            .write_all(&[5, 1, 0, 3, 2, b'd', b'b', 0x15, 0x38])
            .await
            .unwrap();
        assert_eq!(task.await.unwrap().unwrap(), ("db".to_owned(), 5432));

        let (mut client, mut server) = tokio::io::duplex(1024);
        let task = tokio::spawn(async move { socks5_request(&mut server).await });
        client
            .write_all(&[5, 1, 0, 5, 1, 0, 1, 10, 0, 0, 7, 0, 22])
            .await
            .unwrap();
        assert_eq!(task.await.unwrap().unwrap(), ("10.0.0.7".to_owned(), 22));

        // A client that wants a login is refused.
        let (mut client, mut server) = tokio::io::duplex(1024);
        let task = tokio::spawn(async move { socks5_request(&mut server).await });
        client.write_all(&[5, 1, 2]).await.unwrap();
        let mut answer = [0u8; 2];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(answer, [5, 0xff]);
        assert!(task.await.unwrap().is_err());

        // BIND is refused.
        let (mut client, mut server) = tokio::io::duplex(1024);
        let task = tokio::spawn(async move { socks5_request(&mut server).await });
        client.write_all(&[5, 1, 0, 5, 2, 0, 1]).await.unwrap();
        assert!(task.await.unwrap().is_err());
    }
}

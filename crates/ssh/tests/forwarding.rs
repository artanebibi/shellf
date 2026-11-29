//! Jump hosts, proxies and tunnels against a real OpenSSH server (decision 043): the same
//! `SHELLF_TEST_SSH_*` variables as `openssh.rs`; without them the tests skip, unless
//! `SHELLF_TEST_SSH_REQUIRED=1`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use shellf_ssh::{
    AuthPlan, CloseReason, ConnectParams, Event, Hop, KeySource, OutputSink, Prompt, Proxy,
    ProxyKind, PtySize, SessionHandle, Status, Timeouts, TunnelHandle, TunnelSpec, TunnelState,
    start,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

struct Server {
    host: String,
    port: u16,
    user: String,
    key: PathBuf,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn server(test: &str) -> Option<Server> {
    let names = [
        "SHELLF_TEST_SSH_HOST",
        "SHELLF_TEST_SSH_PORT",
        "SHELLF_TEST_SSH_USER",
        "SHELLF_TEST_SSH_KEY",
    ];
    if names.iter().any(|n| var(n).is_none()) {
        assert!(
            var("SHELLF_TEST_SSH_REQUIRED").as_deref() != Some("1"),
            "{test}: SHELLF_TEST_SSH_REQUIRED=1 but the test server variables are not set"
        );
        println!("SKIPPED {test}: no test SSH server (see scripts/ssh-test-server.sh)");
        return None;
    }
    let get = |n: &str| var(n).unwrap_or_default();
    Some(Server {
        host: get("SHELLF_TEST_SSH_HOST"),
        port: get("SHELLF_TEST_SSH_PORT").parse().expect("port"),
        user: get("SHELLF_TEST_SSH_USER"),
        key: get("SHELLF_TEST_SSH_KEY").into(),
    })
}

struct Null;
impl OutputSink for Null {
    fn output(&self, _data: &[u8]) {}
}

fn key(s: &Server) -> AuthPlan {
    AuthPlan::Key(KeySource::File(s.key.clone()))
}

fn params(s: &Server) -> ConnectParams {
    ConnectParams {
        label: "test".into(),
        host: s.host.clone(),
        port: s.port,
        user: s.user.clone(),
        auth: key(s),
        term: "xterm-256color".into(),
        pty: PtySize {
            cols: 80,
            rows: 24,
            width_px: 0,
            height_px: 0,
        },
        known_hosts: Vec::new(),
        timeouts: Timeouts::default(),
        allow_legacy: false,
        compression: false,
        on_login: shellf_ssh::LoginActions::default(),
        jumps: Vec::new(),
        proxy: None,
    }
}

fn hop(s: &Server, name: &str) -> Hop {
    Hop {
        name: name.into(),
        host: s.host.clone(),
        port: s.port,
        user: s.user.clone(),
        auth: key(s),
        allow_legacy: false,
    }
}

/// Answers host key prompts with "trust" and collects the other events in the background.
fn drive(mut rx: mpsc::UnboundedReceiver<Event>) -> mpsc::UnboundedReceiver<String> {
    let (log, log_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            let line = match event {
                Event::Prompt(Prompt::UnknownHostKey { reply, .. }) => {
                    let _ = reply.send(true);
                    "host-key".to_owned()
                }
                Event::Prompt(other) => format!("unexpected prompt {other:?}"),
                Event::Status(s) => format!("status:{s:?}"),
                Event::Hop(name) => format!("hop:{}", name.unwrap_or_else(|| "target".into())),
                Event::Closed(reason) => format!("closed:{reason}"),
                other => format!("{other:?}"),
            };
            let _ = log.send(line);
        }
    });
    log_rx
}

/// Waits for the shell to run; returns every event line seen so far.
async fn connected(log: &mut mpsc::UnboundedReceiver<String>) -> Vec<String> {
    let mut seen = Vec::new();
    let wait = async {
        while let Some(line) = log.recv().await {
            let done = line == format!("status:{:?}", Status::Connected);
            assert!(
                !line.starts_with("closed:"),
                "closed early: {seen:?} {line}"
            );
            seen.push(line);
            if done {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .expect("connected in time");
    seen
}

async fn open(s: &Server, p: ConnectParams) -> (SessionHandle, mpsc::UnboundedReceiver<String>) {
    let _ = s;
    let (handle, rx) = start(&tokio::runtime::Handle::current(), p, Arc::new(Null));
    (handle, drive(rx))
}

/// An echo server on this machine (the test server runs here too).
async fn echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = stream.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    port
}

/// Sends `len` pattern bytes through `stream` and checks that they come back.
async fn round_trip(mut stream: TcpStream, len: usize) {
    let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
    let (mut r, mut w) = stream.split();
    let send = async {
        w.write_all(&data).await.expect("write");
    };
    let mut back = vec![0u8; len];
    let recv = async {
        r.read_exact(&mut back).await.expect("read back");
    };
    tokio::time::timeout(Duration::from_secs(60), async { tokio::join!(send, recv) })
        .await
        .expect("round trip in time");
    assert!(back == data, "bytes came back changed");
}

async fn running(tunnel: &TunnelHandle) -> u16 {
    let mut watch = tunnel.watch();
    let wait = async {
        loop {
            match watch.borrow_and_update().clone() {
                TunnelState::Running { port, .. } => return port,
                TunnelState::Failed(text) => panic!("tunnel failed: {text}"),
                TunnelState::Stopped => panic!("tunnel stopped"),
                TunnelState::Waiting => {}
            }
            watch.changed().await.expect("tunnel state");
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .expect("tunnel running in time")
}

async fn close(handle: SessionHandle, mut log: mpsc::UnboundedReceiver<String>) {
    handle.close();
    let wait = async {
        while let Some(line) = log.recv().await {
            if line.starts_with("closed:") {
                return line;
            }
        }
        panic!("no close event");
    };
    let line = tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("closed in time");
    assert_eq!(line, format!("closed:{}", CloseReason::ByUser));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_hop_jump_reaches_the_target() {
    let Some(s) = server("two_hop_jump_reaches_the_target") else {
        return;
    };
    let mut p = params(&s);
    p.jumps = vec![hop(&s, "bastion one"), hop(&s, "bastion two")];
    let (handle, mut log) = open(&s, p).await;
    let seen = connected(&mut log).await;
    let hops: Vec<&String> = seen.iter().filter(|l| l.starts_with("hop:")).collect();
    assert_eq!(
        hops,
        ["hop:bastion one", "hop:bastion two", "hop:target"],
        "{seen:?}"
    );
    // Every hop checks its own host key (none is known yet).
    assert_eq!(
        seen.iter().filter(|l| *l == "host-key").count(),
        3,
        "{seen:?}"
    );
    close(handle, log).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_jump_host_is_named() {
    let Some(s) = server("a_failing_jump_host_is_named") else {
        return;
    };
    let mut p = params(&s);
    let mut bad = hop(&s, "bastion two");
    bad.auth = AuthPlan::Password(Some("wrong password".into()));
    p.jumps = vec![hop(&s, "bastion one"), bad];
    let (_handle, mut log) = open(&s, p).await;
    let wait = async {
        while let Some(line) = log.recv().await {
            if line.starts_with("closed:") {
                return line;
            }
            if line.starts_with("unexpected prompt") {
                // A wrong saved password asks again; cancelling ends the login.
                continue;
            }
        }
        panic!("no close event");
    };
    let line = tokio::time::timeout(Duration::from_secs(60), wait)
        .await
        .expect("closed in time");
    assert!(
        line.starts_with("closed:Jump host \"bastion two\": Login failed"),
        "{line}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn local_tunnel_carries_bytes() {
    let Some(s) = server("local_tunnel_carries_bytes") else {
        return;
    };
    let echo = echo_server().await;
    let (handle, mut log) = open(&s, params(&s)).await;
    // Started before the login: it waits for it.
    let tunnel = handle.start_tunnel(TunnelSpec::Local {
        listen: "127.0.0.1".into(),
        listen_port: 0,
        target: "127.0.0.1".into(),
        target_port: echo,
    });
    connected(&mut log).await;
    let port = running(&tunnel).await;
    for _ in 0..3 {
        let stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        round_trip(stream, 4 << 20).await;
    }
    tunnel.stop();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(tunnel.state(), TunnelState::Stopped);
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    close(handle, log).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_tunnel_carries_bytes_and_stops() {
    let Some(s) = server("remote_tunnel_carries_bytes_and_stops") else {
        return;
    };
    let echo = echo_server().await;
    let (handle, mut log) = open(&s, params(&s)).await;
    connected(&mut log).await;
    let tunnel = handle.start_tunnel(TunnelSpec::Remote {
        bind: "127.0.0.1".into(),
        bind_port: 0,
        target: "127.0.0.1".into(),
        target_port: echo,
    });
    let port = running(&tunnel).await;
    assert_ne!(port, 0);
    let stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    round_trip(stream, 4 << 20).await;
    // Stopping cancels the forward on the server: the port no longer forwards.
    tunnel.stop();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(tunnel.state(), TunnelState::Stopped);
    match TcpStream::connect(("127.0.0.1", port)).await {
        Err(_) => {}
        Ok(mut stream) => {
            let mut buf = [0u8; 1];
            let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await;
            assert!(
                matches!(read, Ok(Ok(0)) | Ok(Err(_))),
                "port still forwards"
            );
        }
    }
    close(handle, log).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dynamic_tunnel_serves_socks5_and_works_as_a_proxy() {
    let Some(s) = server("dynamic_tunnel_serves_socks5_and_works_as_a_proxy") else {
        return;
    };
    let echo = echo_server().await;
    let (handle, mut log) = open(&s, params(&s)).await;
    connected(&mut log).await;
    let tunnel = handle.start_tunnel(TunnelSpec::Dynamic {
        listen: "127.0.0.1".into(),
        listen_port: 0,
    });
    let port = running(&tunnel).await;

    // A plain SOCKS5 client through the tunnel to the echo server.
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    stream.write_all(&[5, 1, 0]).await.expect("greeting");
    let mut answer = [0u8; 2];
    stream.read_exact(&mut answer).await.expect("method");
    assert_eq!(answer, [5, 0]);
    let mut request = vec![5, 1, 0, 3, 9];
    request.extend_from_slice(b"localhost");
    request.extend_from_slice(&echo.to_be_bytes());
    stream.write_all(&request).await.expect("request");
    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.expect("reply");
    assert_eq!(reply[1], 0, "SOCKS reply {reply:?}");
    round_trip(stream, 1 << 20).await;

    // A second session that uses the tunnel as its SOCKS5 proxy (spec F2 proxy).
    let mut p = params(&s);
    p.proxy = Some(Proxy {
        kind: ProxyKind::Socks5,
        host: "127.0.0.1".into(),
        port,
        user: None,
        password: None,
    });
    let (second, mut second_log) = open(&s, p).await;
    connected(&mut second_log).await;
    close(second, second_log).await;
    close(handle, log).await;
    // The tunnel ends with its session.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(tunnel.state(), TunnelState::Stopped);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proxy_that_refuses_gives_a_plain_error() {
    let Some(s) = server("a_proxy_that_refuses_gives_a_plain_error") else {
        return;
    };
    // An "HTTP proxy" that refuses everything with 403.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
        }
    });
    let mut p = params(&s);
    p.proxy = Some(Proxy {
        kind: ProxyKind::Http,
        host: "127.0.0.1".into(),
        port,
        user: None,
        password: None,
    });
    let (_handle, mut log) = open(&s, p).await;
    let wait = async {
        while let Some(line) = log.recv().await {
            if line.starts_with("closed:") {
                return line;
            }
        }
        panic!("no close event");
    };
    let line = tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .expect("closed in time");
    assert_eq!(
        line,
        "closed:Proxy: The proxy does not allow connections to this server."
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn probe_port_through_the_session() {
    let Some(s) = server("probe_port_through_the_session") else {
        return;
    };
    let echo = echo_server().await;
    let (handle, mut log) = open(&s, params(&s)).await;
    let timeout = Duration::from_secs(5);
    // Not logged in yet: nothing is tried.
    assert_eq!(
        handle.probe_port("127.0.0.1".into(), echo, timeout).await,
        None
    );
    connected(&mut log).await;
    let open = handle.probe_port("127.0.0.1".into(), echo, timeout).await;
    assert!(matches!(open, Some(Ok(_))), "{open:?}");
    let closed = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let closed_port = closed.local_addr().expect("addr").port();
    drop(closed);
    let refused = handle
        .probe_port("127.0.0.1".into(), closed_port, timeout)
        .await;
    assert_eq!(refused, Some(Err(())));
    close(handle, log).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn exec_channel_streams_command_output() {
    let Some(s) = server("exec_channel_streams_command_output") else {
        return;
    };
    let (handle, mut log) = open(&s, params(&s)).await;
    connected(&mut log).await;
    let mut stream = handle
        .open_exec("echo one; sleep 1; echo two".to_owned())
        .await
        .expect("exec");
    let mut out = String::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_string(&mut out))
        .await
        .expect("output in time")
        .expect("read");
    assert_eq!(out, "one\ntwo\n");
    drop(stream);
    close(handle, log).await;
}

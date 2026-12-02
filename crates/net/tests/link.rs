//! TCP client, TCP server and UDP links against local sockets (127.0.0.1 only).

mod common;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use common::{ended, next};
use futures::channel::mpsc::UnboundedReceiver;
use shellf_net::{LinkOptions, NetEvent, SendTarget, tcp_connect, tcp_listen, udp_open};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const TIMEOUT: Duration = Duration::from_secs(5);

async fn read_exact(s: &mut TcpStream, n: usize) -> Vec<u8> {
    let mut buf = vec![0; n];
    tokio::time::timeout(TIMEOUT, s.read_exact(&mut buf))
        .await
        .expect("read timed out")
        .expect("read failed");
    buf
}

/// Collects `Received` data of one conn until `n` bytes arrived (TCP may split chunks).
async fn received(rx: &mut UnboundedReceiver<NetEvent>, want_conn: u64, n: usize) -> Vec<u8> {
    let mut got = Vec::new();
    while got.len() < n {
        match next(rx).await {
            NetEvent::Received { conn, data, .. } if conn == want_conn => got.extend(data),
            other => panic!("unexpected event {other:?}"),
        }
    }
    got
}

async fn listening(rx: &mut UnboundedReceiver<NetEvent>) -> SocketAddr {
    match next(rx).await {
        NetEvent::Listening { local } => local,
        other => panic!("expected Listening, got {other:?}"),
    }
}

#[tokio::test]
async fn tcp_client_sends_receives_and_sees_close() {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let rt = tokio::runtime::Handle::current();
    let (link, mut rx) = tcp_connect(
        &rt,
        "127.0.0.1".into(),
        port,
        TIMEOUT,
        LinkOptions::default(),
    );
    let (mut server, _) = listener.accept().await.unwrap();

    match next(&mut rx).await {
        NetEvent::Connected { conn, peer, local } => {
            assert_eq!(conn, 1);
            assert_eq!(peer.port(), port);
            assert_eq!(local, server.peer_addr().unwrap());
        }
        other => panic!("expected Connected, got {other:?}"),
    }

    link.send(SendTarget::All, b"hello".to_vec());
    match next(&mut rx).await {
        NetEvent::Sent {
            conn: 1,
            data,
            auto: false,
            ..
        } => assert_eq!(data, b"hello"),
        other => panic!("expected Sent, got {other:?}"),
    }
    assert_eq!(read_exact(&mut server, 5).await, b"hello");

    server.write_all(b"world").await.unwrap();
    assert_eq!(received(&mut rx, 1, 5).await, b"world");

    drop(server);
    assert_eq!(
        next(&mut rx).await,
        NetEvent::Closed {
            conn: 1,
            peer: SocketAddr::new(LOCAL, port),
            reason: "closed by the other side".into()
        }
    );
    assert_eq!(next(&mut rx).await, NetEvent::Stopped);
    assert!(ended(&mut rx).await);
    drop(link);
}

#[tokio::test]
async fn tcp_client_with_brackets_and_stop() {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let rt = tokio::runtime::Handle::current();
    let (link, mut rx) = tcp_connect(
        &rt,
        "[127.0.0.1]".into(),
        port,
        TIMEOUT,
        LinkOptions::default(),
    );
    let (mut server, _) = listener.accept().await.unwrap();
    assert!(matches!(
        next(&mut rx).await,
        NetEvent::Connected { conn: 1, .. }
    ));
    link.stop();
    assert!(matches!(
        next(&mut rx).await,
        NetEvent::Closed { conn: 1, ref reason, .. } if reason == "closed"
    ));
    assert_eq!(next(&mut rx).await, NetEvent::Stopped);
    let mut buf = [0u8; 1];
    assert_eq!(server.read(&mut buf).await.unwrap(), 0);
}

#[tokio::test]
async fn tcp_client_drop_handle_stops() {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let rt = tokio::runtime::Handle::current();
    let (link, mut rx) = tcp_connect(
        &rt,
        "127.0.0.1".into(),
        port,
        TIMEOUT,
        LinkOptions::default(),
    );
    let _server = listener.accept().await.unwrap();
    assert!(matches!(next(&mut rx).await, NetEvent::Connected { .. }));
    let clone = link.clone();
    drop(link);
    drop(clone);
    assert!(matches!(next(&mut rx).await, NetEvent::Closed { .. }));
    assert_eq!(next(&mut rx).await, NetEvent::Stopped);
}

#[tokio::test]
async fn tcp_client_telnet_filter() {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let rt = tokio::runtime::Handle::current();
    let options = LinkOptions {
        echo: false,
        telnet: true,
    };
    let (_link, mut rx) = tcp_connect(&rt, "127.0.0.1".into(), port, TIMEOUT, options);
    let (mut server, _) = listener.accept().await.unwrap();
    assert!(matches!(next(&mut rx).await, NetEvent::Connected { .. }));

    server.write_all(&[255, 253, 24]).await.unwrap();
    match next(&mut rx).await {
        NetEvent::Sent {
            data, auto: true, ..
        } => assert_eq!(data, vec![255, 252, 24]),
        other => panic!("expected auto Sent, got {other:?}"),
    }
    assert_eq!(read_exact(&mut server, 3).await, vec![255, 252, 24]);
    server.write_all(b"login: ").await.unwrap();
    assert_eq!(received(&mut rx, 1, 7).await, b"login: ");
}

#[tokio::test]
async fn tcp_client_closed_port_gives_error_then_stopped() {
    // Bind and drop to find a port nobody listens on.
    let port = {
        let l = TcpListener::bind((LOCAL, 0)).await.unwrap();
        l.local_addr().unwrap().port()
    };
    let rt = tokio::runtime::Handle::current();
    let (_link, mut rx) = tcp_connect(
        &rt,
        "127.0.0.1".into(),
        port,
        TIMEOUT,
        LinkOptions::default(),
    );
    assert_eq!(
        next(&mut rx).await,
        NetEvent::Error("connection refused".into())
    );
    assert_eq!(next(&mut rx).await, NetEvent::Stopped);
    assert!(ended(&mut rx).await);
}

#[tokio::test]
async fn tcp_server_two_clients() {
    let rt = tokio::runtime::Handle::current();
    let (link, mut rx) = tcp_listen(&rt, LOCAL, 0, LinkOptions::default());
    let addr = listening(&mut rx).await;
    assert_eq!(addr.ip(), LOCAL);
    assert_ne!(addr.port(), 0);

    let mut a = TcpStream::connect(addr).await.unwrap();
    let a_peer = match next(&mut rx).await {
        NetEvent::Connected {
            conn: 1,
            peer,
            local,
        } => {
            assert_eq!(local, addr);
            peer
        }
        other => panic!("expected Connected 1, got {other:?}"),
    };
    assert_eq!(a_peer, a.local_addr().unwrap());
    let mut b = TcpStream::connect(addr).await.unwrap();
    assert!(matches!(
        next(&mut rx).await,
        NetEvent::Connected { conn: 2, .. }
    ));

    a.write_all(b"from a").await.unwrap();
    assert_eq!(received(&mut rx, 1, 6).await, b"from a");
    b.write_all(b"from b").await.unwrap();
    assert_eq!(received(&mut rx, 2, 6).await, b"from b");

    // To one client.
    link.send(SendTarget::Conn(2), b"only b".to_vec());
    assert!(matches!(
        next(&mut rx).await,
        NetEvent::Sent {
            conn: 2,
            auto: false,
            ..
        }
    ));
    assert_eq!(read_exact(&mut b, 6).await, b"only b");

    // To every client.
    link.send(SendTarget::All, b"all".to_vec());
    let mut conns = vec![];
    for _ in 0..2 {
        match next(&mut rx).await {
            NetEvent::Sent {
                conn,
                data,
                auto: false,
                ..
            } => {
                assert_eq!(data, b"all");
                conns.push(conn);
            }
            other => panic!("expected Sent, got {other:?}"),
        }
    }
    conns.sort_unstable();
    assert_eq!(conns, vec![1, 2]);
    assert_eq!(read_exact(&mut a, 3).await, b"all");
    assert_eq!(read_exact(&mut b, 3).await, b"all");

    // Unknown connection.
    link.send(SendTarget::Conn(9), b"x".to_vec());
    assert_eq!(
        next(&mut rx).await,
        NetEvent::Error("no such connection".into())
    );

    // Echo.
    link.set_options(LinkOptions {
        echo: true,
        telnet: false,
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    a.write_all(b"ping").await.unwrap();
    assert_eq!(received(&mut rx, 1, 4).await, b"ping");
    match next(&mut rx).await {
        NetEvent::Sent {
            conn: 1,
            data,
            auto: true,
            ..
        } => assert_eq!(data, b"ping"),
        other => panic!("expected echo, got {other:?}"),
    }
    assert_eq!(read_exact(&mut a, 4).await, b"ping");

    // Drop client 1; client 2 stays.
    link.disconnect(1);
    assert!(matches!(
        next(&mut rx).await,
        NetEvent::Closed { conn: 1, ref reason, .. } if reason == "closed"
    ));
    let mut buf = [0u8; 1];
    assert_eq!(a.read(&mut buf).await.unwrap(), 0);
    link.send(SendTarget::All, b"left".to_vec());
    assert!(matches!(
        next(&mut rx).await,
        NetEvent::Sent { conn: 2, .. }
    ));
    assert_eq!(read_exact(&mut b, 4).await, b"left");

    // Client 2 leaves by itself, then the server stops.
    drop(b);
    assert!(matches!(
        next(&mut rx).await,
        NetEvent::Closed { conn: 2, ref reason, .. } if reason == "closed by the other side"
    ));
    link.send(SendTarget::All, b"nobody".to_vec());
    assert_eq!(
        next(&mut rx).await,
        NetEvent::Error("no clients connected".into())
    );
    link.stop();
    assert_eq!(next(&mut rx).await, NetEvent::Stopped);
    assert!(ended(&mut rx).await);
    assert!(TcpStream::connect(addr).await.is_err());
}

#[tokio::test]
async fn tcp_server_stop_closes_clients() {
    let rt = tokio::runtime::Handle::current();
    let (link, mut rx) = tcp_listen(&rt, LOCAL, 0, LinkOptions::default());
    let addr = listening(&mut rx).await;
    let mut a = TcpStream::connect(addr).await.unwrap();
    assert!(matches!(
        next(&mut rx).await,
        NetEvent::Connected { conn: 1, .. }
    ));
    drop(link);
    assert!(matches!(
        next(&mut rx).await,
        NetEvent::Closed { conn: 1, .. }
    ));
    assert_eq!(next(&mut rx).await, NetEvent::Stopped);
    let mut buf = [0u8; 1];
    assert_eq!(a.read(&mut buf).await.unwrap(), 0);
}

#[tokio::test]
async fn tcp_server_port_in_use() {
    let taken = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = taken.local_addr().unwrap().port();
    let rt = tokio::runtime::Handle::current();
    let (_link, mut rx) = tcp_listen(&rt, LOCAL, port, LinkOptions::default());
    assert_eq!(
        next(&mut rx).await,
        NetEvent::Error("address in use".into())
    );
    assert_eq!(next(&mut rx).await, NetEvent::Stopped);
}

#[tokio::test]
async fn udp_echo_between_two_sockets() {
    let rt = tokio::runtime::Handle::current();
    let echo_opts = LinkOptions {
        echo: true,
        telnet: false,
    };
    let (_server, mut srx) = udp_open(&rt, LOCAL, 0, echo_opts);
    let server_addr = listening(&mut srx).await;
    let (client, mut crx) = udp_open(&rt, LOCAL, 0, LinkOptions::default());
    let client_addr = listening(&mut crx).await;

    // Nobody sent us anything yet.
    client.send(SendTarget::All, b"x".to_vec());
    assert_eq!(
        next(&mut crx).await,
        NetEvent::Error("no address to send to".into())
    );

    client.send(
        SendTarget::To {
            host: "127.0.0.1".into(),
            port: server_addr.port(),
        },
        b"marco".to_vec(),
    );
    assert_eq!(
        next(&mut crx).await,
        NetEvent::Sent {
            conn: 0,
            peer: server_addr,
            data: b"marco".to_vec(),
            auto: false
        }
    );
    assert_eq!(
        next(&mut srx).await,
        NetEvent::Received {
            conn: 0,
            peer: client_addr,
            data: b"marco".to_vec()
        }
    );
    assert_eq!(
        next(&mut srx).await,
        NetEvent::Sent {
            conn: 0,
            peer: client_addr,
            data: b"marco".to_vec(),
            auto: true
        }
    );
    assert_eq!(
        next(&mut crx).await,
        NetEvent::Received {
            conn: 0,
            peer: server_addr,
            data: b"marco".to_vec()
        }
    );

    // "All" now goes to the last sender.
    client.send(SendTarget::All, b"again".to_vec());
    assert!(matches!(next(&mut crx).await, NetEvent::Sent { peer, .. } if peer == server_addr));
    assert!(
        matches!(next(&mut srx).await, NetEvent::Received { ref data, .. } if data == b"again")
    );

    client.stop();
    // The echo of "again" may arrive before the stop is seen.
    loop {
        match next(&mut crx).await {
            NetEvent::Stopped => break,
            NetEvent::Received { .. } => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(ended(&mut crx).await);
}

#[tokio::test]
async fn udp_plain_socket_receives() {
    let rt = tokio::runtime::Handle::current();
    let (link, mut rx) = udp_open(&rt, LOCAL, 0, LinkOptions::default());
    let addr = listening(&mut rx).await;
    let other = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    other.send_to(b"\x00\xff", addr).await.unwrap();
    assert_eq!(
        next(&mut rx).await,
        NetEvent::Received {
            conn: 0,
            peer: other.local_addr().unwrap(),
            data: vec![0, 255]
        }
    );
    link.send(
        SendTarget::To {
            host: "".into(),
            port: 9,
        },
        b"x".to_vec(),
    );
    assert_eq!(next(&mut rx).await, NetEvent::Error("no host given".into()));
}

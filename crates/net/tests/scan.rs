//! Port check and name lookup against local sockets (127.0.0.1 only).

mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use common::{ended, next};
use shellf_net::{ScanEvent, lookup, port_check};
use tokio::net::TcpListener;

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

#[tokio::test]
async fn one_open_one_closed() {
    let open = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let open_port = open.local_addr().unwrap().port();
    let closed_port = {
        let l = TcpListener::bind((LOCAL, 0)).await.unwrap();
        l.local_addr().unwrap().port()
    };
    let rt = tokio::runtime::Handle::current();
    let (_handle, mut rx) = port_check(
        &rt,
        "127.0.0.1".into(),
        vec![open_port, closed_port],
        Duration::from_secs(2),
    );
    let mut results = Vec::new();
    loop {
        match next(&mut rx).await {
            ScanEvent::Port { port, open, time } => {
                assert_eq!(open, time.is_some());
                results.push((port, open));
            }
            ScanEvent::Done => break,
            ScanEvent::Error(e) => panic!("error {e}"),
        }
    }
    results.sort_unstable();
    let mut want = vec![(open_port, true), (closed_port, false)];
    want.sort_unstable();
    assert_eq!(results, want);
}

#[tokio::test]
async fn bad_host_gives_error_then_done() {
    let rt = tokio::runtime::Handle::current();
    let (_handle, mut rx) = port_check(&rt, " ".into(), vec![22], Duration::from_secs(1));
    assert_eq!(
        next(&mut rx).await,
        ScanEvent::Error("no host given".into())
    );
    assert_eq!(next(&mut rx).await, ScanEvent::Done);
    assert!(ended(&mut rx).await);
}

#[tokio::test]
async fn dropping_the_handle_cancels() {
    let rt = tokio::runtime::Handle::current();
    let ports: Vec<u16> = (1..=1024).collect();
    let (handle, mut rx) = port_check(&rt, "127.0.0.1".into(), ports, Duration::from_secs(2));
    drop(handle);
    // The channel ends (the task was aborted) without necessarily reaching Done.
    assert!(
        tokio::time::timeout(Duration::from_secs(5), async {
            use futures::StreamExt;
            while rx.next().await.is_some() {}
        })
        .await
        .is_ok()
    );
}

#[tokio::test]
async fn lookup_localhost() {
    let ips = lookup("localhost".into()).await.unwrap();
    assert!(!ips.is_empty());
    assert!(ips.iter().all(|ip| ip.is_loopback()));
    let mut unique = ips.clone();
    unique.dedup();
    assert_eq!(unique.len(), ips.len());
    assert_eq!(lookup("127.0.0.1".into()).await, Ok(vec![LOCAL]));
    assert_eq!(lookup("".into()).await, Err("no host given".into()));
}

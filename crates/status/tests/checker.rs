//! The checker against real TCP ports: a local listener, a closed port, and the test sshd
//! (`scripts/ssh-test-server.sh`, `SHELLF_TEST_SSH_HOST`/`_PORT`; skipped when not set).

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use shellf_core::{SessionId, StatusMethod};
use shellf_status::{
    JumpRoute, NoJumps, Pinger, ProbeFuture, State, StatusChecker, Target, checker::tcp_check,
};
use zeroize::Zeroizing;

fn no_ping() -> Pinger {
    Arc::new(|_: IpAddr, _| None)
}

fn target(host: &str, port: u16, method: StatusMethod) -> Target {
    Target {
        id: SessionId::new(),
        host: Zeroizing::new(host.to_owned()),
        port,
        method,
        interval: Duration::from_secs(10),
        jump: None,
    }
}

/// Waits until `id` has a state other than `Checking`/`NotChecked`.
async fn settled(checker: &StatusChecker, id: SessionId) -> State {
    for _ in 0..200 {
        match checker.states().get(&id) {
            Some(State::Checking | State::NotChecked) | None => {}
            Some(state) => return *state,
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no result");
}

/// A free local port with nothing listening.
fn closed_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.local_addr().expect("addr").port()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_and_closed_ports() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let open = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            drop(stream);
        }
    });
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&wakes);
    let checker = StatusChecker::start(
        &tokio::runtime::Handle::current(),
        no_ping(),
        Arc::new(NoJumps),
        move || {
            counter.fetch_add(1, Ordering::Relaxed);
        },
    );
    let up = target("127.0.0.1", open, StatusMethod::Port);
    let down = target("127.0.0.1", closed_port(), StatusMethod::Both);
    let pinged = target("localhost", closed_port(), StatusMethod::Both);
    checker.set_targets(vec![up.clone(), down.clone(), pinged.clone()]);
    assert!(matches!(
        settled(&checker, up.id).await,
        State::Online { .. }
    ));
    assert!(matches!(
        settled(&checker, down.id).await,
        State::Offline { .. }
    ));
    assert!(matches!(
        settled(&checker, pinged.id).await,
        State::Offline { .. }
    ));
    assert!(wakes.load(Ordering::Relaxed) >= 1);
    assert!(!checker.take_changes().is_empty());

    // Locking forgets everything; nothing comes back until new targets arrive.
    checker.pause();
    assert!(checker.states().is_empty());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(checker.take_changes().is_empty());
}

/// "Check now" on a machine with checks off still checks it once (owner feedback).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn check_once_without_checks_on() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let open = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            drop(stream);
        }
    });
    let checker = StatusChecker::start(
        &tokio::runtime::Handle::current(),
        no_ping(),
        Arc::new(NoJumps),
        || {},
    );
    let up = target("127.0.0.1", open, StatusMethod::Port);
    let down = target("127.0.0.1", closed_port(), StatusMethod::Port);
    checker.check_once(up.clone());
    checker.check_once(down.clone());
    assert!(matches!(
        settled(&checker, up.id).await,
        State::Online { .. }
    ));
    assert!(matches!(
        settled(&checker, down.id).await,
        State::Offline { .. }
    ));
    // Not scheduled: no further checks change the state.
    checker.take_changes();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(checker.take_changes().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ping_only_when_port_closed() {
    let pinger: Pinger = Arc::new(|_: IpAddr, _| Some(Duration::from_millis(3)));
    let checker = StatusChecker::start(
        &tokio::runtime::Handle::current(),
        pinger,
        Arc::new(NoJumps),
        || {},
    );
    let t = target("127.0.0.1", closed_port(), StatusMethod::Both);
    checker.set_targets(vec![t.clone()]);
    assert_eq!(
        settled(&checker, t.id).await,
        State::PingOnly {
            latency: Duration::from_millis(3)
        }
    );
}

struct OneJump(SessionId);

impl JumpRoute for OneJump {
    fn probe(&self, jump: SessionId, _: String, port: u16, _: Duration) -> ProbeFuture {
        let open = jump == self.0;
        Box::pin(async move {
            open.then_some(if port == 22 {
                Ok(Duration::ZERO)
            } else {
                Err(())
            })
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn behind_jump_host() {
    let open_jump = SessionId::new();
    let checker = StatusChecker::start(
        &tokio::runtime::Handle::current(),
        no_ping(),
        Arc::new(OneJump(open_jump)),
        || {},
    );
    let mut reachable = target("10.0.0.1", 22, StatusMethod::Both);
    reachable.jump = Some(open_jump);
    let mut closed = target("10.0.0.2", 23, StatusMethod::Both);
    closed.jump = Some(open_jump);
    let mut unknown = target("10.0.0.3", 22, StatusMethod::Both);
    unknown.jump = Some(SessionId::new());
    checker.set_targets(vec![reachable.clone(), closed.clone(), unknown.clone()]);
    assert!(matches!(
        settled(&checker, reachable.id).await,
        State::Online { .. }
    ));
    assert!(matches!(
        settled(&checker, closed.id).await,
        State::Offline { .. }
    ));
    assert_eq!(settled(&checker, unknown.id).await, State::BehindJump);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn many_machines_at_most_32_at_once() {
    static RUNNING: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);
    let pinger: Pinger = Arc::new(|_: IpAddr, _| {
        let now = RUNNING.fetch_add(1, Ordering::SeqCst) + 1;
        PEAK.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(20));
        RUNNING.fetch_sub(1, Ordering::SeqCst);
        Some(Duration::from_millis(1))
    });
    let checker = StatusChecker::start(
        &tokio::runtime::Handle::current(),
        pinger,
        Arc::new(NoJumps),
        || {},
    );
    let targets: Vec<Target> = (0..500)
        .map(|_| target("127.0.0.1", 22, StatusMethod::Ping))
        .collect();
    checker.set_targets(targets.clone());
    for t in &targets {
        assert!(matches!(
            settled(&checker, t.id).await,
            State::Online { .. }
        ));
    }
    let peak = PEAK.load(Ordering::SeqCst);
    assert!(peak <= 32 && peak > 1, "{peak}");
}

#[tokio::test]
async fn test_sshd_port_answers() {
    let (Ok(host), Ok(port)) = (
        std::env::var("SHELLF_TEST_SSH_HOST"),
        std::env::var("SHELLF_TEST_SSH_PORT"),
    ) else {
        eprintln!("SKIPPED: SHELLF_TEST_SSH_HOST/_PORT not set");
        return;
    };
    let port: u16 = port.parse().expect("port");
    let ip: IpAddr = host.parse().unwrap_or(IpAddr::from([127, 0, 0, 1]));
    let time = tcp_check(SocketAddr::new(ip, port), Duration::from_secs(3)).await;
    assert!(time.is_some(), "the test sshd did not answer");
}

//! Integration tests against a real OpenSSH server (decision 043).
//!
//! Start one with `sudo scripts/ssh-test-server.sh` and export the variables it prints
//! (`SHELLF_TEST_SSH_HOST`, `_PORT`, `_USER`, `_PASSWORD`, `_KEY`, `_KEY_ENCRYPTED`,
//! `_KEY_PASSPHRASE`, `_KEY_RSA`). Without them every server test prints a SKIPPED line and
//! passes, unless `SHELLF_TEST_SSH_REQUIRED=1` (CI), which turns a skip into a failure.
//!
//! The agent and auto tests need their own `SSH_AUTH_SOCK` and `HOME`. Setting environment
//! variables in a running test process is `unsafe` (and the workspace denies `unsafe`), so
//! they run the matching `*_child` test in a fresh copy of this test binary instead.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use shellf_core::{KnownHost, SecretString};
use shellf_ssh::{
    AuthPlan, CloseReason, ConnectParams, Event, KeySource, OutputSink, Prompt, PtySize,
    SessionHandle, Status, Timeouts, fingerprint_sha256, start,
};

struct Server {
    host: String,
    port: u16,
    user: String,
    password: String,
    key: PathBuf,
    key_encrypted: PathBuf,
    passphrase: String,
    key_rsa: Option<PathBuf>,
}

const VARS: [&str; 7] = [
    "SHELLF_TEST_SSH_HOST",
    "SHELLF_TEST_SSH_PORT",
    "SHELLF_TEST_SSH_USER",
    "SHELLF_TEST_SSH_PASSWORD",
    "SHELLF_TEST_SSH_KEY",
    "SHELLF_TEST_SSH_KEY_ENCRYPTED",
    "SHELLF_TEST_SSH_KEY_PASSPHRASE",
];

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The test server, or `None` (after a SKIPPED line) when it is not configured.
fn server(test: &str) -> Option<Server> {
    let missing: Vec<&str> = VARS.iter().copied().filter(|v| var(v).is_none()).collect();
    if !missing.is_empty() {
        if var("SHELLF_TEST_SSH_REQUIRED").as_deref() == Some("1") {
            panic!(
                "{test}: SHELLF_TEST_SSH_REQUIRED=1 but these are not set: {}",
                missing.join(", ")
            );
        }
        println!(
            "SKIPPED {test}: no test SSH server (set {}; see scripts/ssh-test-server.sh)",
            missing.join(", ")
        );
        return None;
    }
    let get = |n: &str| var(n).unwrap_or_default();
    Some(Server {
        host: get("SHELLF_TEST_SSH_HOST"),
        port: get("SHELLF_TEST_SSH_PORT")
            .parse()
            .expect("port is a number"),
        user: get("SHELLF_TEST_SSH_USER"),
        password: get("SHELLF_TEST_SSH_PASSWORD"),
        key: get("SHELLF_TEST_SSH_KEY").into(),
        key_encrypted: get("SHELLF_TEST_SSH_KEY_ENCRYPTED").into(),
        passphrase: get("SHELLF_TEST_SSH_KEY_PASSPHRASE"),
        key_rsa: var("SHELLF_TEST_SSH_KEY_RSA").map(PathBuf::from),
    })
}

/// Collects output and counts bytes.
#[derive(Default)]
struct Sink {
    bytes: AtomicU64,
    keep: bool,
    text: Mutex<Vec<u8>>,
}

impl OutputSink for Sink {
    fn output(&self, data: &[u8]) {
        self.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
        if self.keep {
            self.text.lock().unwrap().extend_from_slice(data);
        }
    }
}

impl Sink {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.text.lock().unwrap()).into_owned()
    }
}

const PTY: PtySize = PtySize {
    cols: 80,
    rows: 24,
    width_px: 640,
    height_px: 384,
};

fn params(s: &Server, auth: AuthPlan) -> ConnectParams {
    ConnectParams {
        label: "test".into(),
        host: s.host.clone(),
        port: s.port,
        user: s.user.clone(),
        auth,
        term: "xterm-256color".into(),
        pty: PTY,
        known_hosts: Vec::new(),
        timeouts: Timeouts::default(),
        allow_legacy: false,
        compression: false,
        on_login: shellf_ssh::LoginActions::default(),
        jumps: Vec::new(),
        proxy: None,
    }
}

/// What to do once the shell is up, in order.
enum Step {
    Send(String),
    WaitFor(String),
    Resize(PtySize),
    Close,
    /// Wait until `Status(Connected)` has arrived this many times (a login shell after the
    /// "On login" command sends it again).
    WaitConnected(usize),
}

fn send(s: &str) -> Step {
    Step::Send(s.to_owned())
}

/// How to answer the unknown host key prompt.
#[derive(Clone, Copy)]
enum HostKeyAnswer {
    Trust,
    Reject,
    /// Drop the reply without answering (the same as Cancel).
    Drop,
    /// Trust it, but only after this long (the user thinking about it).
    TrustAfter(Duration),
}

/// How to answer prompts. `None` in a queue drops the reply (cancel).
struct Answers {
    host_key: HostKeyAnswer,
    passwords: VecDeque<Option<String>>,
    passphrases: VecDeque<Option<String>>,
    kbd: VecDeque<Option<String>>,
}

impl Answers {
    fn none() -> Self {
        Self {
            host_key: HostKeyAnswer::Trust,
            passwords: VecDeque::new(),
            passphrases: VecDeque::new(),
            kbd: VecDeque::new(),
        }
    }
}

struct Outcome {
    /// Short names of every event, in order ("status:Connecting", "prompt:password retry=false").
    log: Vec<String>,
    new_host_keys: Vec<KnownHost>,
    changed: Vec<(String, String)>,
    exit_status: Option<u32>,
    closed: CloseReason,
    sink: Arc<Sink>,
    handle: SessionHandle,
    connected_for: Option<Duration>,
}

fn secret(s: &str) -> SecretString {
    SecretString::from(s)
}

fn run(params: ConnectParams, answers: Answers, script: Vec<Step>, keep: bool) -> Outcome {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let sink = Arc::new(Sink {
        keep,
        ..Sink::default()
    });
    let (handle, mut rx) = start(rt.handle(), params, sink.clone());
    let mut answers = answers;
    let mut script: VecDeque<Step> = script.into();
    let mut log = Vec::new();
    let mut new_host_keys = Vec::new();
    let mut changed = Vec::new();
    let mut exit_status = None;
    let mut connected_at = None;
    let closed = rt.block_on(async {
        let deadline = tokio::time::sleep(Duration::from_secs(90));
        tokio::pin!(deadline);
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        loop {
            tokio::select! {
                event = rx.recv() => {
                    let Some(event) = event else { panic!("events ended without Closed: {log:?}") };
                    match event {
                        Event::Status(s) => {
                            log.push(format!("status:{s:?}"));
                            if s == Status::Connected {
                                connected_at = Some(Instant::now());
                            }
                        }
                        Event::Prompt(p) => match p {
                            Prompt::UnknownHostKey { fingerprint, key_type, reply, .. } => {
                                assert!(fingerprint.starts_with("SHA256:"), "{fingerprint}");
                                log.push(format!("prompt:host-key {key_type}"));
                                match answers.host_key {
                                    HostKeyAnswer::Trust => { let _ = reply.send(true); }
                                    HostKeyAnswer::Reject => { let _ = reply.send(false); }
                                    HostKeyAnswer::Drop => drop(reply),
                                    HostKeyAnswer::TrustAfter(wait) => {
                                        tokio::spawn(async move {
                                            tokio::time::sleep(wait).await;
                                            let _ = reply.send(true);
                                        });
                                    }
                                }
                            }
                            Prompt::Password { retry, reply, .. } => {
                                log.push(format!("prompt:password retry={retry}"));
                                if let Some(Some(pw)) = answers.passwords.pop_front() {
                                    let _ = reply.send(Some(secret(&pw)));
                                }
                            }
                            Prompt::KeyPassphrase { retry, reply, .. } => {
                                log.push(format!("prompt:passphrase retry={retry}"));
                                if let Some(Some(pw)) = answers.passphrases.pop_front() {
                                    let _ = reply.send(Some(secret(&pw)));
                                }
                            }
                            Prompt::KeyboardInteractive { prompts, reply, .. } => {
                                log.push(format!("prompt:kbd {}", prompts.len()));
                                if let Some(Some(answer)) = answers.kbd.pop_front() {
                                    let replies = prompts.iter().map(|_| secret(&answer)).collect();
                                    let _ = reply.send(Some(replies));
                                }
                            }
                        },
                        Event::Banner(_) => log.push("banner".into()),
                        Event::Hop(name) => log.push(format!("hop:{}", name.unwrap_or_default())),
                        Event::NewHostKey(k) => {
                            log.push("new-host-key".into());
                            new_host_keys.push(k);
                        }
                        Event::HostKeyChanged { known_fingerprint, offered_fingerprint, .. } => {
                            log.push("host-key-changed".into());
                            changed.push((known_fingerprint, offered_fingerprint));
                        }
                        Event::ExitStatus(code) => {
                            log.push(format!("exit:{code}"));
                            exit_status = Some(code);
                        }
                        Event::Closed(reason) => {
                            log.push("closed".into());
                            return reason;
                        }
                    }
                }
                _ = tick.tick() => {}
                () = &mut deadline => panic!("session did not finish in time: {log:?}"),
            }
            if connected_at.is_some() {
                while let Some(step) = script.front() {
                    match step {
                        Step::WaitFor(text) if !sink.text().contains(text.as_str()) => break,
                        Step::WaitFor(_) => {}
                        Step::WaitConnected(n)
                            if log.iter().filter(|l| *l == "status:Connected").count() < *n =>
                        {
                            break;
                        }
                        Step::WaitConnected(_) => {}
                        Step::Send(text) => handle.send(text.clone().into_bytes()),
                        Step::Resize(size) => handle.resize(*size),
                        Step::Close => handle.close(),
                    }
                    script.pop_front();
                }
            }
        }
    });
    // Exactly one Closed, and nothing after it.
    let rest =
        rt.block_on(async { tokio::time::timeout(Duration::from_millis(200), rx.recv()).await });
    assert!(matches!(rest, Ok(None)), "events after Closed");
    assert_eq!(log.first().map(String::as_str), Some("status:Connecting"));
    Outcome {
        log,
        new_host_keys,
        changed,
        exit_status,
        closed,
        sink,
        connected_for: connected_at.map(|t| t.elapsed()),
        handle,
    }
}

fn exit_script() -> Vec<Step> {
    vec![send("exit\n")]
}

fn assert_logged_in(out: &Outcome) {
    assert!(
        out.log.iter().any(|l| l == "status:Connected"),
        "not connected: {:?} {:?}",
        out.log,
        out.closed
    );
    assert_eq!(out.closed, CloseReason::Exited, "{:?}", out.log);
}

fn prompts(out: &Outcome) -> Vec<&str> {
    out.log
        .iter()
        .filter(|l| l.starts_with("prompt:"))
        .map(String::as_str)
        .collect()
}

#[test]
fn password_saved_logs_in() {
    let Some(s) = server("password_saved_logs_in") else {
        return;
    };
    let out = run(
        params(&s, AuthPlan::Password(Some(secret(&s.password)))),
        Answers::none(),
        exit_script(),
        false,
    );
    assert_logged_in(&out);
    assert_eq!(prompts(&out), ["prompt:host-key ssh-ed25519"]);
    assert!(out.handle.is_closed());
}

#[test]
fn wrong_password_asks_again_with_retry() {
    let Some(s) = server("wrong_password_asks_again_with_retry") else {
        return;
    };
    let mut answers = Answers::none();
    answers.passwords.push_back(Some(s.password.clone()));
    let out = run(
        params(&s, AuthPlan::Password(Some(secret("not-the-password")))),
        answers,
        exit_script(),
        false,
    );
    assert_logged_in(&out);
    assert_eq!(
        prompts(&out),
        ["prompt:host-key ssh-ed25519", "prompt:password retry=true"]
    );
}

#[test]
fn password_prompt_three_wrong_tries_fail() {
    let Some(s) = server("password_prompt_three_wrong_tries_fail") else {
        return;
    };
    let mut answers = Answers::none();
    for _ in 0..3 {
        answers.passwords.push_back(Some("wrong".into()));
    }
    let out = run(params(&s, AuthPlan::Password(None)), answers, vec![], false);
    assert_eq!(
        prompts(&out),
        [
            "prompt:host-key ssh-ed25519",
            "prompt:password retry=false",
            "prompt:password retry=true",
            "prompt:password retry=true"
        ]
    );
    match &out.closed {
        CloseReason::AuthFailed(msg) => assert!(msg.contains("password"), "{msg}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn cancelled_password_prompt_fails_login() {
    let Some(s) = server("cancelled_password_prompt_fails_login") else {
        return;
    };
    let mut answers = Answers::none();
    answers.passwords.push_back(None);
    let out = run(params(&s, AuthPlan::Password(None)), answers, vec![], false);
    assert!(
        matches!(out.closed, CloseReason::AuthFailed(_)),
        "{:?}",
        out.closed
    );
}

#[test]
fn key_file_logs_in() {
    let Some(s) = server("key_file_logs_in") else {
        return;
    };
    let out = run(
        params(&s, AuthPlan::Key(KeySource::File(s.key.clone()))),
        Answers::none(),
        exit_script(),
        false,
    );
    assert_logged_in(&out);
    assert_eq!(prompts(&out), ["prompt:host-key ssh-ed25519"]);
}

#[test]
fn encrypted_key_asks_for_the_passphrase() {
    let Some(s) = server("encrypted_key_asks_for_the_passphrase") else {
        return;
    };
    let mut answers = Answers::none();
    answers
        .passphrases
        .push_back(Some("wrong passphrase".into()));
    answers.passphrases.push_back(Some(s.passphrase.clone()));
    let out = run(
        params(&s, AuthPlan::Key(KeySource::File(s.key_encrypted.clone()))),
        answers,
        exit_script(),
        false,
    );
    assert_logged_in(&out);
    assert_eq!(
        prompts(&out),
        [
            "prompt:host-key ssh-ed25519",
            "prompt:passphrase retry=false",
            "prompt:passphrase retry=true"
        ]
    );
}

#[test]
fn vault_key_text_logs_in() {
    let Some(s) = server("vault_key_text_logs_in") else {
        return;
    };
    let text = std::fs::read_to_string(&s.key).unwrap();
    let out = run(
        params(&s, AuthPlan::Key(KeySource::Vault(SecretString::new(text)))),
        Answers::none(),
        exit_script(),
        false,
    );
    assert_logged_in(&out);
}

#[test]
fn rsa_key_logs_in_with_sha2() {
    let Some(s) = server("rsa_key_logs_in_with_sha2") else {
        return;
    };
    let Some(rsa) = s.key_rsa.clone() else {
        println!("SKIPPED rsa_key_logs_in_with_sha2: SHELLF_TEST_SSH_KEY_RSA not set");
        return;
    };
    // OpenSSH 9.x refuses `ssh-rsa` (SHA-1) signatures by default, so a login proves SHA-2.
    let out = run(
        params(&s, AuthPlan::Key(KeySource::File(rsa))),
        Answers::none(),
        exit_script(),
        false,
    );
    assert_logged_in(&out);
}

#[test]
fn keyboard_interactive_answers_the_pam_prompt() {
    let Some(s) = server("keyboard_interactive_answers_the_pam_prompt") else {
        return;
    };
    let mut answers = Answers::none();
    answers.kbd.push_back(Some(s.password.clone()));
    let out = run(
        params(&s, AuthPlan::KeyboardInteractive),
        answers,
        exit_script(),
        false,
    );
    assert_logged_in(&out);
    assert_eq!(
        prompts(&out),
        ["prompt:host-key ssh-ed25519", "prompt:kbd 1"]
    );
}

#[test]
fn unknown_host_key_accepted_gives_new_host_key() {
    let Some(s) = server("unknown_host_key_accepted_gives_new_host_key") else {
        return;
    };
    let out = run(
        params(&s, AuthPlan::Password(Some(secret(&s.password)))),
        Answers::none(),
        exit_script(),
        false,
    );
    assert_logged_in(&out);
    assert_eq!(out.new_host_keys.len(), 1);
    let key = &out.new_host_keys[0];
    assert_eq!(key.host, s.host);
    assert_eq!(key.port, s.port);
    assert_eq!(key.key_type, "ssh-ed25519");
    assert!(key.added_unix_ms > 1_700_000_000_000);
    // The fingerprint is the one ssh-keygen shows for the server's host key.
    let pub_file = s.key.parent().unwrap().join("ssh_host_ed25519_key.pub");
    if let Ok(text) = std::fs::read_to_string(&pub_file) {
        let b64 = text.split_whitespace().nth(1).unwrap();
        assert_eq!(b64, key.public_key);
        let keygen = Command::new("ssh-keygen")
            .arg("-lf")
            .arg(&pub_file)
            .output()
            .unwrap();
        let keygen = String::from_utf8_lossy(&keygen.stdout);
        let fp = fingerprint_sha256(&key.public_key).unwrap();
        assert!(keygen.contains(&fp), "{keygen} vs {fp}");
    }

    // Next time the saved key is trusted without a prompt.
    let mut p = params(&s, AuthPlan::Password(Some(secret(&s.password))));
    p.known_hosts = out.new_host_keys.clone();
    let again = run(p, Answers::none(), exit_script(), false);
    assert_logged_in(&again);
    assert!(prompts(&again).is_empty(), "{:?}", again.log);
    assert!(again.new_host_keys.is_empty());
}

#[test]
fn unknown_host_key_rejected_closes() {
    let Some(s) = server("unknown_host_key_rejected_closes") else {
        return;
    };
    for answer in [HostKeyAnswer::Reject, HostKeyAnswer::Drop] {
        let mut answers = Answers::none();
        answers.host_key = answer;
        let out = run(
            params(&s, AuthPlan::Password(Some(secret(&s.password)))),
            answers,
            vec![],
            false,
        );
        assert_eq!(out.closed, CloseReason::HostKeyRejected);
        assert!(out.new_host_keys.is_empty());
        assert!(!out.log.iter().any(|l| l == "status:Authenticating"));
    }
}

#[test]
fn time_on_the_host_key_prompt_does_not_count_toward_the_connect_timeout() {
    let Some(s) = server("time_on_the_host_key_prompt_does_not_count_toward_the_connect_timeout")
    else {
        return;
    };
    let mut answers = Answers::none();
    answers.host_key = HostKeyAnswer::TrustAfter(Duration::from_millis(2500));
    let mut p = params(&s, AuthPlan::Password(Some(secret(&s.password))));
    p.timeouts.connect = Duration::from_secs(1);
    let out = run(p, answers, exit_script(), false);
    assert_logged_in(&out);
    assert_eq!(out.new_host_keys.len(), 1);
}

#[test]
fn changed_host_key_is_blocked() {
    let Some(s) = server("changed_host_key_is_blocked") else {
        return;
    };
    let fake = "AAAAC3NzaC1lZDI1NTE5AAAAID582+kBRb057qTloEGNI0W4Uy/RR6xHbXRM/TXdAamb";
    let mut p = params(&s, AuthPlan::Password(Some(secret(&s.password))));
    p.known_hosts = vec![KnownHost {
        host: s.host.to_uppercase(),
        port: s.port,
        key_type: "ssh-ed25519".into(),
        public_key: fake.into(),
        added_unix_ms: 1,
    }];
    let out = run(p, Answers::none(), vec![], false);
    assert_eq!(out.closed, CloseReason::HostKeyChanged);
    assert_eq!(out.changed.len(), 1);
    assert_eq!(out.changed[0].0, fingerprint_sha256(fake).unwrap());
    assert_ne!(out.changed[0].0, out.changed[0].1);
    assert!(prompts(&out).is_empty());
    assert!(!out.log.iter().any(|l| l == "status:Authenticating"));
}

#[test]
fn term_is_xterm_256color() {
    let Some(s) = server("term_is_xterm_256color") else {
        return;
    };
    let out = run(
        params(&s, AuthPlan::Key(KeySource::File(s.key.clone()))),
        Answers::none(),
        vec![send("echo \"T=$TERM.\"; exit\n")],
        true,
    );
    assert_logged_in(&out);
    assert!(
        out.sink.text().contains("T=xterm-256color."),
        "{}",
        out.sink.text()
    );
}

#[test]
fn stty_size_follows_the_pty_and_resize() {
    let Some(s) = server("stty_size_follows_the_pty_and_resize") else {
        return;
    };
    let out = run(
        params(&s, AuthPlan::Key(KeySource::File(s.key.clone()))),
        Answers::none(),
        vec![
            send("echo \"S1=$(stty size).\"\n"),
            Step::WaitFor("S1=24 80.".into()),
            Step::Resize(PtySize {
                cols: 132,
                rows: 43,
                width_px: 1056,
                height_px: 688,
            }),
            send("echo \"S2=$(stty size).\"; exit\n"),
        ],
        true,
    );
    assert_logged_in(&out);
    let text = out.sink.text();
    assert!(text.contains("S1=24 80."), "{text}");
    assert!(text.contains("S2=43 132."), "{text}");
}

#[test]
fn exit_status_is_reported() {
    let Some(s) = server("exit_status_is_reported") else {
        return;
    };
    let out = run(
        params(&s, AuthPlan::Key(KeySource::File(s.key.clone()))),
        Answers::none(),
        vec![send("exit 7\n")],
        false,
    );
    assert_logged_in(&out);
    assert_eq!(out.exit_status, Some(7));
    let exit_pos = out.log.iter().position(|l| l == "exit:7").unwrap();
    assert_eq!(exit_pos + 1, out.log.len() - 1, "{:?}", out.log);
}

#[test]
fn close_by_user() {
    let Some(s) = server("close_by_user") else {
        return;
    };
    let out = run(
        params(&s, AuthPlan::Key(KeySource::File(s.key.clone()))),
        Answers::none(),
        vec![
            send("echo \"READY=$((40+2)).\"\n"),
            Step::WaitFor("READY=42.".into()),
            Step::Close,
        ],
        true,
    );
    assert_eq!(out.closed, CloseReason::ByUser);
    assert!(out.handle.is_closed());
    // Commands after the close are ignored.
    out.handle.send(b"ls\n".to_vec());
}

#[test]
fn close_while_connecting() {
    // Needs no server: closing right away ends the session with ByUser.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let p = ConnectParams {
        label: "test".into(),
        host: "192.0.2.1".into(),
        port: 22,
        user: "nobody".into(),
        auth: AuthPlan::Auto,
        term: "xterm-256color".into(),
        pty: PTY,
        known_hosts: vec![],
        timeouts: Timeouts::default(),
        allow_legacy: false,
        compression: false,
        on_login: shellf_ssh::LoginActions::default(),
        jumps: Vec::new(),
        proxy: None,
    };
    let (handle, mut rx) = start(rt.handle(), p, Arc::new(Sink::default()));
    handle.close();
    let events = rt.block_on(async {
        let mut all = Vec::new();
        while let Some(e) = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .unwrap()
        {
            all.push(format!("{e:?}"));
        }
        all
    });
    assert_eq!(
        events.first().map(String::as_str),
        Some("Status(Connecting)")
    );
    assert_eq!(events.last().map(String::as_str), Some("Closed(ByUser)"));
    assert!(handle.is_closed());
}

#[test]
fn connect_timeout_against_a_non_routable_address() {
    // Needs no server. 10.255.255.1 is private and normally unrouted: the SYN goes nowhere.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let p = ConnectParams {
        label: "test".into(),
        host: "10.255.255.1".into(),
        port: 22,
        user: "nobody".into(),
        auth: AuthPlan::Auto,
        term: "xterm-256color".into(),
        pty: PTY,
        known_hosts: vec![],
        timeouts: Timeouts {
            connect: Duration::from_millis(500),
            keepalive: None,
        },
        allow_legacy: false,
        compression: false,
        on_login: shellf_ssh::LoginActions::default(),
        jumps: Vec::new(),
        proxy: None,
    };
    let started = Instant::now();
    let (_handle, mut rx) = start(rt.handle(), p, Arc::new(Sink::default()));
    let last = rt.block_on(async {
        let mut last = None;
        while let Some(e) = rx.recv().await {
            last = Some(e);
        }
        last
    });
    let elapsed = started.elapsed();
    match last {
        Some(Event::Closed(CloseReason::Timeout)) => {
            assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
        }
        // Some networks answer at once that the address is unreachable; that is fine too.
        Some(Event::Closed(CloseReason::Network(msg))) => {
            println!("note: the network refused 10.255.255.1 at once ({msg})");
            assert!(!msg.contains("10.255"), "{msg}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn connect_timeout_covers_the_key_exchange() {
    // Needs no server: a local listener accepts the TCP connection but never speaks SSH.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let silent = std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        std::thread::sleep(Duration::from_secs(3));
        drop(conn);
    });
    let rt = tokio::runtime::Runtime::new().unwrap();
    let p = ConnectParams {
        label: "test".into(),
        host: "127.0.0.1".into(),
        port,
        user: "nobody".into(),
        auth: AuthPlan::Auto,
        term: "xterm-256color".into(),
        pty: PTY,
        known_hosts: vec![],
        timeouts: Timeouts {
            connect: Duration::from_millis(500),
            keepalive: None,
        },
        allow_legacy: false,
        compression: false,
        on_login: shellf_ssh::LoginActions::default(),
        jumps: Vec::new(),
        proxy: None,
    };
    let started = Instant::now();
    let (handle, mut rx) = start(rt.handle(), p, Arc::new(Sink::default()));
    let events = rt.block_on(async {
        let mut all = Vec::new();
        while let Some(e) = rx.recv().await {
            all.push(format!("{e:?}"));
        }
        all
    });
    let elapsed = started.elapsed();
    assert_eq!(events, ["Status(Connecting)", "Closed(Timeout)"]);
    assert!(
        elapsed >= Duration::from_millis(450) && elapsed < Duration::from_secs(3),
        "{elapsed:?}"
    );
    assert!(handle.is_closed());
    silent.join().unwrap();
}

#[test]
fn throughput_100_mb() {
    let Some(s) = server("throughput_100_mb") else {
        return;
    };
    const SIZE: u64 = 100_000_000;
    let out = run(
        params(&s, AuthPlan::Key(KeySource::File(s.key.clone()))),
        Answers::none(),
        vec![send(
            "stty -echo; head -c 100000000 /dev/zero | tr '\\0' a; exit\n",
        )],
        false,
    );
    assert_logged_in(&out);
    let bytes = out.sink.bytes.load(Ordering::Relaxed);
    assert!(bytes >= SIZE, "only {bytes} bytes");
    let secs = out.connected_for.unwrap().as_secs_f64();
    println!(
        "THROUGHPUT: {:.1} MB in {secs:.2} s = {:.1} MB/s",
        bytes as f64 / 1e6,
        bytes as f64 / 1e6 / secs
    );
    assert!(secs < 60.0, "{secs} s");
}

// Connection compression and the "On login" actions (spec F2).

#[test]
fn compression_on_and_off_both_work() {
    let Some(s) = server("compression_on_and_off_both_work") else {
        return;
    };
    for compression in [true, false] {
        let mut p = params(&s, AuthPlan::Key(KeySource::File(s.key.clone())));
        p.compression = compression;
        let out = run(
            p,
            Answers::none(),
            vec![
                send("stty -echo; head -c 2000000 /dev/zero | tr '\\0' a; echo; echo Z_$((6*7))\n"),
                Step::WaitFor("Z_42".into()),
                send("exit\n"),
            ],
            true,
        );
        assert_logged_in(&out);
        let text = out.sink.text();
        let a_count = text.bytes().filter(|b| *b == b'a').count();
        assert!(a_count >= 2_000_000, "compression={compression}: {a_count}");
    }
}

#[test]
fn environment_variables_reach_the_shell() {
    let Some(s) = server("environment_variables_reach_the_shell") else {
        return;
    };
    let mut p = params(&s, AuthPlan::Key(KeySource::File(s.key.clone())));
    p.on_login.env = vec![
        ("SHELLF_GREETING".into(), "hello world".into()),
        // Not in the server's AcceptEnv: ignored by the server, not an error.
        ("OTHER_VAR".into(), "x".into()),
        // Invalid: never sent.
        ("BAD-NAME".into(), "x".into()),
        ("SHELLF_NUL".into(), "a\0b".into()),
    ];
    let out = run(
        p,
        Answers::none(),
        vec![
            send("echo \"[$SHELLF_GREETING|${OTHER_VAR-unset}|${SHELLF_NUL-unset}]\"\n"),
            Step::WaitFor("]\r\n".into()),
            send("exit\n"),
        ],
        true,
    );
    assert_logged_in(&out);
    let text = out.sink.text();
    assert!(text.contains("[hello world|unset|unset]"), "{text}");
}

#[test]
fn login_command_runs_and_its_exit_status_closes_the_session() {
    let Some(s) = server("login_command_runs_and_its_exit_status_closes_the_session") else {
        return;
    };
    let mut p = params(&s, AuthPlan::Key(KeySource::File(s.key.clone())));
    p.on_login.env = vec![("SHELLF_WHO".into(), "cmd".into())];
    p.on_login.command = Some("echo \"RAN_$SHELLF_WHO $(tty)\"; exit 3".into());
    let out = run(p, Answers::none(), Vec::new(), true);
    assert_eq!(
        out.closed,
        CloseReason::CommandExited(Some(3)),
        "{:?}",
        out.log
    );
    assert_eq!(
        out.closed.to_string(),
        "The login command ended with exit status 3."
    );
    assert_eq!(out.exit_status, Some(3));
    let text = out.sink.text();
    // The command ran with the variable and a PTY.
    assert!(text.contains("RAN_cmd /dev/pts/"), "{text}");
}

#[test]
fn login_command_with_stay_open_continues_in_a_shell() {
    let Some(s) = server("login_command_with_stay_open_continues_in_a_shell") else {
        return;
    };
    let mut p = params(&s, AuthPlan::Key(KeySource::File(s.key.clone())));
    p.on_login.command = Some("echo CMD_$((1+1)); exit 5".into());
    p.on_login.stay_open = true;
    let out = run(
        p,
        Answers::none(),
        vec![
            Step::WaitFor("CMD_2".into()),
            Step::WaitConnected(2),
            send("echo SHELL_$((40+2))\n"),
            Step::WaitFor("SHELL_42".into()),
            send("exit 4\n"),
        ],
        true,
    );
    assert_eq!(out.closed, CloseReason::Exited, "{:?}", out.log);
    let exits: Vec<&str> = out
        .log
        .iter()
        .filter(|l| l.starts_with("exit:"))
        .map(String::as_str)
        .collect();
    assert_eq!(exits, ["exit:5", "exit:4"], "{:?}", out.log);
}

// Agent and auto: run in a child process with their own environment.

fn run_child(test: &str, envs: &[(&str, &Path)], remove: &[&str]) {
    let exe = std::env::current_exe().unwrap();
    let mut cmd = Command::new(exe);
    cmd.args([
        test,
        "--exact",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ]);
    cmd.env("SHELLF_TEST_CHILD", "1");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    for k in remove {
        cmd.env_remove(k);
    }
    let out = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "child {test} failed:\n{stdout}\n{stderr}"
    );
    assert!(
        !stdout.contains("SKIPPED"),
        "child {test} skipped:\n{stdout}"
    );
}

/// A running `ssh-agent` holding the test keys; stopped on drop.
struct Agent {
    child: std::process::Child,
    socket: PathBuf,
    _dir: tempfile::TempDir,
}

impl Agent {
    fn start(keys: &[&Path]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("agent.sock");
        let child = Command::new("ssh-agent")
            .arg("-D")
            .arg("-a")
            .arg(&socket)
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("ssh-agent is installed");
        for _ in 0..100 {
            if socket.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        for key in keys {
            let status = Command::new("ssh-add")
                .arg(key)
                .env("SSH_AUTH_SOCK", &socket)
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "ssh-add failed");
        }
        Self {
            child,
            socket,
            _dir: dir,
        }
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn is_child() -> bool {
    var("SHELLF_TEST_CHILD").as_deref() == Some("1")
}

#[test]
fn agent_logs_in() {
    let Some(s) = server("agent_logs_in") else {
        return;
    };
    // The RSA key first, so the agent's RSA signature (SHA-2) is tried as well.
    let mut keys: Vec<&Path> = Vec::new();
    if let Some(rsa) = &s.key_rsa {
        keys.push(rsa);
    }
    keys.push(&s.key);
    let agent = Agent::start(&keys);
    let home = tempfile::tempdir().unwrap();
    run_child(
        "agent_logs_in_child",
        &[("SSH_AUTH_SOCK", &agent.socket), ("HOME", home.path())],
        &[],
    );
    // An agent with only the RSA key must log in too (rsa-sha2-512 through the agent).
    if let Some(rsa) = &s.key_rsa {
        let agent = Agent::start(&[rsa]);
        run_child(
            "agent_logs_in_child",
            &[("SSH_AUTH_SOCK", &agent.socket), ("HOME", home.path())],
            &[],
        );
    }
}

#[test]
#[ignore = "run by agent_logs_in in its own process"]
fn agent_logs_in_child() {
    assert!(is_child());
    let Some(s) = server("agent_logs_in_child") else {
        return;
    };
    let out = run(
        params(&s, AuthPlan::Agent),
        Answers::none(),
        exit_script(),
        false,
    );
    assert_logged_in(&out);
    assert_eq!(prompts(&out), ["prompt:host-key ssh-ed25519"]);
}

#[test]
fn agent_without_agent_fails_plainly() {
    if server("agent_without_agent_fails_plainly").is_none() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    run_child(
        "agent_without_agent_fails_plainly_child",
        &[("HOME", home.path())],
        &["SSH_AUTH_SOCK"],
    );
}

#[test]
#[ignore = "run by agent_without_agent_fails_plainly in its own process"]
fn agent_without_agent_fails_plainly_child() {
    assert!(is_child());
    let Some(s) = server("agent_without_agent_fails_plainly_child") else {
        return;
    };
    let out = run(params(&s, AuthPlan::Agent), Answers::none(), vec![], false);
    match &out.closed {
        CloseReason::AuthFailed(msg) => assert_eq!(msg, "no SSH agent is running."),
        other => panic!("{other:?}"),
    }
}

#[test]
fn auto_uses_the_default_key_file() {
    let Some(s) = server("auto_uses_the_default_key_file") else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let ssh = home.path().join(".ssh");
    std::fs::create_dir(&ssh).unwrap();
    // id_ed25519 is the encrypted key (passphrase prompt); id_rsa is never reached.
    std::fs::copy(&s.key_encrypted, ssh.join("id_ed25519")).unwrap();
    std::fs::copy(&s.key, ssh.join("id_ecdsa")).unwrap();
    run_child(
        "auto_uses_the_default_key_file_child",
        &[("HOME", home.path())],
        &["SSH_AUTH_SOCK"],
    );
}

#[test]
#[ignore = "run by auto_uses_the_default_key_file in its own process"]
fn auto_uses_the_default_key_file_child() {
    assert!(is_child());
    let Some(s) = server("auto_uses_the_default_key_file_child") else {
        return;
    };
    // Cancel the passphrase of id_ed25519: Auto moves on to id_ecdsa.
    let mut answers = Answers::none();
    answers.passphrases.push_back(None);
    let out = run(params(&s, AuthPlan::Auto), answers, exit_script(), false);
    assert_logged_in(&out);
    assert_eq!(
        prompts(&out),
        [
            "prompt:host-key ssh-ed25519",
            "prompt:passphrase retry=false"
        ]
    );
}

#[test]
fn auto_falls_back_to_keyboard_interactive() {
    if server("auto_falls_back_to_keyboard_interactive").is_none() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    run_child(
        "auto_falls_back_to_keyboard_interactive_child",
        &[("HOME", home.path())],
        &["SSH_AUTH_SOCK"],
    );
}

#[test]
#[ignore = "run by auto_falls_back_to_keyboard_interactive in its own process"]
fn auto_falls_back_to_keyboard_interactive_child() {
    assert!(is_child());
    let Some(s) = server("auto_falls_back_to_keyboard_interactive_child") else {
        return;
    };
    let mut answers = Answers::none();
    answers.kbd.push_back(Some(s.password.clone()));
    let out = run(params(&s, AuthPlan::Auto), answers, exit_script(), false);
    assert_logged_in(&out);
    assert_eq!(
        prompts(&out),
        ["prompt:host-key ssh-ed25519", "prompt:kbd 1"]
    );
}

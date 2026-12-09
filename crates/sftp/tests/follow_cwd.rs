//! "Follow terminal folder" end to end (decision 196), against the real OpenSSH test server
//! (`scripts/ssh-test-server.sh`, `SHELLF_TEST_SSH_*`; skipped without it unless
//! `SHELLF_TEST_SSH_REQUIRED=1`).
//!
//! It does what the app does: opens a session with a login shell on a terminal, types
//! commands into it as a user would (bytes ending in `\r`), and asks the server for the
//! terminal's folder with `probe_cwd` on the same connection after each one.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use shellf_sftp::follow::probe_cwd;
use shellf_ssh::{
    AuthPlan, ConnectParams, Event, KeySource, OutputSink, Prompt, PtySize, SessionHandle, Status,
    Timeouts, start,
};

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

fn params(s: &Server) -> ConnectParams {
    ConnectParams {
        label: "test".into(),
        host: s.host.clone(),
        port: s.port,
        user: s.user.clone(),
        auth: AuthPlan::Key(KeySource::File(s.key.clone())),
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

/// Opens a session and waits until its login shell runs.
async fn shell(s: &Server) -> SessionHandle {
    let (handle, mut rx) = start(
        &tokio::runtime::Handle::current(),
        params(s),
        Arc::new(Null),
    );
    let wait = async {
        while let Some(event) = rx.recv().await {
            match event {
                Event::Prompt(Prompt::UnknownHostKey { reply, .. }) => {
                    let _ = reply.send(true);
                }
                Event::Status(Status::Connected) => break,
                Event::Closed(reason) => panic!("closed early: {reason}"),
                _ => {}
            }
        }
        // Keep answering in the background.
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .expect("connected in time");
    handle
}

/// Types `line` and Enter, like the terminal view does, then waits until the probe reports
/// `want` (the shell needs a moment to run it), or fails with what it saw last.
async fn type_and_expect(handle: &SessionHandle, line: &str, want: &str) {
    handle.send(format!("{line}\r").into_bytes());
    let mut last = None;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        last = probe_cwd(handle).await;
        if last.as_deref() == Some(want) {
            return;
        }
    }
    panic!("after typing {line:?} the probe said {last:?}, not {want:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_probe_follows_every_cd_typed_into_the_shell() {
    let Some(s) = server("the_probe_follows_every_cd_typed_into_the_shell") else {
        return;
    };
    let handle = shell(&s).await;

    // Right after login: the home folder.
    let mut home = None;
    for _ in 0..40 {
        home = probe_cwd(&handle).await;
        if home.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    let home = home.expect("the probe answers right after login");
    assert!(home.starts_with('/'), "{home}");

    let base = format!("/tmp/shellf-follow-{}", std::process::id());
    let spaced = format!("{base}/a folder with spaces");
    type_and_expect(&handle, &format!("mkdir -p '{spaced}' {base}/b/c"), &home).await;

    // Plain cd, absolute and relative, cd - and cd ~.
    type_and_expect(&handle, "cd /tmp", "/tmp").await;
    type_and_expect(&handle, &format!("cd {base}/b"), &format!("{base}/b")).await;
    type_and_expect(&handle, "cd c", &format!("{base}/b/c")).await;
    type_and_expect(&handle, "cd ..", &format!("{base}/b")).await;
    type_and_expect(&handle, "cd -", &format!("{base}/b/c")).await;
    type_and_expect(&handle, &format!("cd '{spaced}'"), &spaced).await;
    type_and_expect(&handle, "cd ~", &home).await;
    type_and_expect(
        &handle,
        &format!("pushd {base}/b >/dev/null"),
        &format!("{base}/b"),
    )
    .await;
    type_and_expect(&handle, "popd >/dev/null", &home).await;

    // Several commands on one line.
    type_and_expect(&handle, &format!("cd /; cd {base}"), &base).await;

    // A nested shell: its own cd counts, and exiting it goes back.
    type_and_expect(&handle, "bash", &base).await;
    type_and_expect(&handle, "cd /usr", "/usr").await;
    type_and_expect(&handle, "sh -c 'cd /etc && exec sh'", "/etc").await;
    type_and_expect(&handle, "exit", "/usr").await;
    type_and_expect(&handle, "exit", &base).await;

    // While a program runs in front, its folder (the one it was started in).
    handle.send(format!("cd {base}/b && sleep 3\r").into_bytes());
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        probe_cwd(&handle).await.as_deref(),
        Some(format!("{base}/b").as_str())
    );
    tokio::time::sleep(Duration::from_secs(3)).await;

    type_and_expect(&handle, &format!("cd ~ && rm -rf {base}"), &home).await;
    handle.close();
}

#[tokio::test(flavor = "multi_thread")]
async fn two_connections_each_see_only_their_own_shell() {
    let Some(s) = server("two_connections_each_see_only_their_own_shell") else {
        return;
    };
    let a = shell(&s).await;
    let b = shell(&s).await;
    type_and_expect(&a, "cd /usr", "/usr").await;
    type_and_expect(&b, "cd /etc", "/etc").await;
    // Neither moved the other.
    assert_eq!(probe_cwd(&a).await.as_deref(), Some("/usr"));
    assert_eq!(probe_cwd(&b).await.as_deref(), Some("/etc"));
    a.close();
    b.close();
}

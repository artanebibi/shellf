//! The file panel's SFTP logic against a real OpenSSH server (decision 043): the same
//! `SHELLF_TEST_SSH_*` variables as the `shellf-ssh` tests; without them the tests skip,
//! unless `SHELLF_TEST_SSH_REQUIRED=1`. `SHELLF_TEST_BIG_MB` sets the size of the big
//! upload (default 256; the M4 acceptance run uses 1024).

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use shellf_sftp::{EntryKind, Remote, TransferQueue, TransferState, path};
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

/// Keeps the terminal output, with the time each chunk arrived.
#[derive(Default)]
struct Sink {
    text: Mutex<Vec<u8>>,
}

impl OutputSink for Sink {
    fn output(&self, data: &[u8]) {
        if let Ok(mut t) = self.text.lock() {
            t.extend_from_slice(data);
        }
    }
}

impl Sink {
    fn contains(&self, needle: &str) -> bool {
        self.text
            .lock()
            .map(|t| String::from_utf8_lossy(&t).contains(needle))
            .unwrap_or(false)
    }
}

async fn connect(s: &Server) -> (SessionHandle, Arc<Sink>) {
    let params = ConnectParams {
        label: "sftp-test".into(),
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
    };
    let sink = Arc::new(Sink::default());
    let (handle, mut rx) = start(&tokio::runtime::Handle::current(), params, sink.clone());
    let (connected_tx, connected) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let mut connected_tx = Some(connected_tx);
        while let Some(event) = rx.recv().await {
            match event {
                Event::Prompt(Prompt::UnknownHostKey { reply, .. }) => {
                    let _ = reply.send(true);
                }
                Event::Status(Status::Connected) => {
                    if let Some(tx) = connected_tx.take() {
                        let _ = tx.send(());
                    }
                }
                _ => {}
            }
        }
    });
    tokio::time::timeout(Duration::from_secs(30), connected)
        .await
        .expect("connected in time")
        .expect("connected");
    (handle, sink)
}

fn big_file(dir: &std::path::Path, mb: usize) -> PathBuf {
    let path = dir.join("big.bin");
    let mut file = std::fs::File::create(&path).expect("create");
    let mut block = vec![0u8; 1024 * 1024];
    for i in 0..mb {
        for (j, b) in block.iter_mut().enumerate() {
            *b = ((i * 31 + j * 7) % 251) as u8;
        }
        file.write_all(&block).expect("write");
    }
    path
}

async fn wait_done(queue: &TransferQueue, id: u64, limit: Duration) -> TransferState {
    let started = Instant::now();
    loop {
        let state = queue
            .snapshot()
            .into_iter()
            .find(|t| t.id == id)
            .expect("job listed")
            .state;
        if state.is_finished() {
            return state;
        }
        assert!(started.elapsed() < limit, "transfer did not finish in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn list_upload_download_rename_chmod_delete() {
    let Some(s) = server("list_upload_download_rename_chmod_delete") else {
        return;
    };
    let (handle, _sink) = connect(&s).await;
    let remote = Remote::open(&handle, "sftp-test").await.expect("sftp");
    let home = remote.home().await.expect("home");
    assert!(home.starts_with('/'), "{home}");
    let dir = path::join(&home, &format!("shellf-sftp-test-{}", std::process::id()));
    remote.mkdir(&dir).await.expect("mkdir");
    let listed = remote.list(&home).await.expect("list home");
    let entry = listed
        .iter()
        .find(|e| dir.ends_with(&e.name))
        .expect("new folder listed");
    assert_eq!(entry.kind, EntryKind::Dir);
    let empty = path::join(&dir, "empty.txt");
    remote.create_file(&empty).await.expect("create file");
    assert!(
        remote.create_file(&empty).await.is_err(),
        "never overwrites"
    );
    assert_eq!(remote.size(&empty).await.expect("size"), 0);
    remote
        .remove(&empty, EntryKind::File)
        .await
        .expect("remove empty file");

    let local = tempfile::tempdir().expect("tempdir");
    let source = big_file(local.path(), 32);
    let queue = TransferQueue::new(&tokio::runtime::Handle::current());
    let up = queue.upload(&remote, source.clone(), &dir);
    assert_eq!(
        wait_done(&queue, up, Duration::from_secs(120)).await,
        TransferState::Done
    );
    let uploaded = path::join(&dir, "big.bin");
    assert_eq!(remote.size(&uploaded).await.expect("size"), 32 << 20);

    let renamed = path::join(&dir, "renamed.bin");
    remote.rename(&uploaded, &renamed).await.expect("rename");
    remote.chmod(&renamed, 0o600).await.expect("chmod");
    let entries = remote.list(&dir).await.expect("list");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "renamed.bin");
    assert_eq!(entries[0].mode.map(|m| m & 0o777), Some(0o600));

    let target = local.path().join("back.bin");
    let down = queue.download(&remote, &renamed, target.clone());
    assert_eq!(
        wait_done(&queue, down, Duration::from_secs(120)).await,
        TransferState::Done
    );
    assert!(
        std::fs::read(&source).expect("read") == std::fs::read(&target).expect("read back"),
        "downloaded bytes differ"
    );
    let info = queue.snapshot();
    assert!(
        info.iter()
            .all(|t| t.done == 32 << 20 && t.total == 32 << 20)
    );

    // A missing file gives a plain error without the path.
    let missing = remote.list(&path::join(&dir, "nope")).await.unwrap_err();
    assert!(!missing.0.contains("nope"), "{missing}");

    remote.remove(&renamed, EntryKind::File).await.expect("rm");
    remote.remove(&dir, EntryKind::Dir).await.expect("rmdir");
    assert!(remote.list(&dir).await.is_err());
    remote.close().await;
    handle.close();
}

/// M4 "Done when": a big upload runs while the terminal stays responsive. Each typed line
/// must come back from the shell quickly while the upload runs, and cancelling deletes the
/// partial file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_stays_responsive_during_a_big_upload_and_cancel_cleans_up() {
    let Some(s) = server("terminal_stays_responsive_during_a_big_upload_and_cancel_cleans_up")
    else {
        return;
    };
    let mb: usize = var("SHELLF_TEST_BIG_MB")
        .and_then(|v| v.parse().ok())
        .unwrap_or(256);
    let (handle, sink) = connect(&s).await;
    let remote = Remote::open(&handle, "sftp-test").await.expect("sftp");
    let home = remote.home().await.expect("home");
    let dir = path::join(&home, &format!("shellf-big-test-{}", std::process::id()));
    remote.mkdir(&dir).await.expect("mkdir");
    let local = tempfile::tempdir().expect("tempdir");
    let source = big_file(local.path(), mb);
    let queue = TransferQueue::new(&tokio::runtime::Handle::current());
    let up = queue.upload(&remote, source, &dir);

    // Type while the upload runs: every echo must come back within the limit.
    let mut worst = Duration::ZERO;
    let mut typed = 0;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(120) {
        let running = queue.snapshot()[0].clone();
        if running.state.is_finished() {
            break;
        }
        if running.done == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            continue;
        }
        typed += 1;
        let marker = format!("mark{typed}x");
        let sent = Instant::now();
        handle.send(format!("echo {marker}\r").into_bytes());
        while !sink.contains(&format!("{marker}\r\n")) {
            assert!(
                sent.elapsed() < Duration::from_secs(2),
                "the shell did not answer within 2 s during the upload"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        worst = worst.max(sent.elapsed());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let total = wait_done(&queue, up, Duration::from_secs(600)).await;
    assert_eq!(total, TransferState::Done);
    println!(
        "uploaded {mb} MB in {:.1} s; {typed} echoes, slowest {} ms",
        started.elapsed().as_secs_f64(),
        worst.as_millis()
    );
    assert!(typed >= 1, "the upload finished before anything was typed");
    assert!(worst < Duration::from_millis(500), "slowest echo {worst:?}");

    // A second upload, cancelled while it runs: the partial file is deleted.
    let uploaded = path::join(&dir, "big.bin");
    remote
        .remove(&uploaded, EntryKind::File)
        .await
        .expect("rm first");
    let up = queue.upload(&remote, local.path().join("big.bin"), &dir);
    while queue.snapshot().last().expect("job").done == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    queue.cancel(up);
    assert_eq!(
        wait_done(&queue, up, Duration::from_secs(30)).await,
        TransferState::Cancelled
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(remote.list(&dir).await.expect("list").is_empty());
    remote.remove(&dir, EntryKind::Dir).await.expect("rmdir");
    handle.close();
}

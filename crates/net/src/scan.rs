//! Port check ([`port_check`]) and name lookup ([`lookup`]).

use std::fmt;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc as fmpsc;
use tokio::net::TcpStream;

use crate::resolve::resolve;

/// At most this many connects of one port check run at the same time.
pub const MAX_PARALLEL: usize = 64;

/// The shortest time a port check gives the name lookup.
const MIN_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

/// What a port check reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanEvent {
    /// One port tested; `time` is how long the connect took when it was open.
    Port {
        port: u16,
        open: bool,
        time: Option<Duration>,
    },
    /// Plain words, never a host name or address (the check ends with Done next).
    Error(String),
    /// The check finished. Always the last event.
    Done,
}

/// A running port check. Dropping it cancels the check.
pub struct ScanHandle {
    task: tokio::task::JoinHandle<()>,
}

impl ScanHandle {
    /// True once the check has finished or was cancelled.
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }
}

impl Drop for ScanHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl fmt::Debug for ScanHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScanHandle")
            .field("finished", &self.task.is_finished())
            .finish()
    }
}

/// Resolves host once, then TCP-connects to every port, at most 64 at a time, each with
/// `timeout`. Results stream in any order; Done last. Dropping the returned handle cancels.
pub fn port_check(
    rt: &tokio::runtime::Handle,
    host: String,
    ports: Vec<u16>,
    timeout: Duration,
) -> (ScanHandle, fmpsc::UnboundedReceiver<ScanEvent>) {
    let (tx, rx) = fmpsc::unbounded();
    let task = rt.spawn(async move {
        log::debug!("net: port check of {} ports starting", ports.len());
        let emit = |e| {
            let _ = tx.unbounded_send(e);
        };
        let lookup_timeout = timeout.max(MIN_LOOKUP_TIMEOUT);
        let ip = match tokio::time::timeout(lookup_timeout, resolve(&host, 0)).await {
            Ok(Ok(addrs)) => addrs[0].ip(),
            Ok(Err(w)) => {
                emit(ScanEvent::Error(w));
                emit(ScanEvent::Done);
                return;
            }
            Err(_) => {
                emit(ScanEvent::Error("name lookup timed out".into()));
                emit(ScanEvent::Done);
                return;
            }
        };
        let mut results = futures::stream::iter(ports)
            .map(|port| async move {
                let start = Instant::now();
                let open = matches!(
                    tokio::time::timeout(timeout, TcpStream::connect((ip, port))).await,
                    Ok(Ok(_))
                );
                ScanEvent::Port {
                    port,
                    open,
                    time: open.then(|| start.elapsed()),
                }
            })
            .buffer_unordered(MAX_PARALLEL);
        while let Some(event) = results.next().await {
            emit(event);
        }
        log::debug!("net: port check done");
        emit(ScanEvent::Done);
    });
    (ScanHandle { task }, rx)
}

/// DNS lookup through the system resolver (tokio::net::lookup_host). Unique addresses in
/// resolver order. Err is plain words.
pub async fn lookup(host: String) -> Result<Vec<IpAddr>, String> {
    let addrs = resolve(&host, 0).await?;
    let mut out: Vec<IpAddr> = Vec::with_capacity(addrs.len());
    for a in addrs {
        if !out.contains(&a.ip()) {
            out.push(a.ip());
        }
    }
    Ok(out)
}

//! The transfer queue (spec F6): uploads and downloads run one after another on the tokio
//! runtime. Progress lives in atomics that the UI reads a few times a second, so a fast
//! transfer never floods the UI thread with events (coalescing by sampling) and never
//! waits on it.

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::remote::{Remote, SftpError, plain};

/// Identifies one transfer.
pub type JobId = u64;

/// The size of one read or write.
const CHUNK: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferState {
    Queued,
    Running,
    Done,
    /// One plain sentence.
    Failed(String),
    Cancelled,
}

impl TransferState {
    pub fn is_finished(&self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

/// What the UI shows for one transfer. `Debug` hides the file name.
#[derive(Clone, PartialEq, Eq)]
pub struct TransferInfo {
    pub id: JobId,
    pub direction: Direction,
    /// The file name (machine data: shown on screen only, never logged).
    pub name: String,
    /// The remote folder of the file, to refresh the listing when it is done.
    pub remote_dir: String,
    pub total: u64,
    pub done: u64,
    pub state: TransferState,
    /// Average speed since it started.
    pub bytes_per_sec: u64,
}

impl fmt::Debug for TransferInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransferInfo")
            .field("id", &self.id)
            .field("direction", &self.direction)
            .field("total", &self.total)
            .field("done", &self.done)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

enum Work {
    Upload { local: PathBuf, remote_path: String },
    Download { remote_path: String, local: PathBuf },
}

struct Job {
    id: JobId,
    direction: Direction,
    name: String,
    remote_dir: String,
    remote: Remote,
    total: AtomicU64,
    done: AtomicU64,
    cancel: AtomicBool,
    state: Mutex<TransferState>,
    timing: Mutex<(Option<Instant>, Option<Duration>)>,
    work: Mutex<Option<Work>>,
}

impl Job {
    fn set_state(&self, state: TransferState) {
        if let Ok(mut s) = self.state.lock() {
            *s = state;
        }
    }

    fn info(&self) -> TransferInfo {
        let done = self.done.load(Ordering::Relaxed);
        let elapsed = self
            .timing
            .lock()
            .ok()
            .and_then(|t| t.1.or_else(|| t.0.map(|s| s.elapsed())))
            .unwrap_or_default();
        let bytes_per_sec = if elapsed.as_millis() > 0 {
            u64::try_from(u128::from(done) * 1000 / elapsed.as_millis()).unwrap_or(u64::MAX)
        } else {
            0
        };
        TransferInfo {
            id: self.id,
            direction: self.direction,
            name: self.name.clone(),
            remote_dir: self.remote_dir.clone(),
            total: self.total.load(Ordering::Relaxed),
            done,
            state: self
                .state
                .lock()
                .map(|s| s.clone())
                .unwrap_or(TransferState::Failed(String::new())),
            bytes_per_sec,
        }
    }
}

/// Uploads and downloads, one at a time, in the order they were added.
pub struct TransferQueue {
    jobs: Arc<Mutex<Vec<Arc<Job>>>>,
    tx: mpsc::UnboundedSender<Arc<Job>>,
    next: AtomicU64,
}

impl fmt::Debug for TransferQueue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.jobs.lock().map(|j| j.len()).unwrap_or(0);
        write!(f, "TransferQueue({count} jobs)")
    }
}

impl TransferQueue {
    /// Starts the queue's worker on `runtime`. It stops when the queue is dropped.
    pub fn new(runtime: &tokio::runtime::Handle) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Arc<Job>>();
        runtime.spawn(async move {
            while let Some(job) = rx.recv().await {
                run(&job).await;
            }
        });
        Self {
            jobs: Arc::default(),
            tx,
            next: AtomicU64::new(1),
        }
    }

    fn add(
        &self,
        remote: &Remote,
        direction: Direction,
        name: String,
        dir: String,
        work: Work,
    ) -> JobId {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let job = Arc::new(Job {
            id,
            direction,
            name,
            remote_dir: dir,
            remote: remote.clone(),
            total: AtomicU64::new(0),
            done: AtomicU64::new(0),
            cancel: AtomicBool::new(false),
            state: Mutex::new(TransferState::Queued),
            timing: Mutex::new((None, None)),
            work: Mutex::new(Some(work)),
        });
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.push(Arc::clone(&job));
        }
        if self.tx.send(job).is_err() {
            self.cancel(id);
        }
        id
    }

    /// Uploads the local file `local` into the remote folder `remote_dir` (same name).
    pub fn upload(&self, remote: &Remote, local: PathBuf, remote_dir: &str) -> JobId {
        let name = local
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let remote_path = crate::path::join(remote_dir, &name);
        log::info!("[{}] upload queued", remote.label());
        self.add(
            remote,
            Direction::Upload,
            name,
            remote_dir.to_owned(),
            Work::Upload { local, remote_path },
        )
    }

    /// Downloads the remote file `remote_path` to `local` (a path the user chose).
    pub fn download(&self, remote: &Remote, remote_path: &str, local: PathBuf) -> JobId {
        log::info!("[{}] download queued", remote.label());
        self.add(
            remote,
            Direction::Download,
            crate::path::file_name(remote_path).to_owned(),
            crate::path::parent(remote_path),
            Work::Download {
                remote_path: remote_path.to_owned(),
                local,
            },
        )
    }

    /// Cancels a queued or running transfer; its partial file is deleted.
    pub fn cancel(&self, id: JobId) {
        if let Some(job) = self.find(id) {
            job.cancel.store(true, Ordering::Release);
            if let Ok(mut state) = job.state.lock()
                && *state == TransferState::Queued
            {
                *state = TransferState::Cancelled;
            }
        }
    }

    /// Cancels every transfer that is not finished (on lock or close).
    pub fn cancel_all(&self) {
        let ids: Vec<JobId> = self
            .jobs
            .lock()
            .map(|j| j.iter().map(|job| job.id).collect())
            .unwrap_or_default();
        for id in ids {
            self.cancel(id);
        }
    }

    /// Cancels and forgets every transfer of one SFTP session (its tab closed).
    pub fn forget_remote(&self, remote: &Remote) {
        if let Ok(mut jobs) = self.jobs.lock() {
            for job in jobs.iter() {
                if Arc::ptr_eq(&job.remote.sftp, &remote.sftp) {
                    job.cancel.store(true, Ordering::Release);
                }
            }
            jobs.retain(|job| !Arc::ptr_eq(&job.remote.sftp, &remote.sftp));
        }
    }

    /// Drops finished transfers from the list.
    pub fn clear_finished(&self) {
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.retain(|job| !job.info().state.is_finished());
        }
    }

    /// Every transfer, oldest first.
    pub fn snapshot(&self) -> Vec<TransferInfo> {
        self.jobs
            .lock()
            .map(|jobs| jobs.iter().map(|j| j.info()).collect())
            .unwrap_or_default()
    }

    /// True while a transfer is queued or running.
    pub fn busy(&self) -> bool {
        self.snapshot().iter().any(|t| !t.state.is_finished())
    }

    fn find(&self, id: JobId) -> Option<Arc<Job>> {
        self.jobs.lock().ok()?.iter().find(|j| j.id == id).cloned()
    }
}

impl Drop for TransferQueue {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

async fn run(job: &Job) {
    let Some(work) = job.work.lock().ok().and_then(|mut w| w.take()) else {
        return;
    };
    if job.cancel.load(Ordering::Acquire) {
        job.set_state(TransferState::Cancelled);
        return;
    }
    job.set_state(TransferState::Running);
    if let Ok(mut t) = job.timing.lock() {
        t.0 = Some(Instant::now());
    }
    let label = job.remote.label().to_owned();
    let result = match &work {
        Work::Upload { local, remote_path } => upload(job, local, remote_path).await,
        Work::Download { remote_path, local } => download(job, remote_path, local).await,
    };
    if let Ok(mut t) = job.timing.lock() {
        t.1 = t.0.map(|s| s.elapsed());
    }
    let state = match result {
        Ok(()) => TransferState::Done,
        Err(_) if job.cancel.load(Ordering::Acquire) => TransferState::Cancelled,
        Err(e) => TransferState::Failed(e.0),
    };
    if state != TransferState::Done {
        // Never leave a half file behind.
        match &work {
            Work::Upload { remote_path, .. } => {
                let _ = job.remote.sftp.remove_file(remote_path.as_str()).await;
            }
            Work::Download { local, .. } => {
                let _ = tokio::fs::remove_file(local).await;
            }
        }
    }
    log::info!(
        "[{label}] transfer {} ({} bytes)",
        match &state {
            TransferState::Done => "done",
            TransferState::Cancelled => "cancelled",
            _ => "failed",
        },
        job.done.load(Ordering::Relaxed)
    );
    job.set_state(state);
}

fn local_error(_: std::io::Error) -> SftpError {
    SftpError::new("The file on this computer could not be read or written.")
}

fn cancelled() -> SftpError {
    SftpError::new("Cancelled.")
}

async fn upload(job: &Job, local: &PathBuf, remote_path: &str) -> Result<(), SftpError> {
    let mut file = tokio::fs::File::open(local).await.map_err(local_error)?;
    let meta = file.metadata().await.map_err(local_error)?;
    if !meta.is_file() {
        // TODO(P-092): folders.
        return Err(SftpError::new("Only files can be uploaded (not folders)."));
    }
    job.total.store(meta.len(), Ordering::Relaxed);
    let mut out = job
        .remote
        .sftp
        .create(remote_path)
        .await
        .map_err(|e| plain(&e))?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        if job.cancel.load(Ordering::Acquire) {
            return Err(cancelled());
        }
        let n = file.read(&mut buf).await.map_err(local_error)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).await.map_err(remote_io)?;
        job.done.fetch_add(n as u64, Ordering::Relaxed);
    }
    out.shutdown().await.map_err(remote_io)?;
    Ok(())
}

async fn download(job: &Job, remote_path: &str, local: &PathBuf) -> Result<(), SftpError> {
    let size = job
        .remote
        .sftp
        .metadata(remote_path)
        .await
        .map_err(|e| plain(&e))?;
    if size.is_dir() {
        return Err(SftpError::new(
            "Only files can be downloaded (not folders).",
        ));
    }
    job.total.store(size.size.unwrap_or(0), Ordering::Relaxed);
    let mut input = job
        .remote
        .sftp
        .open(remote_path)
        .await
        .map_err(|e| plain(&e))?;
    let mut out = tokio::fs::File::create(local).await.map_err(local_error)?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        if job.cancel.load(Ordering::Acquire) {
            return Err(cancelled());
        }
        let n = input.read(&mut buf).await.map_err(remote_io)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).await.map_err(local_error)?;
        job.done.fetch_add(n as u64, Ordering::Relaxed);
    }
    out.flush().await.map_err(local_error)?;
    out.sync_all().await.map_err(local_error)?;
    Ok(())
}

fn remote_io(_: std::io::Error) -> SftpError {
    SftpError::new("The transfer failed on the server side (connection lost or disk full).")
}

/// `bytes` as a short size: `512 B`, `1.5 KB`, `20 MB`, `1.2 GB` (powers of 1024).
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(20 * 1024 * 1024), "20 MB");
        assert_eq!(human_size(1_288_490_189), "1.2 GB");
    }

    #[test]
    fn finished_states() {
        assert!(!TransferState::Queued.is_finished());
        assert!(!TransferState::Running.is_finished());
        assert!(TransferState::Done.is_finished());
        assert!(TransferState::Cancelled.is_finished());
        assert!(TransferState::Failed("x".into()).is_finished());
    }
}

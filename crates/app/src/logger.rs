//! A small file logger for the `log` facade.
//!
//! Lines go through a channel to one background thread, which creates the logs folder,
//! removes old log files (keeping the newest [`KEEP_LOG_FILES`]) and writes
//! `<data>\logs\shellf-YYYYMMDD-HHMMSS.log` (UTC). The UI thread never touches the disk.
//!
//! Never log a secret, a host or a user name (hard rule 7, spec "Logs and clipboard").

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime};

use log::{LevelFilter, Log, Metadata, Record};

use crate::logic::logfile::{KEEP_LOG_FILES, files_to_delete, log_file_name};
use crate::logic::time::utc_parts;

enum Message {
    Line(String),
    Flush(Sender<()>),
}

struct FileLogger {
    tx: Sender<Message>,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= LevelFilter::Info
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let t = utc_parts(SystemTime::now());
        let line = format!(
            "{:02}:{:02}:{:02}.{:03} {:<5} {}: {}\n",
            t.hour,
            t.minute,
            t.second,
            t.millis,
            record.level(),
            record.target(),
            record.args()
        );
        // If the writer thread is gone there is nowhere left to log to.
        let _ = self.tx.send(Message::Line(line));
    }

    fn flush(&self) {
        let (done_tx, done_rx) = mpsc::channel();
        if self.tx.send(Message::Flush(done_tx)).is_ok() {
            let _ = done_rx.recv_timeout(Duration::from_secs(1));
        }
    }
}

/// Installs the logger and a panic hook that logs panics. Call once, at startup.
pub fn init(logs_dir: PathBuf) {
    let (tx, rx) = mpsc::channel();
    let started = SystemTime::now();
    let spawned = std::thread::Builder::new()
        .name("shellf-log".into())
        .spawn(move || writer_thread(logs_dir, started, rx));
    if spawned.is_err() {
        // No thread, no log file; the app still works.
        return;
    }
    if log::set_boxed_logger(Box::new(FileLogger { tx })).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }

    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("the app crashed: {info}");
        log::logger().flush();
        previous(info);
    }));
}

fn writer_thread(dir: PathBuf, started: SystemTime, rx: Receiver<Message>) {
    let mut out = open_log_file(&dir, started);
    while let Ok(message) = rx.recv() {
        let mut pending = Some(message);
        // Write everything that is queued, then flush once.
        while let Some(message) = pending.take() {
            match message {
                Message::Line(line) => {
                    if let Some(out) = out.as_mut() {
                        let _ = out.write_all(line.as_bytes());
                    }
                }
                Message::Flush(done) => {
                    if let Some(out) = out.as_mut() {
                        let _ = out.flush();
                    }
                    let _ = done.send(());
                }
            }
            pending = rx.try_recv().ok();
        }
        if let Some(out) = out.as_mut() {
            let _ = out.flush();
        }
    }
}

fn open_log_file(dir: &PathBuf, started: SystemTime) -> Option<BufWriter<File>> {
    fs::create_dir_all(dir).ok()?;
    let name = log_file_name(&utc_parts(started));
    let existing: Vec<String> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|e| e.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    for old in files_to_delete(&existing, &name, KEEP_LOG_FILES) {
        let _ = fs::remove_file(dir.join(old));
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(name))
        .ok()
        .map(BufWriter::new)
}

//! Keeps background saves of small files in order: only the newest snapshot is written.
//!
//! Settings and the wrong-password counter are saved on background threads, which may run
//! in any order. Each save takes a number on the UI thread when its snapshot is taken;
//! a save whose number is older than one already written does nothing.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Default)]
pub struct Sequencer {
    issued: AtomicU64,
    written: Mutex<u64>,
}

impl Sequencer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the next number; call it when the snapshot is taken.
    pub fn next(&self) -> u64 {
        self.issued.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Runs `write` unless a newer snapshot was already written. Saves run one at a time.
    /// Returns `None` when skipped.
    pub fn write_if_newest<R>(&self, number: u64, write: impl FnOnce() -> R) -> Option<R> {
        let mut written = self.written.lock().unwrap_or_else(|e| e.into_inner());
        if number <= *written {
            return None;
        }
        let result = write();
        *written = number;
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn in_order_saves_all_run() {
        let seq = Sequencer::new();
        let a = seq.next();
        let b = seq.next();
        assert_eq!(seq.write_if_newest(a, || "a"), Some("a"));
        assert_eq!(seq.write_if_newest(b, || "b"), Some("b"));
    }

    #[test]
    fn an_older_snapshot_never_overwrites_a_newer_one() {
        let seq = Sequencer::new();
        let old = seq.next();
        let new = seq.next();
        let file = Mutex::new("");
        seq.write_if_newest(new, || {
            *file.lock().unwrap_or_else(|e| e.into_inner()) = "new"
        });
        let skipped = seq.write_if_newest(old, || {
            *file.lock().unwrap_or_else(|e| e.into_inner()) = "old"
        });
        assert_eq!(skipped, None);
        assert_eq!(*file.lock().unwrap_or_else(|e| e.into_inner()), "new");
    }

    #[test]
    fn threads_in_any_order_end_with_the_newest() {
        let seq = Arc::new(Sequencer::new());
        let file = Arc::new(Mutex::new(0u64));
        let numbers: Vec<u64> = (0..32).map(|_| seq.next()).collect();
        let handles: Vec<_> = numbers
            .into_iter()
            .rev()
            .map(|n| {
                let seq = seq.clone();
                let file = file.clone();
                std::thread::spawn(move || {
                    seq.write_if_newest(n, || *file.lock().unwrap_or_else(|e| e.into_inner()) = n);
                })
            })
            .collect();
        for h in handles {
            h.join().expect("thread");
        }
        assert_eq!(*file.lock().unwrap_or_else(|e| e.into_inner()), 32);
    }
}

//! The single background thread that writes the vault (threading rule 6: "Vault writes go
//! through one background task that encrypts and writes atomically, so two saves can never
//! race").

use std::sync::mpsc;
use std::thread::JoinHandle;

use futures::channel::oneshot;

use crate::error::VaultError;
use crate::store::{BackupPolicy, VaultStore};
use crate::vault::SealedVault;

/// One queued job.
enum Job {
    Save {
        sealed: SealedVault,
        policy: BackupPolicy,
        done: oneshot::Sender<Result<(), VaultError>>,
    },
    /// Does nothing; resolving it proves every earlier job has finished.
    Flush(oneshot::Sender<()>),
    /// [`VaultStore::restore`].
    Restore {
        sealed: SealedVault,
        stamp: String,
        done: oneshot::Sender<Result<Option<String>, VaultError>>,
    },
}

/// Handle to the writer thread. Saves run one at a time, in the order they were queued.
///
/// Dropping the handle **blocks** until every queued save is on disk, then joins the
/// thread. Drop it only at exit (or from a background thread), never where a wait would
/// freeze the UI.
pub struct VaultWriter {
    jobs: Option<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

// The app keeps the writer in shared state.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<VaultWriter>();
};

impl std::fmt::Debug for VaultWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VaultWriter")
    }
}

impl VaultWriter {
    /// Name of the writer thread.
    pub const THREAD_NAME: &'static str = "shellf-vault-writer";

    /// Starts the writer thread for `store`.
    ///
    /// Panics only if the OS cannot start a thread at all.
    pub fn spawn(store: VaultStore) -> Self {
        let (jobs, queue) = mpsc::channel::<Job>();
        let thread = std::thread::Builder::new()
            .name(Self::THREAD_NAME.to_owned())
            .spawn(move || {
                // Ends when every sender is gone and the queue is empty.
                for job in queue {
                    // The caller may have stopped waiting; that is fine.
                    match job {
                        Job::Save {
                            sealed,
                            policy,
                            done,
                        } => {
                            let _ = done.send(store.save(&sealed, policy));
                        }
                        Job::Flush(done) => {
                            let _ = done.send(());
                        }
                        Job::Restore {
                            sealed,
                            stamp,
                            done,
                        } => {
                            let _ = done.send(store.restore(&sealed, &stamp));
                        }
                    }
                }
            })
            .expect("could not start the vault writer thread");
        Self {
            jobs: Some(jobs),
            thread: Some(thread),
        }
    }

    /// Queues a save. The receiver resolves once the file is written and flushed (on
    /// Windows the rename too), or with the error. Can be awaited from any async executor (the app uses GPUI's).
    pub fn save(
        &self,
        sealed: SealedVault,
        policy: BackupPolicy,
    ) -> oneshot::Receiver<Result<(), VaultError>> {
        let (done, receiver) = oneshot::channel();
        let job = Job::Save {
            sealed,
            policy,
            done,
        };
        if let Some(jobs) = &self.jobs
            && let Err(mpsc::SendError(Job::Save { done, .. })) = jobs.send(job)
        {
            // The thread is gone (it panicked): report it instead of hanging.
            let _ = done.send(Err(VaultError::Io(std::io::Error::other(
                "the vault writer stopped",
            ))));
        }
        receiver
    }

    /// Queues a restore ([`VaultStore::restore`]): the current vault is kept as
    /// `vault-before-restore-<stamp>.bin`, then `sealed` replaces it. Resolves to the kept
    /// file's name.
    pub fn restore(
        &self,
        sealed: SealedVault,
        stamp: String,
    ) -> oneshot::Receiver<Result<Option<String>, VaultError>> {
        let (done, receiver) = oneshot::channel();
        let job = Job::Restore {
            sealed,
            stamp,
            done,
        };
        if let Some(jobs) = &self.jobs
            && let Err(mpsc::SendError(Job::Restore { done, .. })) = jobs.send(job)
        {
            let _ = done.send(Err(VaultError::Io(std::io::Error::other(
                "the vault writer stopped",
            ))));
        }
        receiver
    }

    /// Resolves once every save queued before this call has finished, whether it succeeded
    /// or failed (a no-op job in the same queue). The app awaits it when the window closes,
    /// so a queued save is never cut off. Resolves at once if the writer thread is gone.
    pub fn flush(&self) -> oneshot::Receiver<()> {
        let (done, receiver) = oneshot::channel();
        if let Some(jobs) = &self.jobs
            && let Err(mpsc::SendError(Job::Flush(done))) = jobs.send(Job::Flush(done))
        {
            let _ = done.send(());
        }
        receiver
    }
}

impl Drop for VaultWriter {
    fn drop(&mut self) {
        // Closing the channel lets the thread finish the queue and exit.
        drop(self.jobs.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kdf::KdfParams;
    use crate::vault::UnlockedVault;
    use shellf_core::paths::DataDir;
    use shellf_core::{SecretString, VaultData};

    fn vault() -> UnlockedVault {
        UnlockedVault::create(
            &SecretString::from("pw"),
            KdfParams::insecure_for_tests(),
            VaultData::default(),
        )
        .expect("create")
    }

    #[test]
    fn saves_run_in_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = DataDir::at(dir.path());
        let writer = VaultWriter::spawn(VaultStore::new(&data_dir));
        let v = vault();
        let seals: Vec<SealedVault> = (0..8).map(|_| v.seal().expect("seal")).collect();
        let receivers: Vec<_> = seals
            .iter()
            .map(|s| writer.save(s.clone(), BackupPolicy::KeepPrevious))
            .collect();
        for r in receivers {
            futures::executor::block_on(r)
                .expect("not cancelled")
                .expect("saved");
        }
        // Last queued is the primary, second to last the backup.
        assert_eq!(
            std::fs::read(data_dir.vault_file()).expect("read"),
            seals[7].as_bytes()
        );
        assert_eq!(
            std::fs::read(data_dir.vault_backup_file()).expect("read"),
            seals[6].as_bytes()
        );
    }

    #[test]
    fn drop_finishes_the_queue() {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = DataDir::at(dir.path());
        let writer = VaultWriter::spawn(VaultStore::new(&data_dir));
        let v = vault();
        let last = v.seal().expect("seal");
        let mut receivers = Vec::new();
        for _ in 0..5 {
            receivers.push(writer.save(v.seal().expect("seal"), BackupPolicy::KeepPrevious));
        }
        receivers.push(writer.save(last.clone(), BackupPolicy::ReplaceWithNew));
        drop(writer);
        // After drop every job is done: the receivers are already resolved.
        for mut r in receivers {
            assert!(matches!(r.try_recv(), Ok(Some(Ok(())))));
        }
        assert_eq!(
            std::fs::read(data_dir.vault_file()).expect("read"),
            last.as_bytes()
        );
        assert_eq!(
            std::fs::read(data_dir.vault_backup_file()).expect("read"),
            last.as_bytes()
        );
    }

    #[test]
    fn flush_waits_for_earlier_saves() {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = DataDir::at(dir.path());
        let writer = VaultWriter::spawn(VaultStore::new(&data_dir));
        let v = vault();
        let last = v.seal().expect("seal");
        let mut receivers = Vec::new();
        for _ in 0..5 {
            receivers.push(writer.save(v.seal().expect("seal"), BackupPolicy::KeepPrevious));
        }
        receivers.push(writer.save(last.clone(), BackupPolicy::ReplaceWithNew));
        futures::executor::block_on(writer.flush()).expect("flushed");
        for mut r in receivers {
            assert!(matches!(r.try_recv(), Ok(Some(Ok(())))));
        }
        assert_eq!(
            std::fs::read(data_dir.vault_backup_file()).expect("read"),
            last.as_bytes()
        );
        // Flushing an empty queue resolves too.
        futures::executor::block_on(writer.flush()).expect("flushed");
    }

    #[test]
    fn flush_resolves_after_a_failed_save() {
        let dir = tempfile::tempdir().expect("tempdir");
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"file").expect("write");
        let writer = VaultWriter::spawn(VaultStore::new(&DataDir::at(blocker.join("sub"))));
        let mut failed = writer.save(vault().seal().expect("seal"), BackupPolicy::KeepPrevious);
        futures::executor::block_on(writer.flush()).expect("flushed");
        assert!(matches!(
            failed.try_recv(),
            Ok(Some(Err(VaultError::Io(_))))
        ));
    }

    #[test]
    fn errors_are_reported() {
        let dir = tempfile::tempdir().expect("tempdir");
        // The data folder path is an existing file, so the folder cannot be created.
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"file").expect("write");
        let writer = VaultWriter::spawn(VaultStore::new(&DataDir::at(blocker.join("sub"))));
        let r = writer.save(vault().seal().expect("seal"), BackupPolicy::KeepPrevious);
        assert!(matches!(
            futures::executor::block_on(r),
            Ok(Err(VaultError::Io(_)))
        ));
    }
}

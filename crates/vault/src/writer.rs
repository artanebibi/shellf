//! The single background thread that writes the vault (threading rule 6: "Vault writes go
//! through one background task that encrypts and writes atomically, so two saves can never
//! race").

use futures::channel::oneshot;

use crate::error::VaultError;
use crate::store::{BackupPolicy, VaultStore};
use crate::vault::SealedVault;

/// Handle to the writer thread. Saves run one at a time, in the order they were queued.
/// Dropping the handle finishes the queued saves, then stops the thread.
pub struct VaultWriter {
    _private: (),
}

impl VaultWriter {
    /// Starts the writer thread for `store`.
    pub fn spawn(store: VaultStore) -> Self {
        let _ = store;
        unimplemented!("vault worker")
    }

    /// Queues a save. The receiver resolves once the file is safely on disk, or with the
    /// error. Can be awaited from any async executor (the app uses GPUI's).
    pub fn save(
        &self,
        sealed: SealedVault,
        policy: BackupPolicy,
    ) -> oneshot::Receiver<Result<(), VaultError>> {
        let _ = (sealed, policy);
        unimplemented!("vault worker")
    }
}

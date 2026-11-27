//! `shellf-vault`: the encrypted vault (spec F9, "Data model and storage", "Security").
//!
//! Everything about the user's machines lives in one encrypted file, `vault.bin`:
//!
//! - a small plain header (magic bytes, format version, Argon2id settings, salts, nonces and
//!   the wrapped data keys), authenticated as associated data, followed by
//! - the body: [`shellf_core::VaultData`] plus the recovery phrase, serialized with
//!   MessagePack (named fields) and encrypted with XChaCha20-Poly1305 under a random 256-bit
//!   data key.
//!
//! The data key is stored twice: wrapped by a key derived from the master password and by a
//! key derived from the recovery phrase (both Argon2id). Changing the password or making a
//! new recovery key replaces the data key and re-encrypts the (small) body (decision 037),
//! so an old copy of the file and an old password reveal nothing about later files.
//!
//! **Threading:** every function documented as *slow* (Argon2id, about 1 s) or that encrypts
//! or touches disk must run on a background thread, never on the UI thread (spec threading
//! rule 1). Writes go through the single [`VaultWriter`] thread (threading rule 6).
//!
//! INTERFACE CONTRACT: the app crate is written against the public items below. Add items
//! freely; do not change or remove these signatures without telling the lead.

mod error;
mod format;
pub mod guard;
pub mod kdf;
mod key;
mod random;
pub mod recovery;
mod store;
pub mod strength;
mod vault;
mod writer;

pub use error::{UnlockError, VaultError};
pub use guard::UnlockGuard;
pub use kdf::KdfParams;
pub use key::key_memory_pinned;
pub use recovery::{Challenge, PhraseError, RecoveryPhrase};
pub use store::{BackupPolicy, LockedVault, StoreState, VaultSource, VaultStore};
pub use strength::StrengthReport;
pub use vault::{SealedVault, UnlockedVault};
pub use writer::VaultWriter;

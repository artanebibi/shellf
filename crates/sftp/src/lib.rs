//! `shellf-sftp`: the logic behind the file panel (spec F6). It runs on the tokio runtime
//! only; the UI talks to it through [`Remote`] calls it spawns there and through the
//! [`TransferQueue`], whose progress it reads a few times a second (threading rules 1-3).
//!
//! Logging: never log remote paths, file names, hosts or users; session labels and counts
//! only. Error texts are fixed sentences chosen by error kind: a server's own error text can
//! name a path, so it is never shown.

pub mod follow;
pub mod mode;
pub mod path;
mod remote;
mod transfer;

pub use follow::{CwdReport, CwdTracker};
pub use remote::{Entry, EntryKind, Remote, SftpError};
pub use transfer::{Direction, JobId, TransferInfo, TransferQueue, TransferState, human_size};

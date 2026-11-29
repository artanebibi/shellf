//! One SFTP connection: listing and file operations. Call it on the tokio runtime.

use std::fmt;
use std::sync::Arc;

use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as RawError;
use russh_sftp::protocol::{FileAttributes, FileType, OpenFlags, StatusCode};

/// Why an operation failed: one plain sentence, never the server's own text.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SftpError(pub String);

impl SftpError {
    pub(crate) fn new(text: &str) -> Self {
        Self(text.to_owned())
    }
}

pub(crate) fn plain(error: &RawError) -> SftpError {
    SftpError::new(match error {
        RawError::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => "The file or folder does not exist (any more).",
            StatusCode::PermissionDenied => "Permission denied on the server.",
            StatusCode::NoConnection | StatusCode::ConnectionLost => {
                "The file transfer connection was lost."
            }
            StatusCode::OpUnsupported => "The server does not support this.",
            _ => {
                "The server could not do this (for example, the folder is not empty or the name exists)."
            }
        },
        RawError::Timeout => "The server did not answer in time.",
        RawError::IO(_) => "The file transfer connection was lost.",
        _ => "The server answered in a way shellf does not understand.",
    })
}

/// What a folder entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKind {
    Dir,
    /// A symbolic link; open it to find out where it goes.
    Link,
    File,
    Other,
}

/// One folder entry. `Debug` hides the name.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    /// Permission bits, if the server sent them.
    pub mode: Option<u32>,
    /// Last change, seconds since 1970.
    pub modified: Option<u32>,
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Entry {
    fn from_attrs(name: String, attrs: &FileAttributes) -> Self {
        let kind = match attrs.file_type() {
            FileType::Dir => EntryKind::Dir,
            FileType::File => EntryKind::File,
            FileType::Symlink => EntryKind::Link,
            FileType::Other => EntryKind::Other,
        };
        Self {
            name,
            kind,
            size: attrs.size.unwrap_or(0),
            mode: attrs.permissions,
            modified: attrs.mtime,
        }
    }
}

/// Folders first, then by name (case-insensitive, then exact).
pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        let rank = |e: &Entry| u8::from(!matches!(e.kind, EntryKind::Dir));
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// An open SFTP session on one SSH connection. Cheap to clone.
#[derive(Clone)]
pub struct Remote {
    pub(crate) sftp: Arc<SftpSession>,
    label: Arc<str>,
}

impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Remote({})", self.label)
    }
}

impl Remote {
    /// Opens the SFTP subsystem on the session behind `handle` (waits for its login).
    pub async fn open(handle: &shellf_ssh::SessionHandle, label: &str) -> Result<Self, SftpError> {
        let stream = handle.open_sftp().await.map_err(SftpError)?;
        let sftp = SftpSession::new(stream)
            .await
            .map_err(|_| SftpError::new("The server's file transfer did not start."))?;
        log::info!("[{label}] file panel connected");
        Ok(Self {
            sftp: Arc::new(sftp),
            label: label.into(),
        })
    }

    /// The session label, for log lines.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The home folder (where the shell starts).
    pub async fn home(&self) -> Result<String, SftpError> {
        self.sftp.canonicalize(".").await.map_err(|e| plain(&e))
    }

    /// The absolute form of `path` (resolves links and `..`).
    pub async fn canonical(&self, path: &str) -> Result<String, SftpError> {
        self.sftp.canonicalize(path).await.map_err(|e| plain(&e))
    }

    /// The entries of a folder, sorted, without `.` and `..`.
    pub async fn list(&self, dir: &str) -> Result<Vec<Entry>, SftpError> {
        let read = self.sftp.read_dir(dir).await.map_err(|e| plain(&e))?;
        let mut entries: Vec<Entry> = read
            .filter(|e| {
                let name = e.file_name();
                name != "." && name != ".."
            })
            .map(|e| Entry::from_attrs(e.file_name(), &e.metadata()))
            .collect();
        sort_entries(&mut entries);
        log::debug!("[{}] listed {} entries", self.label, entries.len());
        Ok(entries)
    }

    /// Follows links: true if `path` is (or points to) a folder.
    pub async fn is_dir(&self, path: &str) -> Result<bool, SftpError> {
        let attrs = self.sftp.metadata(path).await.map_err(|e| plain(&e))?;
        Ok(attrs.is_dir())
    }

    /// The size of a file (following links).
    pub async fn size(&self, path: &str) -> Result<u64, SftpError> {
        let attrs = self.sftp.metadata(path).await.map_err(|e| plain(&e))?;
        Ok(attrs.size.unwrap_or(0))
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<(), SftpError> {
        self.sftp.rename(from, to).await.map_err(|e| plain(&e))
    }

    /// Deletes a file, a link or an empty folder.
    pub async fn remove(&self, path: &str, kind: EntryKind) -> Result<(), SftpError> {
        match kind {
            EntryKind::Dir => self.sftp.remove_dir(path).await,
            _ => self.sftp.remove_file(path).await,
        }
        .map_err(|e| plain(&e))
    }

    pub async fn mkdir(&self, path: &str) -> Result<(), SftpError> {
        self.sftp.create_dir(path).await.map_err(|e| plain(&e))
    }

    /// Creates an empty file; fails if something with that name exists (never truncates).
    pub async fn create_file(&self, path: &str) -> Result<(), SftpError> {
        let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
        let file = self
            .sftp
            .open_with_flags(path, flags)
            .await
            .map_err(|e| plain(&e))?;
        drop(file);
        Ok(())
    }

    /// Sets the permission bits (`0o7777` at most).
    pub async fn chmod(&self, path: &str, mode: u32) -> Result<(), SftpError> {
        let attrs = FileAttributes {
            permissions: Some(mode & 0o7777),
            ..Default::default()
        };
        self.sftp
            .set_metadata(path, attrs)
            .await
            .map_err(|e| plain(&e))
    }

    /// Ends the SFTP session.
    pub async fn close(&self) {
        let _ = self.sftp.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, kind: EntryKind) -> Entry {
        Entry {
            name: name.into(),
            kind,
            size: 0,
            mode: None,
            modified: None,
        }
    }

    #[test]
    fn folders_first_then_names() {
        let mut list = vec![
            e("b.txt", EntryKind::File),
            e("Zeta", EntryKind::Dir),
            e("alpha", EntryKind::Dir),
            e("A.txt", EntryKind::File),
            e("link", EntryKind::Link),
        ];
        sort_entries(&mut list);
        let names: Vec<&str> = list.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta", "A.txt", "b.txt", "link"]);
    }

    #[test]
    fn debug_hides_names_and_errors_are_plain() {
        assert!(!format!("{:?}", e("secret-file", EntryKind::File)).contains("secret"));
        let status = russh_sftp::protocol::Status {
            id: 1,
            status_code: StatusCode::NoSuchFile,
            error_message: "/home/alice/secret: no such file".into(),
            language_tag: String::new(),
        };
        let text = plain(&RawError::Status(status)).0;
        assert!(!text.contains("alice"), "{text}");
    }
}

//! The file panel state of one tab (spec F6): its SFTP connection, folder and listing.
//! Lives with the tab in the session manager; the panel view only draws it. Machine data
//! (paths, names) stays in memory and is never logged.

use shellf_sftp::{CwdReport, Entry, Remote};

#[derive(Default)]
pub struct TabFiles {
    /// The SFTP session, once open.
    pub remote: Option<Remote>,
    /// The SFTP session is being opened.
    pub opening: bool,
    /// Why the panel cannot show anything (one plain sentence).
    pub error: Option<String>,
    pub home: Option<String>,
    /// The folder shown.
    pub dir: Option<String>,
    pub entries: Vec<Entry>,
    pub loading: bool,
    /// The selected entry, by name.
    pub selected: Option<String>,
    /// The folder the shell reported last, not handled yet.
    pub reported: Option<CwdReport>,
    /// The latest listing request: older answers are dropped.
    pub request: u64,
    /// A note about the last operation (for example "Permissions changed.").
    pub note: Option<String>,
    /// The folder may have changed on the server (a command ran, or the poll is due): it
    /// is read again quietly (decision 196).
    pub stale: bool,
}

impl TabFiles {
    /// The selected entry.
    pub fn selected_entry(&self) -> Option<&Entry> {
        let name = self.selected.as_deref()?;
        self.entries.iter().find(|e| e.name == name)
    }
}

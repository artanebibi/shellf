//! Command autocomplete per tab (decision 161, owner feedback item 4): the line being
//! typed, the ranked suggestions and the server's own command names.
//!
//! The server's commands come once per connection from `compgen -c` (bash) on a separate
//! `exec` channel; a server without bash just keeps the bundled list. The history of a saved
//! session is a copy of the vault's (machine data, hard rule 5), and every line run there is
//! recorded in the vault too; a quick connect tab keeps its history in memory only. Nothing
//! here is ever logged except counts.

use tokio::io::AsyncReadExt;

use shellf_complete::{Completer, Completion, History};

use crate::logic::command_line::LineTracker;
use crate::logic::tabs::TabState;
use crate::sessions::{SessionId, SessionManager, UiMsg};

/// Asks bash for every command name it knows; prints nothing without bash.
const COMPGEN: &str = "command -v bash >/dev/null 2>&1 && bash -c 'compgen -c' 2>/dev/null";
/// More output than this is not a command list.
const MAX_OUTPUT: usize = 1024 * 1024;
/// How many suggestions the Ctrl+Space list shows.
pub const LIST_LEN: usize = 8;

/// The autocomplete state of one tab.
#[derive(Default)]
pub struct TabComplete {
    pub tracker: LineTracker,
    completer: Completer,
    pub history: History,
    /// The command list was asked for on this connection.
    fetching: Option<tokio::task::AbortHandle>,
}

impl Drop for TabComplete {
    fn drop(&mut self) {
        if let Some(task) = self.fetching.take() {
            task.abort();
        }
    }
}

impl TabComplete {
    /// Suggestions for the line typed so far; empty when the line is unknown or blank.
    pub fn complete(&self, limit: usize) -> Completion {
        match self.tracker.current() {
            Some(line) if !line.trim().is_empty() => {
                self.completer.complete(line, &self.history, limit)
            }
            _ => Completion::default(),
        }
    }

    /// The server's command names arrived.
    pub fn set_commands(&mut self, names: Vec<String>) {
        if !names.is_empty() {
            self.completer.set_server_commands(names);
        }
    }
}

/// Asks the server for its commands once per connection, when autocomplete is on; forgets
/// that it asked once the connection is gone (so a reconnect asks again).
pub fn sync(sessions: &mut SessionManager, id: SessionId, enabled: bool) {
    let handle = sessions.handle_of(id);
    let runtime = sessions.runtime();
    let ui = sessions.ui_sender();
    let Some(s) = sessions.get_mut(id) else {
        return;
    };
    if s.state != TabState::Connected {
        if let TabState::Disconnected { .. } = s.state
            && let Some(task) = s.complete.fetching.take()
        {
            task.abort();
        }
        return;
    }
    if !enabled || s.complete.fetching.is_some() {
        return;
    }
    let Some(handle) = handle else {
        return;
    };
    let task = runtime.spawn(async move {
        let Ok(mut stream) = handle.open_exec(COMPGEN.to_owned()).await else {
            return;
        };
        let mut out = Vec::new();
        let mut buf = vec![0u8; 16 * 1024];
        let read = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        out.extend_from_slice(&buf[..n]);
                        if out.len() > MAX_OUTPUT {
                            return false;
                        }
                    }
                }
            }
            true
        })
        .await;
        if read != Ok(true) {
            return;
        }
        let names = shellf_complete::parse_compgen(&String::from_utf8_lossy(&out));
        log::debug!(
            "session {id}: {} server commands for autocomplete",
            names.len()
        );
        let _ = ui.unbounded_send(UiMsg::Commands(id, names));
    });
    s.complete.fetching = Some(task.abort_handle());
}

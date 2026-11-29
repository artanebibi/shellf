//! Remote monitoring per connection (decision 141): one `exec` channel on the session's own
//! SSH connection runs [`SCRIPT`]; its reports reach the UI thread as [`UiMsg::Monitor`] and
//! end up in the tab's [`TabMonitor`]. Machine data: memory only, never logged, dropped
//! when the connection ends, when monitoring is switched off and on lock.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use tokio::io::AsyncReadExt;

use crate::logic::monitor::{Feed, Figures, Monitor, Report, SCRIPT};
use crate::logic::tabs::TabState;
use crate::sessions::{SessionId, SessionManager, UiMsg};

/// A monitor update for one tab.
pub enum MonitorMsg {
    Report(Report),
    Failed(String),
}

/// The monitoring state of one tab's connection.
#[derive(Default)]
pub struct TabMonitor {
    /// Which start this state belongs to (stale messages are ignored); 0 = not started.
    generation: u64,
    task: Option<tokio::task::AbortHandle>,
    monitor: Monitor,
    pub has_data: bool,
    pub not_linux: bool,
    pub error: Option<String>,
    started_at: Option<Instant>,
}

impl Drop for TabMonitor {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl TabMonitor {
    pub fn figures(&self) -> &Figures {
        self.monitor.figures()
    }

    fn started(&self) -> bool {
        self.generation != 0
    }

    pub fn apply(&mut self, generation: u64, msg: MonitorMsg) {
        if generation != self.generation {
            return;
        }
        match msg {
            MonitorMsg::Report(Report::NotLinux) => self.not_linux = true,
            MonitorMsg::Report(Report::Sample(sample)) => {
                let start = *self.started_at.get_or_insert_with(Instant::now);
                self.monitor.add(sample, start.elapsed().as_secs_f64());
                self.has_data = true;
            }
            MonitorMsg::Failed(e) => self.error = Some(e),
        }
    }
}

static GENERATION: AtomicU64 = AtomicU64::new(1);

/// Starts monitoring on `id`'s connection if `enabled`, it is logged in and not monitored
/// yet; stops it and forgets the figures when not `enabled`.
pub fn sync(sessions: &mut SessionManager, id: SessionId, enabled: bool) {
    if !enabled {
        if let Some(s) = sessions.get_mut(id)
            && s.monitor.started()
        {
            s.monitor = TabMonitor::default();
        }
        return;
    }
    let handle = sessions.handle_of(id);
    let runtime = sessions.runtime();
    let ui = sessions.ui_sender();
    let Some(s) = sessions.get_mut(id) else {
        return;
    };
    let Some(handle) = handle else {
        return;
    };
    if s.state != TabState::Connected || s.monitor.started() {
        return;
    }
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
    let task = runtime.spawn(async move {
        let send = |msg| {
            ui.unbounded_send(UiMsg::Monitor(id, generation, msg))
                .is_ok()
        };
        let mut stream = match handle.open_exec(SCRIPT.to_owned()).await {
            Ok(stream) => stream,
            Err(e) => {
                send(MonitorMsg::Failed(e));
                return;
            }
        };
        let mut feed = Feed::default();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    for report in feed.push(&buf[..n]) {
                        if !send(MonitorMsg::Report(report)) {
                            return;
                        }
                    }
                }
            }
        }
        send(MonitorMsg::Failed("Remote monitoring stopped.".to_owned()));
    });
    s.monitor = TabMonitor {
        generation,
        task: Some(task.abort_handle()),
        monitor: Monitor::default(),
        has_data: false,
        not_linux: false,
        error: None,
        started_at: None,
    };
    log::debug!("session {id}: remote monitoring started");
}

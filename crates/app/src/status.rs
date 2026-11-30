//! Status checks in the app (spec F14): feeds the checker the machines with checks on,
//! keeps the latest states for the views, and pauses everything while locked (threading
//! rule 7). States are machine data in memory only; they are wiped on lock.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use gpui::{App, AppContext, Entity};
use shellf_core::SessionId;
use shellf_ssh::SessionHandle;
use shellf_status::{JumpRoute, Pinger, ProbeFuture, State, StatusChecker, Summary};

use crate::services::Services;

/// Notified when any machine's state changed.
pub struct StatusChanged;

/// Results are applied at most this often, so 500 machines cost a handful of redraws.
const APPLY_EVERY: Duration = Duration::from_millis(500);

/// The open sessions machines behind a jump host are checked through.
#[derive(Default)]
struct JumpTable(Mutex<Vec<(SessionId, SessionHandle)>>);

impl JumpRoute for JumpTable {
    fn probe(&self, jump: SessionId, host: String, port: u16, timeout: Duration) -> ProbeFuture {
        let handles: Vec<SessionHandle> = self
            .0
            .lock()
            .map(|t| {
                t.iter()
                    .filter(|(id, _)| *id == jump)
                    .map(|(_, h)| h.clone())
                    .collect()
            })
            .unwrap_or_default();
        Box::pin(async move {
            for handle in handles {
                if let Some(result) = handle.probe_port(host.clone(), port, timeout).await {
                    return Some(result);
                }
            }
            None
        })
    }
}

pub struct StatusService {
    checker: StatusChecker,
    jumps: Arc<JumpTable>,
    states: RefCell<HashMap<SessionId, State>>,
    pub changed: Entity<StatusChanged>,
}

impl StatusService {
    pub fn new(runtime: &tokio::runtime::Handle, cx: &mut App) -> Rc<Self> {
        let (wake_tx, mut wake_rx) = futures::channel::mpsc::unbounded::<()>();
        let jumps = Arc::new(JumpTable::default());
        let checker = StatusChecker::start(runtime, pinger(), jumps.clone(), move || {
            let _ = wake_tx.unbounded_send(());
        });
        let this = Rc::new(Self {
            checker,
            jumps,
            states: RefCell::new(HashMap::new()),
            changed: cx.new(|_| StatusChanged),
        });
        let weak = Rc::downgrade(&this);
        cx.spawn(async move |cx| {
            while wake_rx.next().await.is_some() {
                // Coalesce: let more results arrive, then apply them in one go.
                cx.background_executor().timer(APPLY_EVERY).await;
                while wake_rx.try_recv().is_ok() {}
                let Some(this) = weak.upgrade() else {
                    break;
                };
                if cx.update(|cx| this.apply(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    fn apply(&self, cx: &mut App) {
        let changes = self.checker.take_changes();
        if changes.is_empty() {
            return;
        }
        let mut states = self.states.borrow_mut();
        for (id, state) in changes {
            states.insert(id, state);
        }
        drop(states);
        self.changed.update(cx, |_, cx| cx.notify());
    }

    /// Hooks the service to vault and session changes. Call once after `Services::new`.
    pub fn attach(services: &Rc<Services>, cx: &mut App) {
        let weak = Rc::downgrade(services);
        cx.observe(&services.vault_changed, move |_, cx| {
            if let Some(services) = weak.upgrade() {
                services.status.reload(&services, cx);
            }
        })
        .detach();
        let weak = Rc::downgrade(services);
        cx.observe(&services.sessions_changed, move |_, _| {
            if let Some(services) = weak.upgrade() {
                let handles = services.sessions.borrow().saved_handles();
                if let Ok(mut table) = services.status.jumps.0.lock() {
                    *table = handles;
                }
            }
        })
        .detach();
    }

    /// Reads the machines with checks on and hands them to the checker; pauses when locked.
    fn reload(&self, services: &Rc<Services>, cx: &mut App) {
        if !services.is_unlocked() {
            self.pause(cx);
            return;
        }
        let read = services.read_vault(crate::logic::status::targets, cx);
        let weak = Rc::downgrade(services);
        cx.spawn(async move |cx| {
            let Some(targets) = read.await else {
                return;
            };
            let _ = cx.update(|cx| {
                let Some(services) = weak.upgrade() else {
                    return;
                };
                // A lock may have come in while the vault was read.
                if !services.is_unlocked() {
                    return;
                }
                let ids: std::collections::HashSet<SessionId> =
                    targets.iter().map(|t| t.id).collect();
                log::info!("status checks on for {} machines", ids.len());
                services.status.checker.set_targets(targets);
                let mut states = services.status.states.borrow_mut();
                let before = states.len();
                states.retain(|id, _| ids.contains(id));
                if states.len() != before {
                    drop(states);
                    services.status.changed.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
    }

    /// Stops every check and wipes every state (on lock).
    pub fn pause(&self, cx: &mut App) {
        self.checker.pause();
        if let Ok(mut table) = self.jumps.0.lock() {
            table.clear();
        }
        let had = !self.states.borrow().is_empty();
        self.states.borrow_mut().clear();
        if had {
            self.changed.update(cx, |_, cx| cx.notify());
        }
    }

    /// "Check now" (sidebar menu, map card). Works whether or not the machine's checks are
    /// on: with them off it is checked once and the result shows until the vault changes.
    pub fn check_now(services: &Rc<Services>, id: SessionId, cx: &mut App) {
        Self::check_all(services, vec![id], cx);
    }

    /// "Ping all" (map, right-click on a country): checks every machine in `ids` at once,
    /// as [`StatusService::check_now`] does for one.
    pub fn check_all(services: &Rc<Services>, ids: Vec<SessionId>, cx: &mut App) {
        if !services.is_unlocked() || ids.is_empty() {
            return;
        }
        let read = services.read_vault(
            move |data| {
                ids.iter()
                    .filter_map(|&id| crate::logic::status::target_of(data, id))
                    .collect::<Vec<_>>()
            },
            cx,
        );
        let weak = Rc::downgrade(services);
        cx.spawn(async move |cx| {
            let Some(targets) = read.await else {
                return;
            };
            let _ = cx.update(|_| {
                if let Some(services) = weak.upgrade()
                    && services.is_unlocked()
                {
                    for target in targets {
                        services.status.checker.check_once(target);
                    }
                }
            });
        })
        .detach();
    }

    /// The state of a saved session (`NotChecked` when its checks are off).
    pub fn state(&self, id: SessionId) -> State {
        self.states
            .borrow()
            .get(&id)
            .copied()
            .unwrap_or(State::NotChecked)
    }

    /// Every known state, for the map.
    pub fn states(&self) -> HashMap<SessionId, State> {
        self.states.borrow().clone()
    }

    /// How many saved sessions are online, offline and so on (home screen).
    pub fn counts(&self) -> Summary {
        Summary::of(self.states.borrow().values())
    }

    /// The status bar text ("42 online · 3 offline"), or `None` when nothing is checked.
    pub fn summary(&self) -> Option<String> {
        Summary::of(self.states.borrow().values()).text()
    }
}

/// ICMP through `shellf-win`. A failure to open the ICMP service counts as "no answer" and
/// is logged once (no machine data in the line).
fn pinger() -> Pinger {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    Arc::new(
        |addr, timeout| match shellf_win::ping::ping(addr, timeout) {
            Ok(time) => time,
            Err(e) => {
                if !LOGGED.swap(true, Ordering::Relaxed) {
                    log::warn!("ping is not available: {e}");
                }
                None
            }
        },
    )
}

/// The words for a state with local time: "Offline since 14:02".
pub fn describe(state: &State) -> String {
    crate::logic::status::describe(state, shellf_win::clock::local_hour_minute)
}

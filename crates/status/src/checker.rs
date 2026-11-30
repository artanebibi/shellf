//! The status checker on the tokio runtime (spec F14, architecture "Status checker").
//!
//! One scheduler task hands due machines to check tasks, at most [`MAX_RUNNING`] at a time.
//! Results are coalesced: they collect in a map and the app is woken once per batch, so 500
//! machines never flood the UI thread. Locking calls [`StatusChecker::pause`], which drops
//! every host name and result; results of checks still running are thrown away.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use shellf_core::{SessionId, StatusMethod};
use tokio::sync::{Semaphore, mpsc};
use zeroize::Zeroizing;

use crate::schedule::Schedule;
use crate::state::{Outcome, State, next_state};

/// Spec F14: at most 32 checks at the same time.
pub const MAX_RUNNING: usize = 32;
/// The longest a single probe (name lookup, ping, connect) may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// One machine to check. Only the fields a check needs leave the vault (architecture
/// "Vault": "Background tasks get only the fields they need").
#[derive(Clone)]
pub struct Target {
    pub id: SessionId,
    pub host: Zeroizing<String>,
    pub port: u16,
    pub method: StatusMethod,
    pub interval: Duration,
    /// The last jump host, for a machine behind one (decision 130).
    pub jump: Option<SessionId>,
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Target")
            .field("id", &self.id)
            .field("method", &self.method)
            .field("interval", &self.interval)
            .field("jump", &self.jump.is_some())
            .finish_non_exhaustive()
    }
}

/// Sends one ICMP echo: `Some(time)` when the host answered within the timeout. Blocking;
/// the checker runs it on tokio's blocking pool.
pub type Pinger = Arc<dyn Fn(IpAddr, Duration) -> Option<Duration> + Send + Sync>;

/// The future a [`JumpRoute`] returns.
pub type ProbeFuture = Pin<Box<dyn Future<Output = Option<Result<Duration, ()>>> + Send>>;

/// Reaches machines behind a jump host through that jump host's open session.
pub trait JumpRoute: Send + Sync + 'static {
    /// Opens and closes a TCP connection to `host:port` through the open session of `jump`.
    /// `None` when that session is not open (nothing was tried).
    fn probe(&self, jump: SessionId, host: String, port: u16, timeout: Duration) -> ProbeFuture;
}

/// A [`JumpRoute`] with no open sessions.
pub struct NoJumps;

impl JumpRoute for NoJumps {
    fn probe(&self, _: SessionId, _: String, _: u16, _: Duration) -> ProbeFuture {
        Box::pin(async { None })
    }
}

enum Command {
    Set(Vec<Target>),
    CheckNow(SessionId),
    CheckOnce(Target),
    Pause,
}

struct Shared {
    /// The latest state of every checked machine.
    known: Mutex<HashMap<SessionId, State>>,
    /// Changes the app has not taken yet.
    pending: Mutex<HashMap<SessionId, State>>,
    /// Bumped by every pause: a check from an older generation drops its result.
    generation: AtomicU64,
    /// Called when `pending` goes from empty to not empty.
    wake: Box<dyn Fn() + Send + Sync>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn publish(&self, generation: u64, id: SessionId, update: impl FnOnce(State) -> State) {
        if self.generation.load(Ordering::Acquire) != generation {
            return;
        }
        let state = {
            let mut known = lock(&self.known);
            let state = update(known.get(&id).copied().unwrap_or(State::NotChecked));
            known.insert(id, state);
            state
        };
        let was_empty = {
            let mut pending = lock(&self.pending);
            let was_empty = pending.is_empty();
            pending.insert(id, state);
            was_empty
        };
        if was_empty {
            (self.wake)();
        }
    }
}

/// The app's handle on the checker. Cheap to clone.
#[derive(Clone)]
pub struct StatusChecker {
    commands: mpsc::UnboundedSender<Command>,
    shared: Arc<Shared>,
}

impl fmt::Debug for StatusChecker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StatusChecker")
    }
}

impl StatusChecker {
    /// Starts the scheduler task on `runtime`. `wake` is called (from a tokio thread) when
    /// new results wait in [`StatusChecker::take_changes`]. It starts with no machines.
    pub fn start(
        runtime: &tokio::runtime::Handle,
        pinger: Pinger,
        jumps: Arc<dyn JumpRoute>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            known: Mutex::default(),
            pending: Mutex::default(),
            generation: AtomicU64::new(0),
            wake: Box::new(wake),
        });
        let seed = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        runtime.spawn(run(rx, Arc::clone(&shared), pinger, jumps, seed));
        Self {
            commands: tx,
            shared,
        }
    }

    /// Replaces the machines to check (every machine with checks on). Machines that are no
    /// longer in the list lose their state.
    pub fn set_targets(&self, targets: Vec<Target>) {
        let _ = self.commands.send(Command::Set(targets));
    }

    /// Checks one machine at once ("Check now"); it shows "Checking" meanwhile.
    pub fn check_now(&self, id: SessionId) {
        let _ = self.commands.send(Command::CheckNow(id));
    }

    /// "Check now" for a machine that may have checks off: one check of `target`, and its
    /// result is shown until the next [`StatusChecker::set_targets`]. A machine with checks
    /// on is checked as by [`StatusChecker::check_now`].
    pub fn check_once(&self, target: Target) {
        let _ = self.commands.send(Command::CheckOnce(target));
    }

    /// Stops every check and forgets every machine and result (threading rule 7).
    pub fn pause(&self) {
        self.shared.generation.fetch_add(1, Ordering::AcqRel);
        lock(&self.shared.known).clear();
        lock(&self.shared.pending).clear();
        let _ = self.commands.send(Command::Pause);
    }

    /// The states that changed since the last call.
    pub fn take_changes(&self) -> HashMap<SessionId, State> {
        std::mem::take(&mut *lock(&self.shared.pending))
    }

    /// The latest state of every checked machine.
    pub fn states(&self) -> HashMap<SessionId, State> {
        lock(&self.shared.known).clone()
    }
}

async fn run(
    mut commands: mpsc::UnboundedReceiver<Command>,
    shared: Arc<Shared>,
    pinger: Pinger,
    jumps: Arc<dyn JumpRoute>,
    seed: u64,
) {
    let mut schedule = Schedule::new(seed);
    let mut targets: HashMap<SessionId, Target> = HashMap::new();
    let permits = Arc::new(Semaphore::new(MAX_RUNNING));
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<(u64, SessionId)>();
    loop {
        let generation = shared.generation.load(Ordering::Acquire);
        let now = Instant::now();
        let free = permits.available_permits();
        for id in schedule.take_due(now, free) {
            let Some(target) = targets.get(&id).cloned() else {
                continue;
            };
            let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                break;
            };
            let shared = Arc::clone(&shared);
            let pinger = Arc::clone(&pinger);
            let jumps = Arc::clone(&jumps);
            let done = done_tx.clone();
            tokio::spawn(async move {
                let outcome = check(&target, &pinger, jumps.as_ref()).await;
                let method = target.method;
                shared.publish(generation, id, |previous| {
                    next_state(previous, method, outcome, SystemTime::now())
                });
                drop(permit);
                let _ = done.send((generation, id));
            });
        }
        let sleep = async {
            match schedule.next_due() {
                Some(at) => tokio::time::sleep_until(at.into()).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            command = commands.recv() => match command {
                None => return,
                Some(Command::Set(list)) => {
                    let now = Instant::now();
                    schedule.set(list.iter().map(|t| (t.id, t.interval)), now);
                    let ids: std::collections::HashSet<SessionId> =
                        list.iter().map(|t| t.id).collect();
                    lock(&shared.known).retain(|id, _| ids.contains(id));
                    targets = list.into_iter().map(|t| (t.id, t)).collect();
                    for id in ids {
                        shared.publish(shared.generation.load(Ordering::Acquire), id, |s| {
                            if s == State::NotChecked { State::Checking } else { s }
                        });
                    }
                }
                Some(Command::CheckNow(id)) => {
                    if schedule.check_now(id, Instant::now()) {
                        shared.publish(shared.generation.load(Ordering::Acquire), id, |_| {
                            State::Checking
                        });
                    }
                }
                Some(Command::CheckOnce(target)) => {
                    let id = target.id;
                    let generation = shared.generation.load(Ordering::Acquire);
                    shared.publish(generation, id, |_| State::Checking);
                    if !schedule.check_now(id, Instant::now()) {
                        let shared = Arc::clone(&shared);
                        let pinger = Arc::clone(&pinger);
                        let jumps = Arc::clone(&jumps);
                        let permits = Arc::clone(&permits);
                        tokio::spawn(async move {
                            let Ok(_permit) = permits.acquire_owned().await else {
                                return;
                            };
                            let outcome = check(&target, &pinger, jumps.as_ref()).await;
                            let method = target.method;
                            shared.publish(generation, id, |previous| {
                                next_state(previous, method, outcome, SystemTime::now())
                            });
                        });
                    }
                }
                Some(Command::Pause) => {
                    schedule.clear();
                    targets.clear();
                }
            },
            Some((done_generation, id)) = done_rx.recv() => {
                if done_generation == shared.generation.load(Ordering::Acquire) {
                    schedule.finished(id, Instant::now());
                }
            }
            () = sleep => {}
        }
    }
}

/// Runs the probes the target's method asks for.
async fn check(target: &Target, pinger: &Pinger, jumps: &dyn JumpRoute) -> Outcome {
    if let Some(jump) = target.jump {
        // Through the jump host only the port can be checked: ping cannot cross it.
        let probed = jumps
            .probe(jump, target.host.to_string(), target.port, PROBE_TIMEOUT)
            .await;
        return match probed {
            None => Outcome {
                behind_jump: true,
                ..Outcome::default()
            },
            Some(result) => Outcome {
                port: Some(result.ok()),
                ..Outcome::default()
            },
        };
    }
    let Some(addr) = resolve(&target.host, target.port).await else {
        // An unknown name is "offline": nothing can answer.
        return Outcome {
            ping: matches!(target.method, StatusMethod::Ping | StatusMethod::Both).then_some(None),
            port: matches!(target.method, StatusMethod::Port | StatusMethod::Both).then_some(None),
            behind_jump: false,
        };
    };
    let ping = async {
        if !matches!(target.method, StatusMethod::Ping | StatusMethod::Both) {
            return None;
        }
        let pinger = Arc::clone(pinger);
        let ip = addr.ip();
        Some(
            tokio::task::spawn_blocking(move || pinger(ip, PROBE_TIMEOUT))
                .await
                .ok()
                .flatten(),
        )
    };
    let port = async {
        if !matches!(target.method, StatusMethod::Port | StatusMethod::Both) {
            return None;
        }
        Some(tcp_check(addr, PROBE_TIMEOUT).await)
    };
    let (ping, port) = tokio::join!(ping, port);
    Outcome {
        ping,
        port,
        behind_jump: false,
    }
}

/// Looks up `host` (an IP address needs no lookup).
async fn resolve(host: &str, port: u16) -> Option<SocketAddr> {
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, port));
    }
    let lookup = tokio::time::timeout(PROBE_TIMEOUT, tokio::net::lookup_host((host, port))).await;
    match lookup {
        Ok(Ok(mut addrs)) => addrs.next(),
        _ => None,
    }
}

/// Connects to `addr` and closes the connection at once. `Some(time)` when it connected.
pub async fn tcp_check(addr: SocketAddr, timeout: Duration) -> Option<Duration> {
    let started = Instant::now();
    match tokio::time::timeout(timeout, tokio::net::TcpStream::connect(addr)).await {
        Ok(Ok(stream)) => {
            let elapsed = started.elapsed();
            drop(stream);
            Some(elapsed)
        }
        _ => None,
    }
}

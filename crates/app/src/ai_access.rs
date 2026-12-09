//! AI access in the app (decision 195): the named pipe `shellf.exe mcp` talks to, the
//! approvals shown in the window, the runs over SSH and the audit log.
//!
//! Threading: the pipe and its connections run on the tokio runtime; every request is
//! handed to the UI thread, which reads the vault, asks the user and starts the SSH exec.
//! Access is off after every start and every lock; switching it off denies what waits.
//! Nothing about a request reaches a log line (hard rule 7): commands, parameters, output
//! and machine names stay in memory and in the encrypted vault's audit log.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use gpui::{App, AppContext, Entity};
use shellf_mcp::protocol::{PipeRequest, PipeResponse};
use shellf_mcp::server::Handler;
use tokio::io::AsyncReadExt;
use zeroize::Zeroizing;

use crate::logic::ai_access::{self, Prepared};
use crate::logic::tabs::TabState;
use crate::services::Services;

/// Notified when the switch, the waiting approvals or the last error change.
pub struct AiAccessChanged;

/// An approval nobody answers is denied after this long.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a run may take, connecting included.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
const RUN_TIMEOUT: Duration = Duration::from_secs(60);

type Job = (PipeRequest, oneshot::Sender<PipeResponse>);

/// A run waiting for Allow or Deny in the window.
pub struct Approval {
    pub id: u64,
    pub prepared: Prepared,
    pub asked: Instant,
    reply: Option<oneshot::Sender<PipeResponse>>,
}

/// Hands each pipe request to the UI thread and waits for its answer.
struct ChannelHandler(mpsc::UnboundedSender<Job>);

impl Handler for ChannelHandler {
    fn handle(&self, request: PipeRequest) -> BoxFuture<'static, PipeResponse> {
        let (tx, rx) = oneshot::channel();
        let sent = self.0.unbounded_send((request, tx)).is_ok();
        Box::pin(async move {
            if !sent {
                return error("shellf is closing.");
            }
            rx.await
                .unwrap_or_else(|_| error("shellf stopped the request."))
        })
    }
}

fn error(message: impl Into<String>) -> PipeResponse {
    PipeResponse::Error {
        message: message.into(),
    }
}

pub struct AiAccessService {
    enabled: Cell<bool>,
    server: RefCell<Option<shellf_mcp::server::PipeServer>>,
    jobs: mpsc::UnboundedSender<Job>,
    jobs_rx: RefCell<Option<mpsc::UnboundedReceiver<Job>>>,
    approvals: RefCell<Vec<Approval>>,
    next_approval: Cell<u64>,
    /// Why switching on failed, for Settings.
    error: RefCell<Option<String>>,
    /// The last few runs, for the activity card (machine data, memory only).
    recent: RefCell<Vec<(Instant, String, String, String)>>,
    pub changed: Entity<AiAccessChanged>,
}

impl AiAccessService {
    pub fn new(cx: &mut App) -> Rc<Self> {
        let (jobs, jobs_rx) = mpsc::unbounded();
        Rc::new(Self {
            enabled: Cell::new(false),
            server: RefCell::new(None),
            jobs,
            jobs_rx: RefCell::new(Some(jobs_rx)),
            approvals: RefCell::new(Vec::new()),
            next_approval: Cell::new(1),
            error: RefCell::new(None),
            recent: RefCell::new(Vec::new()),
            changed: cx.new(|_| AiAccessChanged),
        })
    }

    /// Starts the loop that answers requests on the UI thread. Call once after
    /// `Services::new`.
    pub fn attach(services: &Rc<Services>, cx: &mut App) {
        let Some(mut jobs) = services.ai.jobs_rx.borrow_mut().take() else {
            return;
        };
        let weak = Rc::downgrade(services);
        cx.spawn(async move |cx| {
            while let Some((request, reply)) = jobs.next().await {
                let Some(services) = weak.upgrade() else {
                    break;
                };
                let _ = cx.update(|cx| answer(&services, request, reply, cx));
            }
        })
        .detach();
        // Locking switches access off.
        let weak = Rc::downgrade(services);
        cx.observe(&services.vault_changed, move |_, cx| {
            if let Some(services) = weak.upgrade()
                && !services.is_unlocked()
            {
                services.ai.switch_off(cx);
            }
        })
        .detach();
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.get()
    }

    pub fn error(&self) -> Option<String> {
        self.error.borrow().clone()
    }

    pub fn approvals_waiting(&self) -> usize {
        self.approvals.borrow().len()
    }

    /// The oldest waiting approval: (id, machine, command name, command line, seconds left,
    /// whether it is one of the allowed commands).
    pub fn first_approval(&self) -> Option<(u64, String, String, String, u64, bool)> {
        self.approvals.borrow().first().map(|a| {
            let left = APPROVAL_TIMEOUT.saturating_sub(a.asked.elapsed()).as_secs();
            (
                a.id,
                a.prepared.machine_name.clone(),
                a.prepared.command_name.clone(),
                a.prepared.rendered.clone(),
                left,
                a.prepared.allowed,
            )
        })
    }

    fn notify(&self, cx: &mut App) {
        self.changed.update(cx, |_, cx| cx.notify());
    }

    /// Switches access on: makes the token on first use (saved in the vault) and starts
    /// listening on the pipe.
    pub fn switch_on(services: &Rc<Services>, cx: &mut App) {
        if services.ai.enabled.get() || !services.is_unlocked() {
            return;
        }
        let edit = services.edit_vault(
            |data| {
                if data.ai_access.token.expose().is_empty() {
                    *data.ai_access.token.expose_mut() = new_token();
                }
                Zeroizing::new(data.ai_access.token.expose().clone())
            },
            cx,
        );
        let services = services.clone();
        cx.spawn(async move |cx| {
            let token = edit.await;
            let _ = cx.update(|cx| match token {
                Ok(token) => services.ai.start(&services, token, cx),
                Err(e) => {
                    *services.ai.error.borrow_mut() = Some(e);
                    services.ai.notify(cx);
                }
            });
        })
        .detach();
    }

    fn start(&self, services: &Rc<Services>, token: Zeroizing<String>, cx: &mut App) {
        if !services.is_unlocked() {
            return;
        }
        let runtime = services.sessions.borrow().runtime();
        let handler: Arc<dyn Handler> = Arc::new(ChannelHandler(self.jobs.clone()));
        match shellf_mcp::server::listen(&runtime, token, handler) {
            Ok(server) => {
                *self.server.borrow_mut() = Some(server);
                self.enabled.set(true);
                *self.error.borrow_mut() = None;
                log::info!("AI access switched on");
            }
            Err(e) => *self.error.borrow_mut() = Some(e),
        }
        self.notify(cx);
    }

    /// Switches access off: stops the pipe and denies every waiting approval.
    pub fn switch_off(&self, cx: &mut App) {
        let was = self.enabled.replace(false);
        if let Some(server) = self.server.borrow_mut().take() {
            server.stop();
        }
        self.recent.borrow_mut().clear();
        let waiting: Vec<Approval> = self.approvals.borrow_mut().drain(..).collect();
        for mut a in waiting {
            if let Some(reply) = a.reply.take() {
                let _ = reply.send(error("AI access was switched off in shellf."));
            }
        }
        if was {
            log::info!("AI access switched off");
            self.notify(cx);
        }
    }

    /// A new token: the bridge must be set up again (Settings shows the new command).
    pub fn new_token(services: &Rc<Services>, cx: &mut App) {
        let was_on = services.ai.enabled.get();
        services.ai.switch_off(cx);
        let edit = services.edit_vault(|data| *data.ai_access.token.expose_mut() = new_token(), cx);
        let services = services.clone();
        cx.spawn(async move |cx| {
            let done = edit.await;
            let _ = cx.update(|cx| {
                if done.is_ok() && was_on {
                    AiAccessService::switch_on(&services, cx);
                }
                services.ai.notify(cx);
            });
        })
        .detach();
    }

    /// "Allow and add to my commands": adds the command line to the allowed list (as a
    /// template without parameters), then runs it.
    pub fn allow_and_add(services: &Rc<Services>, id: u64, cx: &mut App) {
        let line = services
            .ai
            .approvals
            .borrow()
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.prepared.rendered.clone());
        if let Some(line) = line {
            let edit = services.edit_vault(
                move |data| {
                    let template = ai_access::literal_template(&line);
                    if !data
                        .ai_access
                        .commands
                        .iter()
                        .any(|c| c.template == template)
                    {
                        data.ai_access.commands.push(shellf_core::AiCommand::new(
                            &ai_access::name_for(&line),
                            "Added from an approval.",
                            &template,
                        ));
                    }
                },
                cx,
            );
            edit.detach();
        }
        Self::decide(services, id, true, cx);
    }

    /// The last runs, newest last: (when, machine, command line, outcome), for the
    /// activity card in the window.
    pub fn recent_runs(&self) -> Vec<(Instant, String, String, String)> {
        self.recent.borrow().clone()
    }

    /// Allow or Deny from the approval dialog.
    pub fn decide(services: &Rc<Services>, id: u64, allow: bool, cx: &mut App) {
        let approval = {
            let mut list = services.ai.approvals.borrow_mut();
            let at = list.iter().position(|a| a.id == id);
            at.map(|i| list.remove(i))
        };
        let Some(mut approval) = approval else {
            return;
        };
        services.ai.notify(cx);
        let Some(reply) = approval.reply.take() else {
            return;
        };
        if allow {
            run(services, approval.prepared, reply, cx);
        } else {
            record(
                services,
                &approval.prepared,
                "denied in shellf".to_owned(),
                cx,
            );
            let _ = reply.send(error("The user denied this run in shellf."));
        }
    }
}

/// 32 random bytes as hex, from two v4 UUIDs' random bits and the OS random source.
fn new_token() -> String {
    let mut bytes = [0u8; 32];
    if getrandom::fill(&mut bytes).is_err() {
        // Fall back to UUIDs (also from the OS random source).
        let a = uuid::Uuid::new_v4();
        let b = uuid::Uuid::new_v4();
        bytes[..16].copy_from_slice(a.as_bytes());
        bytes[16..].copy_from_slice(b.as_bytes());
    }
    let token = bytes.iter().map(|b| format!("{b:02x}")).collect();
    zeroize::Zeroize::zeroize(&mut bytes);
    token
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Answers one pipe request on the UI thread.
fn answer(
    services: &Rc<Services>,
    request: PipeRequest,
    reply: oneshot::Sender<PipeResponse>,
    cx: &mut App,
) {
    if !services.ai.enabled.get() || !services.is_unlocked() {
        let _ = reply.send(error(
            "AI access is off. Switch it on in shellf: Settings → AI access.",
        ));
        return;
    }
    match request {
        PipeRequest::Hello { .. } => {
            let _ = reply.send(PipeResponse::Ready);
        }
        PipeRequest::ListMachines => {
            let read = services.read_vault(ai_access::machines, cx);
            cx.spawn(async move |_| {
                let response = match read.await {
                    Some(machines) => PipeResponse::Machines { machines },
                    None => error("shellf is locked."),
                };
                let _ = reply.send(response);
            })
            .detach();
        }
        PipeRequest::ListCommands => {
            let read = services.read_vault(ai_access::commands, cx);
            cx.spawn(async move |_| {
                let response = match read.await {
                    Some(commands) => PipeResponse::Commands { commands },
                    None => error("shellf is locked."),
                };
                let _ = reply.send(response);
            })
            .detach();
        }
        PipeRequest::Run {
            machine,
            command,
            params,
        } => {
            let read = services.read_vault(
                move |data| {
                    (
                        ai_access::prepare(data, &machine, &command, &params),
                        data.ai_access.ask_for_allowed,
                        names_for_log(data, &machine, &command),
                    )
                },
                cx,
            );
            let services = services.clone();
            cx.spawn(async move |cx| {
                let Some((prepared, ask, (machine_name, command_name))) = read.await else {
                    let _ = reply.send(error("shellf is locked."));
                    return;
                };
                let _ = cx.update(|cx| match prepared {
                    Err(why) => {
                        record_refusal(&services, machine_name, command_name, &why, cx);
                        let _ = reply.send(error(why));
                    }
                    Ok(prepared) if ask => queue_approval(&services, prepared, reply, cx),
                    Ok(prepared) => run(&services, prepared, reply, cx),
                });
            })
            .detach();
        }
        PipeRequest::RunOther {
            machine,
            command_line,
        } => {
            let read = services.read_vault(
                move |data| {
                    let prepared = ai_access::prepare_other(data, &machine, &command_line);
                    let machine_name = names_for_log(data, &machine, "").0;
                    (prepared, machine_name)
                },
                cx,
            );
            let services = services.clone();
            cx.spawn(async move |cx| {
                let Some((prepared, machine_name)) = read.await else {
                    let _ = reply.send(error("shellf is locked."));
                    return;
                };
                let _ = cx.update(|cx| match prepared {
                    Err(why) => {
                        record_refusal(
                            &services,
                            machine_name,
                            "Other command".to_owned(),
                            &why,
                            cx,
                        );
                        let _ = reply.send(error(why));
                    }
                    // Not in the allowed list: always the user's call.
                    Ok(prepared) => queue_approval(&services, prepared, reply, cx),
                });
            })
            .detach();
        }
    }
}

/// The names a refused request is logged under (or what was asked, when unknown).
fn names_for_log(data: &shellf_core::VaultData, machine: &str, command: &str) -> (String, String) {
    let machine_name = data
        .sessions
        .iter()
        .find(|s| s.id.to_string() == machine.trim())
        .map_or_else(|| "unknown machine".to_owned(), |s| s.name.clone());
    let command_name = data
        .ai_access
        .commands
        .iter()
        .find(|c| c.id.to_string() == command.trim())
        .map_or_else(|| "unknown command".to_owned(), |c| c.name.clone());
    (machine_name, command_name)
}

fn queue_approval(
    services: &Rc<Services>,
    prepared: Prepared,
    reply: oneshot::Sender<PipeResponse>,
    cx: &mut App,
) {
    let id = services.ai.next_approval.get();
    services.ai.next_approval.set(id + 1);
    services.ai.approvals.borrow_mut().push(Approval {
        id,
        prepared,
        asked: Instant::now(),
        reply: Some(reply),
    });
    services.ai.notify(cx);
    // Unanswered: denied after the timeout.
    let weak = Rc::downgrade(services);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(APPROVAL_TIMEOUT).await;
        let _ = cx.update(|cx| {
            let Some(services) = weak.upgrade() else {
                return;
            };
            let expired = {
                let mut list = services.ai.approvals.borrow_mut();
                let at = list.iter().position(|a| a.id == id);
                at.map(|i| list.remove(i))
            };
            if let Some(mut a) = expired {
                record(
                    &services,
                    &a.prepared,
                    "not answered in time".to_owned(),
                    cx,
                );
                if let Some(reply) = a.reply.take() {
                    let _ = reply.send(error(
                        "Nobody approved this run in shellf within two minutes.",
                    ));
                }
                services.ai.notify(cx);
            }
        });
    })
    .detach();
}

/// Writes one entry to the audit log in the vault (a failed save is only logged).
fn record(services: &Rc<Services>, prepared: &Prepared, outcome: String, cx: &mut App) {
    let entry = shellf_core::AiLogEntry {
        at_unix_ms: now_ms(),
        machine: prepared.machine_name.clone(),
        command: prepared.command_name.clone(),
        rendered: prepared.rendered.clone(),
        outcome,
    };
    save_entry(services, entry, cx);
}

fn record_refusal(
    services: &Rc<Services>,
    machine: String,
    command: String,
    why: &str,
    cx: &mut App,
) {
    let entry = shellf_core::AiLogEntry {
        at_unix_ms: now_ms(),
        machine,
        command,
        rendered: String::new(),
        outcome: format!("refused: {why}"),
    };
    save_entry(services, entry, cx);
}

fn save_entry(services: &Rc<Services>, entry: shellf_core::AiLogEntry, cx: &mut App) {
    let edit = services.edit_vault(move |data| data.ai_access.record(entry), cx);
    cx.spawn(async move |_| {
        if edit.await.is_err() {
            log::warn!("an AI access log entry could not be saved");
        }
    })
    .detach();
}

/// Runs an approved command: on an open, connected session of the machine, or on a new tab
/// opened for it (so the user sees where it runs).
fn run(
    services: &Rc<Services>,
    prepared: Prepared,
    reply: oneshot::Sender<PipeResponse>,
    cx: &mut App,
) {
    let connected = connected_handle(services, prepared.machine);
    if connected.is_none() {
        services.open_saved(prepared.machine, cx);
    }
    let services = services.clone();
    cx.spawn(async move |cx| {
        // Wait for a logged-in session of that machine.
        let started = Instant::now();
        let handle = loop {
            let found = cx
                .update(|_| connected_handle(&services, prepared.machine))
                .ok()
                .flatten();
            if let Some(h) = found {
                break Some(h);
            }
            if started.elapsed() > CONNECT_TIMEOUT {
                break None;
            }
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
        };
        let Some(handle) = handle else {
            let _ = cx.update(|cx| {
                record(
                    &services,
                    &prepared,
                    "failed: could not connect".to_owned(),
                    cx,
                );
            });
            let _ = reply.send(error(
                "shellf could not connect to that machine within a minute (it may need a \
                 password or a host key confirmation in shellf).",
            ));
            return;
        };
        let runtime = cx.update(|_| services.sessions.borrow().runtime()).ok();
        let Some(runtime) = runtime else {
            return;
        };
        let wrapped = prepared.wrapped.clone();
        let task = runtime.spawn(async move {
            let mut stream = handle.open_exec(wrapped).await?;
            let mut out = Vec::new();
            let mut buf = vec![0u8; 16 * 1024];
            let read = tokio::time::timeout(RUN_TIMEOUT, async {
                loop {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            out.extend_from_slice(&buf[..n]);
                            if out.len() > ai_access::MAX_OUTPUT * 2 {
                                break;
                            }
                        }
                    }
                }
            })
            .await;
            Ok::<(Vec<u8>, bool), String>((out, read.is_err()))
        });
        let result = task
            .await
            .unwrap_or_else(|_| Err("The run stopped.".to_owned()));
        let (response, outcome) = match result {
            Ok((bytes, timed_out)) => {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let (body, status) = ai_access::split_exit_status(&text);
                let mut body = ai_access::cap_output(body);
                if timed_out {
                    body.push_str("\n[stopped: the command ran longer than 60 seconds]");
                }
                let outcome = match (status, timed_out) {
                    (_, true) => "stopped after 60 seconds".to_owned(),
                    (Some(code), _) => format!("ran, exit status {code}"),
                    (None, _) => "ran".to_owned(),
                };
                (
                    PipeResponse::Output {
                        text: body,
                        exit_status: status,
                    },
                    outcome,
                )
            }
            Err(e) => (error(e.clone()), format!("failed: {e}")),
        };
        let _ = cx.update(|cx| {
            {
                let mut recent = services.ai.recent.borrow_mut();
                recent.push((
                    Instant::now(),
                    prepared.machine_name.clone(),
                    prepared.rendered.clone(),
                    outcome.clone(),
                ));
                let extra = recent.len().saturating_sub(3);
                recent.drain(..extra);
            }
            services.ai.notify(cx);
            record(&services, &prepared, outcome, cx);
        });
        let _ = reply.send(response);
    })
    .detach();
}

/// The SSH handle of a logged-in session of saved machine `saved`, if one is open.
fn connected_handle(
    services: &Services,
    saved: shellf_core::SessionId,
) -> Option<shellf_ssh::SessionHandle> {
    let sessions = services.sessions.borrow();
    let id = sessions
        .sessions()
        .iter()
        .find(|s| s.saved_id() == Some(saved) && s.state == TabState::Connected)
        .map(|s| s.id)?;
    sessions.handle_of(id)
}

/// The command line for `claude mcp add` (shown in Settings with a Copy button): Claude
/// Code starts this same `shellf.exe` with `mcp`, which runs without a window.
pub fn setup_command(token: &str) -> String {
    let exe = std::env::current_exe()
        .map_or_else(|_| "shellf.exe".to_owned(), |p| p.display().to_string());
    format!(
        "claude mcp add --transport stdio --scope user --env SHELLF_MCP_TOKEN={token} shellf -- \"{exe}\" mcp"
    )
}

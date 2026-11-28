//! Login (spec F2 "Auth"): turns an [`AuthPlan`] into ordered steps (pure logic, unit
//! tested) and runs them against the server.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg};
use russh::{MethodKind, MethodSet};
use shellf_core::SecretString;
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use crate::session::{AuthPlan, CloseReason, Event, KbdPrompt, KeySource, Prompt};

/// How many times a password, passphrase or keyboard-interactive round may be tried.
pub(crate) const MAX_TRIES: usize = 3;

/// One thing to try, in order.
pub(crate) enum Step {
    /// Every identity of the SSH agent.
    Agent,
    /// A key file. `default` marks the `~/.ssh/id_*` files tried by [`AuthPlan::Auto`]: a
    /// missing default file is skipped silently.
    KeyFile {
        path: PathBuf,
        default: bool,
    },
    /// A key stored in the vault.
    VaultKey(SecretString),
    /// A password, saved or asked for.
    Password(Option<SecretString>),
    KeyboardInteractive,
}

impl Step {
    pub(crate) fn method(&self) -> MethodKind {
        match self {
            Self::Agent | Self::KeyFile { .. } | Self::VaultKey(_) => MethodKind::PublicKey,
            Self::Password(_) => MethodKind::Password,
            Self::KeyboardInteractive => MethodKind::KeyboardInteractive,
        }
    }

    /// Plain words for the "tried" list. Never a path, host or user.
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Agent => "SSH agent keys",
            Self::KeyFile { default: true, .. } => "default key files",
            Self::KeyFile { default: false, .. } => "key file",
            Self::VaultKey(_) => "stored key",
            Self::Password(_) => "password",
            Self::KeyboardInteractive => "keyboard-interactive",
        }
    }
}

/// The `~/.ssh` folder: `%USERPROFILE%\.ssh` on Windows. Off Windows `$HOME/.ssh`, which
/// exists only so the logic can be tested on a Linux dev box (decision 004).
pub(crate) fn user_ssh_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE");
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME");
    home.filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".ssh"))
}

/// The default key files OpenSSH tries, in its order.
pub(crate) fn default_key_files(ssh_dir: &Path) -> Vec<PathBuf> {
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|name| ssh_dir.join(name))
        .collect()
}

/// The steps for a plan, in order. `default_keys` are the files [`AuthPlan::Auto`] tries.
pub(crate) fn plan_steps(plan: AuthPlan, default_keys: Vec<PathBuf>) -> VecDeque<Step> {
    let mut steps = VecDeque::new();
    match plan {
        AuthPlan::Password(saved) => steps.push_back(Step::Password(saved)),
        AuthPlan::Key(KeySource::File(path)) => steps.push_back(Step::KeyFile {
            path,
            default: false,
        }),
        AuthPlan::Key(KeySource::Vault(text)) => steps.push_back(Step::VaultKey(text)),
        AuthPlan::Agent => steps.push_back(Step::Agent),
        AuthPlan::KeyboardInteractive => steps.push_back(Step::KeyboardInteractive),
        AuthPlan::Auto => {
            steps.push_back(Step::Agent);
            steps.extend(default_keys.into_iter().map(|path| Step::KeyFile {
                path,
                default: true,
            }));
            steps.push_back(Step::KeyboardInteractive);
            steps.push_back(Step::Password(None));
        }
    }
    steps
}

/// After a partial success (for example a key, then a one-time code), the server names the
/// methods still needed. Adds keyboard-interactive and a password prompt when the server
/// wants them and no queued step covers them yet.
pub(crate) fn add_follow_up_steps(steps: &mut VecDeque<Step>, remaining: &[MethodKind]) {
    let queued = |steps: &VecDeque<Step>, m: MethodKind| steps.iter().any(|s| s.method() == m);
    if remaining.contains(&MethodKind::KeyboardInteractive)
        && !queued(steps, MethodKind::KeyboardInteractive)
    {
        steps.push_back(Step::KeyboardInteractive);
    }
    if remaining.contains(&MethodKind::Password) && !queued(steps, MethodKind::Password) {
        steps.push_back(Step::Password(None));
    }
}

/// Which RSA signature to use: `Some(hash)` to try the key, `None` to skip it. `server` is
/// [`client::Handle::best_supported_rsa_hash`]: `Some(Some(_))` a SHA-2 hash the server
/// lists, `Some(None)` only `ssh-rsa` (SHA-1), `None` no `server-sig-algs` extension.
pub(crate) fn rsa_hash_choice(
    server: Option<Option<HashAlg>>,
    allow_legacy: bool,
) -> Option<Option<HashAlg>> {
    match server {
        Some(Some(hash)) => Some(Some(hash)),
        Some(None) | None if allow_legacy => Some(None),
        // No extension: try SHA-256, which every server with SHA-2 RSA support accepts.
        None => Some(Some(HashAlg::Sha256)),
        Some(None) => None,
    }
}

/// What was tried, and why other things could not be, for the failure message. No
/// repeats; plain words only (never a path, host or user).
#[derive(Default)]
pub(crate) struct Tried {
    methods: Vec<&'static str>,
    notes: Vec<&'static str>,
}

impl Tried {
    /// A method whose credentials were sent to the server.
    pub(crate) fn add(&mut self, what: &'static str) {
        if !self.methods.contains(&what) {
            self.methods.push(what);
        }
    }

    /// Why something could not be tried, for example "no SSH agent is running".
    pub(crate) fn note(&mut self, why: &'static str) {
        if !self.notes.contains(&why) {
            self.notes.push(why);
        }
    }

    pub(crate) fn nothing_sent(&self) -> bool {
        self.methods.is_empty()
    }

    /// One plain sentence (after "Login failed: ").
    pub(crate) fn message(&self, server_accepts: &[MethodKind]) -> String {
        let notes = self.notes.join("; ");
        let tried = match self.methods.as_slice() {
            [] if !notes.is_empty() => return format!("{notes}."),
            [] => {
                let accepts: Vec<&str> = server_accepts.iter().map(<&str>::from).collect();
                return if accepts.is_empty() {
                    "no login method could be tried.".to_owned()
                } else {
                    format!(
                        "no login method could be tried (the server accepts: {}).",
                        accepts.join(", ")
                    )
                };
            }
            [one] => format!("tried {one}; the server did not accept it"),
            many => format!(
                "tried {}; the server accepted none of them",
                many.join(", ")
            ),
        };
        if notes.is_empty() {
            format!("{tried}.")
        } else {
            format!("{tried} ({notes}).")
        }
    }
}

/// What one step did.
enum StepResult {
    Success,
    /// Tried and refused; the server's new list of methods.
    Failed {
        remaining: MethodSet,
        partial_success: bool,
    },
    /// Nothing was sent to the server (no agent, missing default key, cancelled passphrase).
    NotAttempted,
}

/// Everything a step needs besides the connection.
pub(crate) struct AuthContext<'a> {
    pub events: &'a mpsc::UnboundedSender<Event>,
    pub user: &'a str,
    pub label: &'a str,
    pub allow_legacy: bool,
    /// The longest one wait for the server may take (the connect timeout, decision 065). Only server
    /// round trips are timed, never the time the user spends on a prompt.
    pub limit: Duration,
}

impl AuthContext<'_> {
    /// Waits for one server round trip, at most [`AuthContext::limit`].
    async fn server<T>(
        &self,
        round_trip: impl Future<Output = Result<T, russh::Error>>,
    ) -> Result<T, CloseReason> {
        match tokio::time::timeout(self.limit, round_trip).await {
            Ok(result) => result.map_err(|e| network(&e)),
            Err(_) => Err(self.stalled()),
        }
    }

    fn stalled(&self) -> CloseReason {
        log::warn!("[{}] the server stopped answering during login", self.label);
        CloseReason::LoginTimeout
    }
}

/// The limit for a round trip that includes an SSH agent signature: at least
/// [`AGENT_SIGN_LIMIT`], because the agent may wait for the user's approval (decision 066).
fn agent_limit(limit: Duration) -> Duration {
    limit.max(AGENT_SIGN_LIMIT)
}

/// How long an SSH agent may take to sign, approval by the user included.
pub(crate) const AGENT_SIGN_LIMIT: Duration = Duration::from_secs(120);

/// Asks the user and waits; `None` when the reply was dropped or the app is gone.
async fn ask<T>(
    events: &mpsc::UnboundedSender<Event>,
    make: impl FnOnce(oneshot::Sender<T>) -> Prompt,
) -> Option<T> {
    let (tx, rx) = oneshot::channel();
    events.send(Event::Prompt(make(tx))).ok()?;
    rx.await.ok()
}

fn cancelled() -> CloseReason {
    CloseReason::AuthFailed("you cancelled the login.".to_owned())
}

pub(crate) fn network(e: &russh::Error) -> CloseReason {
    CloseReason::Network(crate::session::russh_error_message(e))
}

/// Runs the whole login. `Ok` once the server accepted it.
pub(crate) async fn authenticate<H: client::Handler>(
    handle: &mut client::Handle<H>,
    plan: AuthPlan,
    ctx: &AuthContext<'_>,
) -> Result<(), CloseReason> {
    let mut remaining = match ctx.server(handle.authenticate_none(ctx.user)).await? {
        client::AuthResult::Success => return Ok(()),
        client::AuthResult::Failure {
            remaining_methods, ..
        } => remaining_methods,
    };
    let default_keys = match plan {
        AuthPlan::Auto => user_ssh_dir()
            .map(|d| default_key_files(&d))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut steps = plan_steps(plan, default_keys);
    let mut tried = Tried::default();
    let mut rsa = RsaHash::default();

    while let Some(step) = steps.pop_front() {
        if !remaining.contains(&step.method()) {
            log::debug!("[{}] skipping {}: not offered", ctx.label, step.label());
            continue;
        }
        let what = step.label();
        let result = match step {
            Step::Agent => agent_step(handle, ctx, &mut rsa, &mut tried).await?,
            Step::KeyFile { path, default } => {
                key_file_step(handle, ctx, &mut rsa, &mut tried, &path, default).await?
            }
            Step::VaultKey(text) => {
                // `text` is a `SecretString`: wiped when this arm ends.
                key_text_step(
                    handle,
                    ctx,
                    &mut rsa,
                    &mut tried,
                    text.expose(),
                    what,
                    "stored key",
                )
                .await?
            }
            Step::Password(saved) => password_step(handle, ctx, &mut tried, saved).await?,
            Step::KeyboardInteractive => kbd_step(handle, ctx, &mut tried).await?,
        };
        match result {
            StepResult::Success => {
                log::info!("[{}] logged in ({what})", ctx.label);
                return Ok(());
            }
            StepResult::Failed {
                remaining: methods,
                partial_success,
            } => {
                remaining = methods;
                if partial_success {
                    log::info!("[{}] partial success, more methods needed", ctx.label);
                    add_follow_up_steps(&mut steps, &remaining);
                }
            }
            StepResult::NotAttempted => {}
        }
    }
    if handle.is_closed() {
        if tried.nothing_sent() {
            return Err(CloseReason::Network(
                "The server closed the connection.".to_owned(),
            ));
        }
        // Servers hang up after too many failed tries.
        tried.note("the server closed the connection");
    }
    Err(CloseReason::AuthFailed(tried.message(&remaining)))
}

/// Caches the server's RSA signature choice (asking can take up to a second).
#[derive(Default)]
struct RsaHash(Option<Option<Option<HashAlg>>>);

impl RsaHash {
    async fn get<H: client::Handler>(
        &mut self,
        handle: &client::Handle<H>,
        allow_legacy: bool,
    ) -> Option<Option<HashAlg>> {
        if self.0.is_none() {
            let server = handle.best_supported_rsa_hash().await.ok().flatten();
            self.0 = Some(rsa_hash_choice(server, allow_legacy));
        }
        self.0.flatten()
    }
}

fn failed(result: client::AuthResult) -> StepResult {
    match result {
        client::AuthResult::Success => StepResult::Success,
        client::AuthResult::Failure {
            remaining_methods,
            partial_success,
        } => StepResult::Failed {
            remaining: remaining_methods,
            partial_success,
        },
    }
}

type DynAgent = AgentClient<Box<dyn AgentStream + Send + Unpin + 'static>>;

/// The Windows OpenSSH agent's named pipe, then Pageant.
#[cfg(windows)]
async fn connect_agent() -> Option<DynAgent> {
    match AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
        Ok(agent) => return Some(agent.dynamic()),
        Err(_) => log::debug!("Windows OpenSSH agent not available"),
    }
    match AgentClient::connect_pageant().await {
        Ok(agent) => Some(agent.dynamic()),
        Err(_) => {
            log::debug!("Pageant not available");
            None
        }
    }
}

/// Off Windows (tests only, decision 004): the `SSH_AUTH_SOCK` socket.
#[cfg(not(windows))]
async fn connect_agent() -> Option<DynAgent> {
    match AgentClient::connect_env().await {
        Ok(agent) => Some(agent.dynamic()),
        Err(_) => {
            log::debug!("no SSH agent socket");
            None
        }
    }
}

async fn agent_step<H: client::Handler>(
    handle: &mut client::Handle<H>,
    ctx: &AuthContext<'_>,
    rsa: &mut RsaHash,
    tried: &mut Tried,
) -> Result<StepResult, CloseReason> {
    let Some(mut agent) = connect_agent().await else {
        tried.note("no SSH agent is running");
        return Ok(StepResult::NotAttempted);
    };
    if let Some(binding) = handle.agent_session_binding()
        && agent.bind_session(binding, false).await.is_err()
    {
        log::debug!("[{}] agent did not accept session binding", ctx.label);
    }
    let identities = match agent.request_identities().await {
        Ok(ids) => ids,
        Err(_) => {
            log::warn!("[{}] could not list the agent's keys", ctx.label);
            tried.note("the SSH agent did not answer");
            return Ok(StepResult::NotAttempted);
        }
    };
    if identities.is_empty() {
        tried.note("the SSH agent has no keys");
    }
    let mut last = StepResult::NotAttempted;
    for identity in identities {
        let AgentIdentity::PublicKey { key, .. } = identity else {
            continue; // Certificates are not supported yet.
        };
        let hash = if key.algorithm().is_rsa() {
            match rsa.get(handle, ctx.allow_legacy).await {
                Some(hash) => hash,
                None => {
                    tried.note(RSA_SHA1_ONLY);
                    continue;
                }
            }
        } else {
            None
        };
        tried.add("SSH agent keys");
        // The agent may wait for the user's approval (Windows Hello, 1Password): this round
        // trip gets a longer limit (decision 066).
        let signed = tokio::time::timeout(
            agent_limit(ctx.limit),
            handle.authenticate_publickey_with(ctx.user, key, hash, &mut agent),
        )
        .await
        .map_err(|_| ctx.stalled())?;
        match signed {
            Ok(result) => match failed(result) {
                StepResult::Failed {
                    partial_success: false,
                    remaining,
                } => {
                    let still = remaining.contains(&MethodKind::PublicKey);
                    last = StepResult::Failed {
                        remaining,
                        partial_success: false,
                    };
                    if !still {
                        break;
                    }
                }
                done => return Ok(done),
            },
            Err(_) => log::debug!("[{}] the agent did not sign", ctx.label),
        }
    }
    Ok(last)
}

/// Is this key text encrypted? (OpenSSH, PKCS#8, PEM and PuTTY formats.)
fn looks_encrypted(text: &str, error: &russh::keys::Error) -> bool {
    matches!(error, russh::keys::Error::KeyIsEncrypted)
        || text.contains("-----BEGIN ENCRYPTED PRIVATE KEY-----")
        || text.contains("Proc-Type: 4,ENCRYPTED")
        || text
            .lines()
            .any(|l| l.starts_with("Encryption:") && !l.trim_end().ends_with("none"))
}

const RSA_SHA1_ONLY: &str =
    "the server accepts RSA keys only with old SHA-1 signatures, which need \"allow legacy\"";

/// Decodes key text, asking for the passphrase when it is encrypted. `Err` says in plain
/// words why the key cannot be used (the key is then skipped).
async fn decode_key(
    text: &str,
    ctx: &AuthContext<'_>,
    name: &str,
) -> Result<PrivateKey, &'static str> {
    let error = match russh::keys::decode_secret_key(text, None) {
        Ok(key) => return Ok(key),
        Err(e) => e,
    };
    if !looks_encrypted(text, &error) {
        log::warn!("[{}] a private key could not be read", ctx.label);
        return Err("a private key could not be read");
    }
    for attempt in 0..MAX_TRIES {
        let reply = ask(ctx.events, |reply| Prompt::KeyPassphrase {
            key: name.to_owned(),
            retry: attempt > 0,
            reply,
        })
        .await
        .flatten();
        let Some(passphrase) = reply else {
            return Err("no passphrase was entered for a key");
        };
        if let Ok(key) = russh::keys::decode_secret_key(text, Some(passphrase.expose())) {
            return Ok(key);
        }
        log::info!("[{}] wrong key passphrase", ctx.label);
    }
    Err("the key passphrase was wrong")
}

async fn key_file_step<H: client::Handler>(
    handle: &mut client::Handle<H>,
    ctx: &AuthContext<'_>,
    rsa: &mut RsaHash,
    tried: &mut Tried,
    path: &Path,
    default: bool,
) -> Result<StepResult, CloseReason> {
    let what = if default {
        "default key files"
    } else {
        "key file"
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => Zeroizing::new(text),
        // A missing default key file is normal: most people have one or two of them.
        Err(e) if default && e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StepResult::NotAttempted);
        }
        Err(_) => {
            log::warn!("[{}] a key file could not be read", ctx.label);
            tried.note("a key file could not be read");
            return Ok(StepResult::NotAttempted);
        }
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "key file".to_owned());
    key_text_step(handle, ctx, rsa, tried, &text, what, &name).await
}

async fn key_text_step<H: client::Handler>(
    handle: &mut client::Handle<H>,
    ctx: &AuthContext<'_>,
    rsa: &mut RsaHash,
    tried: &mut Tried,
    text: &str,
    what: &'static str,
    name: &str,
) -> Result<StepResult, CloseReason> {
    let key = match decode_key(text, ctx, name).await {
        Ok(key) => key,
        Err(why) => {
            tried.note(why);
            return Ok(StepResult::NotAttempted);
        }
    };
    let hash = if key.algorithm().is_rsa() {
        match rsa.get(handle, ctx.allow_legacy).await {
            Some(hash) => hash,
            None => {
                log::info!("[{}] server only accepts SHA-1 RSA signatures", ctx.label);
                tried.note(RSA_SHA1_ONLY);
                return Ok(StepResult::NotAttempted);
            }
        }
    } else {
        None
    };
    tried.add(what);
    let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
    let result = ctx
        .server(handle.authenticate_publickey(ctx.user, key))
        .await?;
    Ok(failed(result))
}

async fn password_step<H: client::Handler>(
    handle: &mut client::Handle<H>,
    ctx: &AuthContext<'_>,
    tried: &mut Tried,
    mut saved: Option<SecretString>,
) -> Result<StepResult, CloseReason> {
    let mut last = StepResult::NotAttempted;
    // True while the last wrong password was the saved one.
    let mut saved_rejected = false;
    for attempt in 0..MAX_TRIES {
        let password = match saved.take() {
            Some(p) => {
                saved_rejected = true;
                p
            }
            None => ask(ctx.events, |reply| Prompt::Password {
                user: ctx.user.to_owned(),
                retry: attempt > 0,
                saved_rejected: std::mem::take(&mut saved_rejected),
                reply,
            })
            .await
            .flatten()
            .ok_or_else(cancelled)?,
        };
        tried.add("password");
        // russh takes its own copy of the password; ours is wiped when `password` drops.
        let result = ctx
            .server(handle.authenticate_password(ctx.user, password.expose().clone()))
            .await?;
        drop(password);
        match failed(result) {
            StepResult::Failed {
                remaining,
                partial_success: false,
            } => {
                let again = remaining.contains(&MethodKind::Password) && !handle.is_closed();
                last = StepResult::Failed {
                    remaining,
                    partial_success: false,
                };
                if !again {
                    break;
                }
            }
            done => return Ok(done),
        }
    }
    Ok(last)
}

async fn kbd_step<H: client::Handler>(
    handle: &mut client::Handle<H>,
    ctx: &AuthContext<'_>,
    tried: &mut Tried,
) -> Result<StepResult, CloseReason> {
    let mut last = StepResult::NotAttempted;
    for _round in 0..MAX_TRIES {
        tried.add("keyboard-interactive");
        let mut response = ctx
            .server(handle.authenticate_keyboard_interactive_start(ctx.user, None::<String>))
            .await?;
        loop {
            match response {
                KeyboardInteractiveAuthResponse::Success => return Ok(StepResult::Success),
                KeyboardInteractiveAuthResponse::Failure {
                    remaining_methods,
                    partial_success,
                } => {
                    if partial_success {
                        return Ok(StepResult::Failed {
                            remaining: remaining_methods,
                            partial_success,
                        });
                    }
                    last = StepResult::Failed {
                        remaining: remaining_methods,
                        partial_success,
                    };
                    break;
                }
                KeyboardInteractiveAuthResponse::InfoRequest {
                    name,
                    instructions,
                    prompts,
                } => {
                    let answers: Vec<String> = if prompts.is_empty() {
                        Vec::new()
                    } else {
                        let prompts = prompts
                            .into_iter()
                            .map(|p| KbdPrompt {
                                text: p.prompt,
                                echo: p.echo,
                            })
                            .collect();
                        let replies = ask(ctx.events, |reply| Prompt::KeyboardInteractive {
                            name,
                            instructions,
                            prompts,
                            reply,
                        })
                        .await
                        .flatten()
                        .ok_or_else(cancelled)?;
                        // russh takes its own copies; ours are wiped when `replies` drops.
                        replies.iter().map(|r| r.expose().clone()).collect()
                    };
                    response = ctx
                        .server(handle.authenticate_keyboard_interactive_respond(answers))
                        .await?;
                }
            }
        }
        let again = match &last {
            StepResult::Failed { remaining, .. } => {
                remaining.contains(&MethodKind::KeyboardInteractive) && !handle.is_closed()
            }
            _ => false,
        };
        if !again {
            break;
        }
    }
    Ok(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_signature_gets_at_least_two_minutes() {
        assert_eq!(
            agent_limit(Duration::from_secs(15)),
            Duration::from_secs(120)
        );
        assert_eq!(
            agent_limit(Duration::from_secs(300)),
            Duration::from_secs(300)
        );
    }

    fn kinds(steps: &VecDeque<Step>) -> Vec<&'static str> {
        steps
            .iter()
            .map(|s| match s {
                Step::Agent => "agent",
                Step::KeyFile { default: true, .. } => "default-key",
                Step::KeyFile { default: false, .. } => "key-file",
                Step::VaultKey(_) => "vault-key",
                Step::Password(Some(_)) => "saved-password",
                Step::Password(None) => "password-prompt",
                Step::KeyboardInteractive => "kbd",
            })
            .collect()
    }

    #[test]
    fn auto_follows_openssh_order() {
        let keys = default_key_files(Path::new("/h/.ssh"));
        let steps = plan_steps(AuthPlan::Auto, keys);
        assert_eq!(
            kinds(&steps),
            [
                "agent",
                "default-key",
                "default-key",
                "default-key",
                "kbd",
                "password-prompt"
            ]
        );
        let names: Vec<String> = steps
            .iter()
            .filter_map(|s| match s {
                Step::KeyFile { path, .. } => {
                    Some(path.file_name().unwrap().to_string_lossy().into_owned())
                }
                _ => None,
            })
            .collect();
        assert_eq!(names, ["id_ed25519", "id_ecdsa", "id_rsa"]);
    }

    #[test]
    fn default_key_files_live_in_the_ssh_dir() {
        let dir = Path::new("/x/.ssh");
        assert!(
            default_key_files(dir)
                .iter()
                .all(|p| p.parent() == Some(dir))
        );
    }

    #[test]
    fn single_method_plans_have_one_step() {
        assert_eq!(
            kinds(&plan_steps(AuthPlan::Password(None), vec![])),
            ["password-prompt"]
        );
        assert_eq!(
            kinds(&plan_steps(
                AuthPlan::Password(Some(SecretString::from("x"))),
                vec![]
            )),
            ["saved-password"]
        );
        assert_eq!(
            kinds(&plan_steps(
                AuthPlan::Key(KeySource::File("/k".into())),
                vec![]
            )),
            ["key-file"]
        );
        assert_eq!(
            kinds(&plan_steps(
                AuthPlan::Key(KeySource::Vault(SecretString::from("k"))),
                vec![]
            )),
            ["vault-key"]
        );
        assert_eq!(kinds(&plan_steps(AuthPlan::Agent, vec![])), ["agent"]);
        assert_eq!(
            kinds(&plan_steps(AuthPlan::KeyboardInteractive, vec![])),
            ["kbd"]
        );
        // Default keys are only for Auto.
        assert_eq!(
            kinds(&plan_steps(AuthPlan::Agent, vec!["/h/.ssh/id_rsa".into()])),
            ["agent"]
        );
    }

    #[test]
    fn partial_success_adds_the_methods_still_needed() {
        let mut steps = plan_steps(AuthPlan::Key(KeySource::File("/k".into())), vec![]);
        steps.pop_front();
        add_follow_up_steps(
            &mut steps,
            &[MethodKind::KeyboardInteractive, MethodKind::Password],
        );
        assert_eq!(kinds(&steps), ["kbd", "password-prompt"]);

        let mut steps = VecDeque::new();
        add_follow_up_steps(&mut steps, &[MethodKind::Password]);
        assert_eq!(kinds(&steps), ["password-prompt"]);
    }

    #[test]
    fn partial_success_does_not_duplicate_queued_steps() {
        let mut steps = plan_steps(AuthPlan::Auto, vec![]);
        steps.pop_front(); // agent done
        add_follow_up_steps(
            &mut steps,
            &[MethodKind::KeyboardInteractive, MethodKind::Password],
        );
        assert_eq!(kinds(&steps), ["kbd", "password-prompt"]);
    }

    #[test]
    fn step_methods() {
        assert_eq!(Step::Agent.method(), MethodKind::PublicKey);
        assert_eq!(Step::Password(None).method(), MethodKind::Password);
        assert_eq!(
            Step::KeyboardInteractive.method(),
            MethodKind::KeyboardInteractive
        );
    }

    #[test]
    fn rsa_uses_sha2_and_never_sha1_unless_legacy() {
        assert_eq!(
            rsa_hash_choice(Some(Some(HashAlg::Sha512)), false),
            Some(Some(HashAlg::Sha512))
        );
        assert_eq!(
            rsa_hash_choice(Some(Some(HashAlg::Sha256)), false),
            Some(Some(HashAlg::Sha256))
        );
        assert_eq!(rsa_hash_choice(None, false), Some(Some(HashAlg::Sha256)));
        assert_eq!(rsa_hash_choice(Some(None), false), None);
        assert_eq!(rsa_hash_choice(Some(None), true), Some(None));
        assert_eq!(rsa_hash_choice(None, true), Some(None));
        assert_eq!(
            rsa_hash_choice(Some(Some(HashAlg::Sha512)), true),
            Some(Some(HashAlg::Sha512))
        );
    }

    #[test]
    fn failure_message_names_the_methods_tried() {
        let mut tried = Tried::default();
        tried.add("SSH agent keys");
        tried.add("password");
        tried.add("password");
        assert_eq!(
            tried.message(&[]),
            "tried SSH agent keys, password; the server accepted none of them."
        );
        tried.note("no passphrase was entered for a key");
        assert_eq!(
            tried.message(&[]),
            "tried SSH agent keys, password; the server accepted none of them \
             (no passphrase was entered for a key)."
        );

        let mut one = Tried::default();
        one.add("key file");
        assert_eq!(
            one.message(&[]),
            "tried key file; the server did not accept it."
        );

        let none = Tried::default();
        assert!(none.nothing_sent());
        assert_eq!(
            none.message(&[MethodKind::PublicKey, MethodKind::Password]),
            "no login method could be tried (the server accepts: publickey, password)."
        );
        assert_eq!(none.message(&[]), "no login method could be tried.");

        let mut noted = Tried::default();
        noted.note("no SSH agent is running");
        noted.note("no SSH agent is running");
        assert_eq!(
            noted.message(&[MethodKind::Password]),
            "no SSH agent is running."
        );
    }

    #[test]
    fn encrypted_key_detection() {
        let err = russh::keys::Error::CouldNotReadKey;
        assert!(looks_encrypted("x", &russh::keys::Error::KeyIsEncrypted));
        assert!(looks_encrypted(
            "-----BEGIN ENCRYPTED PRIVATE KEY-----\n",
            &err
        ));
        assert!(looks_encrypted(
            "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\n",
            &err
        ));
        assert!(looks_encrypted(
            "PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: aes256-cbc\n",
            &err
        ));
        assert!(!looks_encrypted(
            "PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: none\n",
            &err
        ));
        assert!(!looks_encrypted("garbage", &err));
    }
}

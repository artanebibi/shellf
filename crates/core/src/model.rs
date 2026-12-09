//! The data model that lives inside the encrypted vault.
//!
//! Everything in [`VaultData`] is machine data, so it only ever touches disk encrypted
//! (hard rule 5). The model is meant to grow milestone by milestone: new fields get
//! `#[serde(default)]` so older vaults still open, and [`SCHEMA_VERSION`] is bumped only
//! when a change needs a real migration.
//!
//! `Debug` output of these types shows ids and counts only, never hosts, users, names or
//! locations, so an accidental `{:?}` in a log line cannot leak machine data.
//!
//! Every model type implements [`Zeroize`], so the vault can wipe the decrypted model when
//! it locks (threading rule 7). Random ids are not machine data and are skipped.
//!
//! Serde rule for this module: no internally tagged or untagged enums and no
//! `#[serde(flatten)]`. Those make serde buffer values in its own private copies, which are
//! never wiped, and some of the values here are secrets.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::highlight::{HighlightChoice, HighlightSet};
use crate::secret::SecretString;

/// Version of the data model stored in the vault body. The vault refuses to open a body
/// with a newer version than this, so an old build can never silently drop new fields.
pub const SCHEMA_VERSION: u32 = 1;

/// Errors from building model values out of user input.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    /// A country code must be exactly two letters, such as `DE`.
    #[error("a country code must be two letters, such as DE or US")]
    InvalidCountryCode,
    #[error("a colour must look like #1e90ff")]
    InvalidColor,
}

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            /// A new random id.
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

id_type!(
    /// Stable id of a folder. Renames and moves never change it.
    FolderId
);
id_type!(
    /// Stable id of a saved session. Renames and moves never change it.
    SessionId
);
id_type!(
    /// Stable id of a private key stored in the vault.
    KeyId
);
id_type!(
    /// Stable id of a saved macro (spec F8).
    MacroId
);
id_type!(
    /// Stable id of a command the AI may run (AI access, decision 195).
    AiCommandId
);

/// Everything about the user's machines. The whole structure is encrypted on disk.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct VaultData {
    pub folders: Vec<Folder>,
    pub sessions: Vec<Session>,
    pub keys: Vec<StoredKey>,
    pub known_hosts: Vec<KnownHost>,
    /// The user's own keyword highlight sets (spec F12), in priority order.
    pub highlight_sets: Vec<HighlightSet>,
    /// Saved tunnels (spec F7).
    pub tunnels: Vec<Tunnel>,
    /// Recently opened saved sessions, newest first (home screen, decision 142). Kept here
    /// because when a machine was used is machine data.
    pub recent: Vec<RecentOpen>,
    /// Commands typed in shellf, per saved session, for autocomplete (decision 161).
    pub command_history: Vec<CommandHistory>,
    /// Saved macros (spec F8). Machine data: they can hold typed passwords.
    pub macros: Vec<Macro>,
    /// What a local AI agent may do through shellf's MCP bridge (decision 195).
    pub ai_access: AiAccess,
}

/// How many AI runs the audit log keeps (oldest drop off).
pub const MAX_AI_LOG: usize = 500;

/// AI access (decision 195): the machines and pre-defined commands a local AI agent (such
/// as Claude Code through `shellf.exe mcp`) may use. Whether access is switched on is not
/// stored: it starts off after every unlock.
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct AiAccess {
    /// Saved sessions the AI may run commands on.
    #[zeroize(skip)]
    pub machines: Vec<SessionId>,
    /// The only commands it may run, as templates with checked parameters.
    pub commands: Vec<AiCommand>,
    /// Ask in shellf before an allowed command runs too (off by default: allowed commands
    /// run at once). Not machine data.
    #[zeroize(skip)]
    pub ask_for_allowed: bool,
    /// The AI may propose other command lines; each one waits for Allow or Deny in shellf
    /// (on by default). Not machine data.
    #[zeroize(skip)]
    pub allow_other: bool,
    /// The secret the bridge must present; empty until access is first switched on.
    pub token: SecretString,
    /// What was asked and what happened, newest last.
    pub log: Vec<AiLogEntry>,
}

impl Default for AiAccess {
    fn default() -> Self {
        Self {
            machines: Vec::new(),
            commands: Vec::new(),
            ask_for_allowed: false,
            allow_other: true,
            token: SecretString::default(),
            log: Vec::new(),
        }
    }
}

impl fmt::Debug for AiAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiAccess")
            .field("machines", &self.machines.len())
            .field("commands", &self.commands.len())
            .field("ask_for_allowed", &self.ask_for_allowed)
            .field("allow_other", &self.allow_other)
            .field("token", &"[masked]")
            .field("log", &self.log.len())
            .finish()
    }
}

impl AiAccess {
    /// Adds a log entry, dropping the oldest beyond [`MAX_AI_LOG`].
    pub fn record(&mut self, entry: AiLogEntry) {
        self.log.push(entry);
        if self.log.len() > MAX_AI_LOG {
            let extra = self.log.len() - MAX_AI_LOG;
            for mut old in self.log.drain(..extra) {
                old.zeroize();
            }
        }
    }
}

/// One command the AI may run: a template such as `systemctl status {service} --no-pager`
/// whose `{placeholders}` the AI fills in (checked and quoted before they run).
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
pub struct AiCommand {
    #[zeroize(skip)]
    pub id: AiCommandId,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub template: String,
}

impl fmt::Debug for AiCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiCommand")
            .field("id", &self.id)
            .field("template", &"[masked]")
            .finish_non_exhaustive()
    }
}

impl AiCommand {
    pub fn new(name: &str, description: &str, template: &str) -> Self {
        Self {
            id: AiCommandId::new(),
            name: name.to_owned(),
            description: description.to_owned(),
            template: template.to_owned(),
        }
    }

    /// A starter set of read-only commands for Linux machines.
    pub fn examples() -> Vec<Self> {
        vec![
            Self::new(
                "Uptime and load",
                "How long the machine is up and its load.",
                "uptime",
            ),
            Self::new(
                "Disk space",
                "Free space on every mounted file system.",
                "df -h",
            ),
            Self::new("Memory", "Used and free memory in MB.", "free -m"),
            Self::new(
                "Top processes",
                "The 15 processes using the most CPU.",
                "ps aux --sort=-%cpu | head -n 16",
            ),
            Self::new(
                "Service status",
                "The state of one systemd service.",
                "systemctl status {service} --no-pager",
            ),
            Self::new(
                "Service log",
                "The last lines of one systemd service's log.",
                "journalctl -u {service} -n {lines:number} --no-pager",
            ),
            Self::new(
                "List a folder",
                "The files in one folder.",
                "ls -la {path:path}",
            ),
        ]
    }
}

/// One AI request in the audit log (machine data: only ever in the vault).
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
pub struct AiLogEntry {
    /// When it was asked (Unix time in milliseconds).
    pub at_unix_ms: u64,
    pub machine: String,
    pub command: String,
    /// The command line as it was to run (empty when it was refused before that).
    #[serde(default)]
    pub rendered: String,
    /// What happened: "ran, exit status 0", "denied in shellf", "refused: …".
    pub outcome: String,
}

impl fmt::Debug for AiLogEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiLogEntry")
            .field("at_unix_ms", &self.at_unix_ms)
            .finish_non_exhaustive()
    }
}

/// A saved macro (spec F8): keys and text written in the macro language of
/// [`crate::macros`]. Never logged: the text may hold a typed password.
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
pub struct Macro {
    #[zeroize(skip)]
    pub id: MacroId,
    pub name: String,
    #[serde(default)]
    pub text: String,
}

impl fmt::Debug for Macro {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Macro")
            .field("id", &self.id)
            .field("name", &"[masked]")
            .field("text", &"[masked]")
            .finish()
    }
}

/// The commands typed in one saved session (machine data: only ever in the vault).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize, Zeroize)]
pub struct CommandHistory {
    #[zeroize(skip)]
    pub session: SessionId,
    pub history: shellf_complete::History,
}

/// A saved session and when it was last opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub struct RecentOpen {
    #[zeroize(skip)]
    pub session: SessionId,
    /// Seconds since 1970 (UTC).
    pub at: u64,
}

impl VaultData {
    /// How many recently opened sessions are remembered.
    pub const RECENT_MAX: usize = 12;

    /// The command history of saved session `session`, if any.
    pub fn command_history(&self, session: SessionId) -> Option<&shellf_complete::History> {
        self.command_history
            .iter()
            .find(|h| h.session == session)
            .map(|h| &h.history)
    }

    /// Records a command run in saved session `session`. Histories of sessions that no
    /// longer exist are dropped on the way. False if `session` is not saved.
    pub fn record_command(&mut self, session: SessionId, line: &str) -> bool {
        let sessions = &self.sessions;
        self.command_history
            .retain(|h| sessions.iter().any(|s| s.id == h.session));
        if !self.sessions.iter().any(|s| s.id == session) {
            return false;
        }
        let index = match self
            .command_history
            .iter()
            .position(|h| h.session == session)
        {
            Some(i) => i,
            None => {
                self.command_history.push(CommandHistory {
                    session,
                    history: shellf_complete::History::new(),
                });
                self.command_history.len() - 1
            }
        };
        self.command_history[index].history.record(line);
        true
    }

    /// Notes that `session` was opened at `at` (seconds since 1970).
    pub fn note_opened(&mut self, session: SessionId, at: u64) {
        self.recent.retain(|r| r.session != session);
        self.recent.insert(0, RecentOpen { session, at });
        self.recent.truncate(Self::RECENT_MAX);
    }
}

impl fmt::Debug for VaultData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultData")
            .field("folders", &self.folders.len())
            .field("sessions", &self.sessions.len())
            .field("keys", &self.keys.len())
            .field("known_hosts", &self.known_hosts.len())
            .field("highlight_sets", &self.highlight_sets.len())
            .field("tunnels", &self.tunnels.len())
            .field("recent", &self.recent.len())
            .field("command_history", &self.command_history.len())
            .field("macros", &self.macros.len())
            .field("ai_access", &self.ai_access)
            .finish()
    }
}

/// A folder in the sessions sidebar. Folders nest through `parent`.
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
pub struct Folder {
    #[zeroize(skip)]
    pub id: FolderId,
    pub name: String,
    #[serde(default)]
    #[zeroize(skip)]
    pub parent: Option<FolderId>,
    /// Theme for every session in this folder and its subfolders, unless a session or a
    /// nearer folder sets its own (spec F11). `None` inherits.
    #[serde(default)]
    pub theme: Option<String>,
    /// Coloured tab border for sessions in this folder (spec F11), inherited like `theme`.
    #[serde(default)]
    #[zeroize(skip)]
    pub tab_color: Option<RgbColor>,
    /// Shown closed in the sidebar.
    #[serde(default)]
    pub collapsed: bool,
    /// Highlight sets switched on or off for this folder and its subfolders (spec F12),
    /// inherited like `theme`.
    #[serde(default)]
    pub highlight: HighlightChoice,
}

impl Folder {
    /// A new, open folder with no theme of its own.
    pub fn new(name: impl Into<String>, parent: Option<FolderId>) -> Self {
        Self {
            id: FolderId::new(),
            name: name.into(),
            parent,
            theme: None,
            tab_color: None,
            collapsed: false,
            highlight: HighlightChoice::default(),
        }
    }
}

impl fmt::Debug for Folder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Folder")
            .field("id", &self.id)
            .field("parent", &self.parent)
            .finish_non_exhaustive()
    }
}

/// A saved SSH session (spec F1/F2). Only host, user and country are needed for a new one.
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
pub struct Session {
    #[zeroize(skip)]
    pub id: SessionId,
    #[serde(default)]
    #[zeroize(skip)]
    pub folder: Option<FolderId>,
    pub name: String,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub user: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub location: Location,
    pub auth: Auth,
    /// Sidebar icon: the name of one of the app's built-in icons. `None` = the default.
    #[serde(default)]
    pub icon: Option<String>,
    /// Sidebar colour of the session (spec F1). `None` = the default.
    #[serde(default)]
    #[zeroize(skip)]
    pub color: Option<RgbColor>,
    /// Spec F2 "Connection" (jump hosts and proxies join in M4).
    #[serde(default)]
    pub connection: ConnectionOptions,
    /// Spec F2 "On login" (the start-up macro joins in M6).
    #[serde(default)]
    pub on_login: OnLogin,
    /// Spec F2 "Look" (highlight rule sets join in M3).
    #[serde(default)]
    pub look: Look,
    /// Spec F2 "Keys".
    #[serde(default)]
    pub keys: KeyOptions,
    /// Jump hosts and proxy (spec F2 "Connection").
    #[serde(default)]
    pub network: NetworkOptions,
    /// File panel (spec F2 "Files").
    #[serde(default)]
    pub files: FileOptions,
    /// Status checks (spec F2 "Status", F14). Off unless the user turns them on (hard rule 4).
    #[serde(default)]
    pub status: StatusOptions,
}

impl Session {
    /// A new session with every optional setting at its default. The name defaults to the
    /// host when empty.
    pub fn new(
        name: impl Into<String>,
        host: impl Into<String>,
        user: impl Into<String>,
        location: Location,
        auth: Auth,
    ) -> Self {
        let host = host.into();
        let mut name = name.into();
        if name.trim().is_empty() {
            name = host.clone();
        }
        Self {
            id: SessionId::new(),
            folder: None,
            name,
            host,
            port: default_ssh_port(),
            user: user.into(),
            tags: Vec::new(),
            location,
            auth,
            icon: None,
            color: None,
            connection: ConnectionOptions::default(),
            on_login: OnLogin::default(),
            look: Look::default(),
            keys: KeyOptions::default(),
            network: NetworkOptions::default(),
            files: FileOptions::default(),
            status: StatusOptions::default(),
        }
    }
}

/// A colour such as a session colour or a tab border, stored as `"#rrggbb"`. No machine data.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Zeroize)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// `0xRRGGBB`.
    pub const fn from_u32(v: u32) -> Self {
        Self::new((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    pub const fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }

    /// Reads `#rrggbb`, `rrggbb`, `#rgb` or `rgb` (any case).
    pub fn parse_hex(text: &str) -> Result<Self, ModelError> {
        let hex = text.trim();
        let hex = hex.strip_prefix('#').unwrap_or(hex);
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ModelError::InvalidColor);
        }
        let v = u32::from_str_radix(hex, 16).map_err(|_| ModelError::InvalidColor)?;
        match hex.len() {
            6 => Ok(Self::from_u32(v)),
            3 => {
                let (r, g, b) = ((v >> 8) & 0xf, (v >> 4) & 0xf, v & 0xf);
                Ok(Self::new((r * 17) as u8, (g * 17) as u8, (b * 17) as u8))
            }
            _ => Err(ModelError::InvalidColor),
        }
    }

    /// `#rrggbb`, lower case.
    pub fn to_hex(self) -> String {
        format!("#{:06x}", self.to_u32())
    }
}

impl Serialize for RgbColor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for RgbColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse_hex(&text).map_err(serde::de::Error::custom)
    }
}

/// Spec F2 "Connection". `None` means the app default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct ConnectionOptions {
    /// Seconds for TCP connect plus key exchange; `None` = 15.
    pub connect_timeout_secs: Option<u32>,
    /// Seconds between keepalives; `None` = 30, `Some(0)` = off.
    pub keepalive_secs: Option<u32>,
    /// Ask the server for zlib compression.
    pub compression: bool,
    /// Also offer older algorithms (the connect form's legacy switch from M1).
    pub allow_legacy: bool,
}

/// Spec F2 "On login".
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct OnLogin {
    /// Run this command instead of the login shell. Machine data: never logged.
    pub command: Option<String>,
    /// After the command ends, open a login shell on the same connection instead of
    /// ending the session.
    pub stay_open: bool,
    /// Remote environment variables, sent before the shell or command starts (servers
    /// ignore names their `AcceptEnv` does not allow).
    pub env: Vec<EnvVar>,
    /// Macro to run once the shell is ready (spec F8). A deleted macro is ignored.
    #[zeroize(skip)]
    pub start_macro: Option<MacroId>,
}

impl fmt::Debug for OnLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OnLogin")
            .field("command", &self.command.as_ref().map(|_| "[masked]"))
            .field("stay_open", &self.stay_open)
            .field("env", &self.env.len())
            .field("start_macro", &self.start_macro.is_some())
            .finish()
    }
}

/// One remote environment variable. Machine data: `Debug` hides it.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub struct EnvVar {
    pub name: String,
    pub value: String,
}

impl fmt::Debug for EnvVar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EnvVar([masked])")
    }
}

/// Spec F2 "Look". Every field `None` = inherit (folder, then the app settings).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct Look {
    /// Theme name (spec F11); `None` inherits from the folders, then Settings.
    pub theme: Option<String>,
    /// Coloured tab border; `None` inherits from the folders.
    #[zeroize(skip)]
    pub tab_color: Option<RgbColor>,
    /// Terminal font size in points.
    pub font_size: Option<f32>,
    #[zeroize(skip)]
    pub cursor: Option<CursorStyle>,
    pub scrollback_lines: Option<u32>,
    /// Highlight sets switched on or off for this session (spec F12). In a resolved look
    /// it also holds the folders' choices, the session's own winning.
    pub highlight: HighlightChoice,
}

/// The cursor shape a session starts with (programs can still change it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CursorStyle {
    Block,
    Bar,
    Underline,
}

/// Spec F2 "Connection": how the session reaches its server.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct NetworkOptions {
    /// Jump hosts, first one first (like OpenSSH's `ProxyJump`): saved sessions by id, so
    /// renames never break them. Each hop uses its own saved login and host key check.
    #[zeroize(skip)]
    pub jump: Vec<SessionId>,
    /// A proxy for the first hop.
    pub proxy: Option<ProxySettings>,
}

impl fmt::Debug for NetworkOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NetworkOptions")
            .field("jump", &self.jump.len())
            .field("proxy", &self.proxy.is_some())
            .finish()
    }
}

/// Which proxy protocol.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyType {
    #[default]
    Http,
    Socks4,
    Socks5,
}

/// An HTTP, SOCKS4 or SOCKS5 proxy (address and login are machine data; the password is a
/// secret).
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
pub struct ProxySettings {
    #[serde(default)]
    pub kind: ProxyType,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub password: Option<SecretString>,
}

impl fmt::Debug for ProxySettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxySettings")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// Spec F2 "Files" and F6.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct FileOptions {
    pub panel: FilePanel,
    /// The file panel follows `cd` in the shell.
    pub follow_cwd: bool,
}

impl Default for FileOptions {
    fn default() -> Self {
        Self {
            panel: FilePanel::Sftp,
            follow_cwd: true,
        }
    }
}

/// Status checks for one session (spec F14). Off by default: a check is network traffic,
/// so only checks the user turns on run (hard rule 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct StatusOptions {
    pub enabled: bool,
    /// Seconds between checks; at least [`StatusOptions::MIN_INTERVAL`].
    pub interval_secs: u32,
    pub method: StatusMethod,
}

impl StatusOptions {
    /// Spec F14: default interval 60 seconds, minimum 10.
    pub const DEFAULT_INTERVAL: u32 = 60;
    pub const MIN_INTERVAL: u32 = 10;
    /// The longest interval the form accepts (one day).
    pub const MAX_INTERVAL: u32 = 86_400;

    /// The interval, clamped to the allowed range.
    pub fn interval(&self) -> u32 {
        self.interval_secs
            .clamp(Self::MIN_INTERVAL, Self::MAX_INTERVAL)
    }
}

impl Default for StatusOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_secs: Self::DEFAULT_INTERVAL,
            method: StatusMethod::Both,
        }
    }
}

/// How a machine is checked (spec F14).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
#[serde(rename_all = "kebab-case")]
pub enum StatusMethod {
    /// ICMP echo only.
    Ping,
    /// TCP connect to the SSH port only.
    Port,
    /// Both (the default: many servers block ping).
    #[default]
    Both,
}

/// The file panel beside the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
#[serde(rename_all = "kebab-case")]
pub enum FilePanel {
    #[default]
    Sftp,
    /// SCP transfers. TODO(P-091): not built yet; works like SFTP (decision 123).
    Scp,
    Off,
}

id_type!(
    /// Stable id of a saved tunnel.
    TunnelId
);

/// Which way a tunnel forwards (spec F7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
#[serde(rename_all = "kebab-case")]
pub enum TunnelKind {
    /// `-L`: a port here goes to a host and port seen from the server.
    #[default]
    Local,
    /// `-R`: a port on the server comes to a host and port seen from here.
    Remote,
    /// `-D`: a SOCKS5 proxy here; the server connects wherever the client asks.
    Dynamic,
}

/// A saved tunnel (spec F7): runs on the connection of one saved session.
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
pub struct Tunnel {
    #[zeroize(skip)]
    pub id: TunnelId,
    pub name: String,
    #[zeroize(skip)]
    pub session: SessionId,
    #[serde(default)]
    pub kind: TunnelKind,
    /// Where it listens: here for local and dynamic, on the server for remote.
    #[serde(default = "default_listen_host")]
    pub listen_host: String,
    pub listen_port: u16,
    /// Where connections go (unused for dynamic).
    #[serde(default)]
    pub target_host: String,
    #[serde(default)]
    pub target_port: u16,
    /// Start it whenever its session connects.
    #[serde(default)]
    pub auto_start: bool,
}

/// Tunnels listen on loopback unless the user chooses otherwise.
pub fn default_listen_host() -> String {
    "127.0.0.1".to_owned()
}

impl fmt::Debug for Tunnel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tunnel")
            .field("id", &self.id)
            .field("session", &self.session)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// Spec F2 "Keys". `None` = the app setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct KeyOptions {
    /// Backspace sends Ctrl+H (`^H`) instead of DEL (`^?`).
    pub backspace_ctrl_h: Option<bool>,
    /// Right-click copies the selection, or pastes when nothing is selected.
    pub right_click_paste: Option<bool>,
    /// Reconnect by itself when the connection drops (not when the user ends it).
    pub auto_reconnect: bool,
}

impl VaultData {
    /// The folder and its parents, nearest first. Stops at a missing folder or a loop.
    pub fn folder_chain(&self, folder: Option<FolderId>) -> Vec<&Folder> {
        let mut chain: Vec<&Folder> = Vec::new();
        let mut next = folder;
        while let Some(id) = next {
            if chain.iter().any(|f| f.id == id) {
                break;
            }
            let Some(found) = self.folders.iter().find(|f| f.id == id) else {
                break;
            };
            chain.push(found);
            next = found.parent;
        }
        chain
    }

    /// The session's look with `theme` and `tab_color` filled in from the nearest folder
    /// that sets them (spec F11 per-folder override), and `highlight` combined from the
    /// folders and the session (nearest wins). Other fields are the session's own.
    pub fn resolved_look(&self, session: &Session) -> Look {
        let mut look = session.look.clone();
        let chain = self.folder_chain(session.folder);
        let mut highlight = HighlightChoice::default();
        for folder in chain.iter().rev() {
            highlight.overlay(&folder.highlight);
        }
        highlight.overlay(&session.look.highlight);
        look.highlight = highlight;
        for folder in chain {
            if look.theme.is_none() {
                look.theme = folder.theme.clone();
            }
            if look.tab_color.is_none() {
                look.tab_color = folder.tab_color;
            }
        }
        look
    }

    /// True if `folder` is `ancestor` or lies inside it (to refuse moving a folder into
    /// itself).
    pub fn folder_is_within(&self, folder: FolderId, ancestor: FolderId) -> bool {
        self.folder_chain(Some(folder))
            .iter()
            .any(|f| f.id == ancestor)
    }
}

fn default_ssh_port() -> u16 {
    22
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("id", &self.id)
            .field("folder", &self.folder)
            .finish_non_exhaustive()
    }
}

/// Where a machine is. Country is required; city is optional. A city that is not in the
/// bundled list is a custom place and stores its own coordinates instead of a GeoNames id.
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
pub struct Location {
    pub country: CountryCode,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub geonames_id: Option<u32>,
    #[serde(default)]
    pub coordinates: Option<Coordinates>,
}

impl Location {
    /// A location with only a country.
    pub fn country(country: CountryCode) -> Self {
        Self {
            country,
            city: None,
            geonames_id: None,
            coordinates: None,
        }
    }
}

impl fmt::Debug for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Location([masked])")
    }
}

/// Latitude and longitude in degrees, for a custom place.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Zeroize)]
pub struct Coordinates {
    pub lat: f64,
    pub lon: f64,
}

impl fmt::Debug for Coordinates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Coordinates([masked])")
    }
}

/// An ISO 3166-1 alpha-2 country code such as `DE`, always stored in upper case.
/// This checks the format only; the list of real countries arrives with the `geo` crate.
/// Zeroizing leaves `[0, 0]`, which is not a valid code; only for values being dropped.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Zeroize)]
pub struct CountryCode([u8; 2]);

impl CountryCode {
    /// Parses two ASCII letters, in any case.
    pub fn parse(code: &str) -> Result<Self, ModelError> {
        match code.trim().as_bytes() {
            [a, b] if a.is_ascii_alphabetic() && b.is_ascii_alphabetic() => {
                Ok(Self([a.to_ascii_uppercase(), b.to_ascii_uppercase()]))
            }
            _ => Err(ModelError::InvalidCountryCode),
        }
    }

    /// The code as text, for example `"DE"`.
    pub fn as_str(&self) -> &str {
        // Both bytes are ASCII letters (checked in `parse`), so this cannot fail.
        std::str::from_utf8(&self.0).unwrap_or("??")
    }
}

impl fmt::Debug for CountryCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CountryCode([masked])")
    }
}

impl Serialize for CountryCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CountryCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// How a session logs in (spec F2, Auth section).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Zeroize)]
#[serde(rename_all = "kebab-case")]
pub enum Auth {
    /// What OpenSSH does without options: agent keys, the default key files, then
    /// keyboard-interactive, then a password prompt. Sessions saved from quick connect.
    Auto,
    /// A password: the saved one, or asked for at every connect when `saved` is `None`.
    Password { saved: Option<SecretString> },
    /// A private key, stored in the vault or read from a file, optionally through the agent.
    /// `passphrase` is the saved key passphrase; `None` asks when the key needs one.
    Key {
        key: KeyRef,
        use_agent: bool,
        #[serde(default)]
        passphrase: Option<SecretString>,
    },
    /// Keys from the Windows OpenSSH agent or Pageant.
    Agent,
    /// Prompts driven by the server, for example two-factor codes.
    KeyboardInteractive,
}

/// Where a session's private key comes from.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyRef {
    /// A key stored inside the vault.
    Vault(KeyId),
    /// A key file on disk, such as `C:\Users\me\.ssh\id_ed25519`.
    File(PathBuf),
}

impl Zeroize for KeyRef {
    fn zeroize(&mut self) {
        if let Self::File(path) = self {
            // Take the path's bytes out and wipe them (no unsafe needed).
            let bytes = std::mem::take(path).into_os_string().into_encoded_bytes();
            drop(Zeroizing::new(bytes));
        }
    }
}

impl fmt::Debug for KeyRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vault(id) => f.debug_tuple("Vault").field(id).finish(),
            Self::File(_) => f.write_str("File([masked])"),
        }
    }
}

/// The algorithm of a stored private key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyKind {
    Ed25519,
    Ecdsa,
    Rsa,
}

/// A private key imported into the vault, so it no longer has to sit in `~/.ssh`.
#[derive(Clone, PartialEq, Serialize, Deserialize, Zeroize)]
pub struct StoredKey {
    #[zeroize(skip)]
    pub id: KeyId,
    pub name: String,
    #[zeroize(skip)]
    pub kind: KeyKind,
    /// The private key in OpenSSH text format.
    pub private_key: SecretString,
    /// The matching public key, in `authorized_keys` format.
    #[serde(default)]
    pub public_key: String,
}

impl fmt::Debug for StoredKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredKey")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// A trusted server host key (spec F9, Known hosts).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub struct KnownHost {
    pub host: String,
    pub port: u16,
    /// The key algorithm, for example `ssh-ed25519`.
    pub key_type: String,
    /// The public key, base64 encoded as in `known_hosts`.
    pub public_key: String,
    /// When the user trusted this key, in milliseconds since the Unix epoch (0 if unknown).
    #[serde(default)]
    pub added_unix_ms: u64,
}

impl fmt::Debug for KnownHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KnownHost")
            .field("key_type", &self.key_type)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_access_defaults_round_trip_and_log_cap() {
        // A vault from before AI access opens with it empty and asking first.
        let old = VaultData::default();
        let mut bytes = rmp_serde::to_vec_named(&old).unwrap();
        let data: VaultData = rmp_serde::from_slice(&bytes).unwrap();
        assert!(!data.ai_access.ask_for_allowed);
        assert!(data.ai_access.allow_other);
        assert!(data.ai_access.machines.is_empty());
        bytes.zeroize();

        let mut data = VaultData::default();
        data.ai_access.commands = AiCommand::examples();
        data.ai_access.machines = vec![SessionId::new()];
        data.ai_access.token = SecretString::from("t0ken");
        data.ai_access.ask_for_allowed = true;
        data.ai_access.allow_other = false;
        let bytes = rmp_serde::to_vec_named(&data).unwrap();
        let back: VaultData = rmp_serde::from_slice(&bytes).unwrap();
        assert!(back == data);
        let debug = format!("{:?}", back.ai_access);
        assert!(!debug.contains("t0ken") && !debug.contains("uptime"));

        let mut access = AiAccess::default();
        for i in 0..MAX_AI_LOG + 7 {
            access.record(AiLogEntry {
                at_unix_ms: i as u64,
                machine: "m".into(),
                command: "c".into(),
                rendered: String::new(),
                outcome: "ran".into(),
            });
        }
        assert_eq!(access.log.len(), MAX_AI_LOG);
        assert_eq!(access.log[0].at_unix_ms, 7);
    }

    #[test]
    fn colours_read_and_write_hex() {
        assert_eq!(
            RgbColor::parse_hex("#1E90ff").unwrap(),
            RgbColor::new(0x1e, 0x90, 0xff)
        );
        assert_eq!(
            RgbColor::parse_hex("f80").unwrap(),
            RgbColor::new(0xff, 0x88, 0x00)
        );
        assert_eq!(RgbColor::new(1, 2, 3).to_hex(), "#010203");
        for bad in ["", "#12345", "#gggggg", "1234567", "+12345"] {
            assert!(RgbColor::parse_hex(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn look_inherits_from_the_nearest_folder() {
        let mut top = Folder::new("Production", None);
        top.theme = Some("production-red".into());
        top.tab_color = Some(RgbColor::from_u32(0xff0000));
        let mut child = Folder::new("Web", Some(top.id));
        child.theme = Some("nord".into());
        let mut session = Session::new(
            "",
            "10.0.0.1",
            "root",
            Location::country(CountryCode::parse("DE").unwrap()),
            Auth::Auto,
        );
        assert_eq!(session.name, "10.0.0.1");
        session.folder = Some(child.id);
        let data = VaultData {
            folders: vec![top.clone(), child.clone()],
            sessions: vec![session.clone()],
            ..VaultData::default()
        };
        let look = data.resolved_look(&session);
        assert_eq!(look.theme.as_deref(), Some("nord"));
        assert_eq!(look.tab_color, Some(RgbColor::from_u32(0xff0000)));
        session.look.theme = Some("dracula".into());
        assert_eq!(
            data.resolved_look(&session).theme.as_deref(),
            Some("dracula")
        );
        assert!(data.folder_is_within(child.id, top.id));
        assert!(data.folder_is_within(top.id, top.id));
        assert!(!data.folder_is_within(top.id, child.id));
    }

    #[test]
    fn highlight_choice_inherits_through_folders() {
        let mut top = Folder::new("Production", None);
        top.highlight.set("numbers", Some(true));
        top.highlight.set("errors", Some(false));
        let mut child = Folder::new("Web", Some(top.id));
        child.highlight.set("errors", Some(true));
        let mut session = Session::new(
            "web-01",
            "10.0.1.21",
            "deploy",
            Location::country(CountryCode::parse("DE").unwrap()),
            Auth::Auto,
        );
        session.folder = Some(child.id);
        session.look.highlight.set("numbers", Some(false));
        let data = VaultData {
            folders: vec![top, child],
            ..Default::default()
        };
        let look = data.resolved_look(&session);
        assert_eq!(look.highlight.get("errors"), Some(true));
        assert_eq!(look.highlight.get("numbers"), Some(false));
        assert_eq!(look.highlight.get("paths"), None);
    }

    #[test]
    fn vaults_without_highlight_fields_still_open() {
        #[derive(Serialize)]
        struct OldFolder {
            id: FolderId,
            name: String,
        }
        #[derive(Serialize)]
        struct OldData {
            folders: Vec<OldFolder>,
        }
        let old = OldData {
            folders: vec![OldFolder {
                id: FolderId::new(),
                name: "Old".into(),
            }],
        };
        let bytes = rmp_serde::to_vec_named(&old).unwrap();
        let data: VaultData = rmp_serde::from_slice(&bytes).unwrap();
        assert!(data.highlight_sets.is_empty());
        assert!(data.folders[0].highlight.is_empty());
    }

    #[test]
    fn folder_loops_do_not_hang() {
        let mut a = Folder::new("a", None);
        let mut b = Folder::new("b", Some(a.id));
        a.parent = Some(b.id);
        b.parent = Some(a.id);
        let data = VaultData {
            folders: vec![a.clone(), b],
            ..VaultData::default()
        };
        assert_eq!(data.folder_chain(Some(a.id)).len(), 2);
    }

    /// A vault written before M2 (no icon, colour, options or passphrase fields) still opens.
    #[test]
    fn data_from_before_m2_still_loads() {
        #[derive(Serialize)]
        struct OldFolder {
            id: FolderId,
            name: String,
            parent: Option<FolderId>,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "kebab-case")]
        enum OldAuth {
            Key { key: KeyRef, use_agent: bool },
        }
        #[derive(Serialize)]
        struct OldSession {
            id: SessionId,
            folder: Option<FolderId>,
            name: String,
            host: String,
            port: u16,
            user: String,
            tags: Vec<String>,
            location: Location,
            auth: OldAuth,
        }
        #[derive(Serialize)]
        struct OldData {
            folders: Vec<OldFolder>,
            sessions: Vec<OldSession>,
        }
        let folder = FolderId::new();
        let old = OldData {
            folders: vec![OldFolder {
                id: folder,
                name: "Production".into(),
                parent: None,
            }],
            sessions: vec![OldSession {
                id: SessionId::new(),
                folder: Some(folder),
                name: "web-01".into(),
                host: "10.0.1.21".into(),
                port: 22,
                user: "deploy".into(),
                tags: vec![],
                location: Location::country(CountryCode::parse("DE").unwrap()),
                auth: OldAuth::Key {
                    key: KeyRef::File("id_ed25519".into()),
                    use_agent: false,
                },
            }],
        };
        let bytes = rmp_serde::to_vec_named(&old).expect("encode");
        let data: VaultData = rmp_serde::from_slice(&bytes).expect("old data loads");
        assert_eq!(data.folders[0].theme, None);
        assert!(!data.folders[0].collapsed);
        let session = &data.sessions[0];
        assert_eq!(session.look, Look::default());
        assert_eq!(session.keys, KeyOptions::default());
        assert!(matches!(
            session.auth,
            Auth::Key {
                passphrase: None,
                ..
            }
        ));
        assert!(data.macros.is_empty());
        assert_eq!(session.on_login.start_macro, None);
    }

    #[test]
    fn macro_debug_hides_name_and_text() {
        let m = Macro {
            id: MacroId::new(),
            name: "deploy".into(),
            text: "hunter2{enter}".into(),
        };
        let shown = format!("{m:?}");
        assert!(!shown.contains("deploy") && !shown.contains("hunter2"));
    }

    fn sample() -> VaultData {
        let folder = Folder {
            id: FolderId::new(),
            name: "Production".into(),
            parent: None,
            theme: None,
            tab_color: None,
            collapsed: false,
            highlight: HighlightChoice::default(),
        };
        let key = StoredKey {
            id: KeyId::new(),
            name: "deploy key".into(),
            kind: KeyKind::Ed25519,
            private_key: SecretString::from("-----BEGIN OPENSSH PRIVATE KEY-----"),
            public_key: "ssh-ed25519 AAAA deploy@laptop".into(),
        };
        let session = Session {
            id: SessionId::new(),
            folder: Some(folder.id),
            name: "web-01".into(),
            host: "10.0.1.21".into(),
            port: 22,
            user: "deploy".into(),
            icon: None,
            color: None,
            connection: Default::default(),
            on_login: Default::default(),
            look: Default::default(),
            keys: Default::default(),
            network: Default::default(),
            files: Default::default(),
            status: Default::default(),
            tags: vec!["web".into(), "eu".into()],
            location: Location {
                country: CountryCode::parse("de").expect("valid"),
                city: Some("Frankfurt am Main".into()),
                geonames_id: Some(2_925_533),
                coordinates: None,
            },
            auth: Auth::Key {
                key: KeyRef::Vault(key.id),
                use_agent: true,
                passphrase: None,
            },
        };
        let known = KnownHost {
            host: "10.0.1.21".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            public_key: "AAAAC3NzaC1lZDI1NTE5AAAAIExample".into(),
            added_unix_ms: 1_795_780_000_000,
        };
        VaultData {
            folders: vec![folder],
            sessions: vec![session],
            keys: vec![key],
            known_hosts: vec![known],
            highlight_sets: vec![HighlightSet {
                name: "Production rules".into(),
                rules: vec![crate::highlight::HighlightRule {
                    pattern: "db-primary".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            tunnels: vec![Tunnel {
                id: TunnelId::new(),
                name: "db tunnel".into(),
                session: SessionId::new(),
                kind: TunnelKind::Local,
                listen_host: "127.0.0.1".into(),
                listen_port: 15432,
                target_host: "db-tunnel.internal".into(),
                target_port: 5432,
                auto_start: false,
            }],
            recent: vec![RecentOpen {
                session: SessionId::new(),
                at: 1_795_780_000,
            }],
            command_history: Vec::new(),
            macros: vec![Macro {
                id: MacroId::new(),
                name: "login".into(),
                text: "sudo -i{enter}".into(),
            }],
            ai_access: AiAccess {
                commands: AiCommand::examples(),
                ..AiAccess::default()
            },
        }
    }

    #[test]
    fn zeroize_clears_machine_data() {
        let mut data = sample();
        data.sessions[0].auth = Auth::Key {
            key: KeyRef::File("C:\\keys\\id".into()),
            use_agent: true,
            passphrase: None,
        };
        let mut file_ref = KeyRef::File("C:\\keys\\id".into());
        file_ref.zeroize();
        assert_eq!(file_ref, KeyRef::File(PathBuf::new()));
        let mut location = data.sessions[0].location.clone();
        location.zeroize();
        assert_eq!(location.city, None);
        data.zeroize();
        assert_eq!(data, VaultData::default());
    }

    #[test]
    fn debug_output_hides_machine_data() {
        let data = sample();
        let printed = format!("{data:?} {:?} {:?}", data.sessions, data.keys);
        for leak in [
            "10.0.1.21",
            "deploy",
            "web-01",
            "Frankfurt",
            "DE",
            "Production",
            "BEGIN",
        ] {
            assert!(!printed.contains(leak), "{leak} leaked in: {printed}");
        }
    }

    #[test]
    fn messagepack_round_trip() {
        let data = sample();
        let bytes = rmp_serde::to_vec_named(&data).expect("serialize");
        let back: VaultData = rmp_serde::from_slice(&bytes).expect("deserialize");
        assert_eq!(back, data);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        // An older vault body without tags, folder or port still loads.
        #[derive(Serialize)]
        struct OldSession<'a> {
            id: SessionId,
            name: &'a str,
            host: &'a str,
            user: &'a str,
            location: Location,
            auth: Auth,
        }
        let old = OldSession {
            id: SessionId::new(),
            name: "db",
            host: "db.internal",
            user: "admin",
            location: Location::country(CountryCode::parse("US").expect("valid")),
            auth: Auth::Agent,
        };
        let bytes = rmp_serde::to_vec_named(&old).expect("serialize");
        let session: Session = rmp_serde::from_slice(&bytes).expect("deserialize");
        assert_eq!(session.port, 22);
        assert!(session.tags.is_empty());
        assert_eq!(session.folder, None);
    }

    #[test]
    fn country_codes() {
        assert_eq!(CountryCode::parse("de").expect("valid").as_str(), "DE");
        assert_eq!(CountryCode::parse(" Us ").expect("valid").as_str(), "US");
        for bad in ["", "D", "DEU", "1A", "é"] {
            assert_eq!(
                CountryCode::parse(bad),
                Err(ModelError::InvalidCountryCode),
                "{bad}"
            );
        }
    }

    #[test]
    fn invalid_country_code_is_rejected_on_load() {
        let bytes = rmp_serde::to_vec_named(&"XYZ").expect("serialize");
        assert!(rmp_serde::from_slice::<CountryCode>(&bytes).is_err());
    }

    #[test]
    fn recent_sessions_are_newest_first_without_repeats() {
        let mut data = VaultData::default();
        let (a, b) = (SessionId::new(), SessionId::new());
        data.note_opened(a, 1);
        data.note_opened(b, 2);
        data.note_opened(a, 3);
        assert_eq!(
            data.recent,
            vec![
                RecentOpen { session: a, at: 3 },
                RecentOpen { session: b, at: 2 }
            ]
        );
        for _ in 0..20 {
            data.note_opened(SessionId::new(), 4);
        }
        assert_eq!(data.recent.len(), VaultData::RECENT_MAX);
    }

    #[test]
    fn command_history_per_saved_session() {
        let mut data = sample();
        let id = data.sessions[0].id;
        assert!(data.record_command(id, "systemctl status nginx"));
        assert!(data.record_command(id, "ls"));
        assert!(!data.record_command(SessionId::new(), "ls"));
        assert_eq!(data.command_history(id).map(|h| h.len()), Some(2));
        // Round trip through the vault body format.
        let bytes = rmp_serde::to_vec_named(&data).expect("serialize");
        let back: VaultData = rmp_serde::from_slice(&bytes).expect("parse");
        assert_eq!(back.command_history(id).map(|h| h.len()), Some(2));
        // A deleted session's history goes at the next record.
        data.sessions.clear();
        assert!(!data.record_command(id, "ls"));
        assert!(data.command_history.is_empty());
        assert!(format!("{data:?}").contains("command_history: 0"));
    }
}

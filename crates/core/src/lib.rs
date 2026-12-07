//! `shellf-core`: the data model and the small shared pieces every other crate uses.
//!
//! Nothing here talks to the network or the UI. The only file access is reading and
//! writing the plain `settings.toml`, which by design holds no machine data.

pub mod highlight;
pub mod macros;
pub mod model;
pub mod paths;
pub mod quick_connect;
pub mod secret;
pub mod settings;

pub use highlight::{
    HighlightChoice, HighlightColor, HighlightRule, HighlightSet, HighlightStyle, new_user_set_id,
};
pub use model::{
    AiAccess, AiCommand, AiCommandId, AiLogEntry, Auth, CommandHistory, ConnectionOptions,
    Coordinates, CountryCode, CursorStyle, EnvVar, FileOptions, FilePanel, Folder, FolderId, KeyId,
    KeyKind, KeyOptions, KeyRef, KnownHost, Location, Look, MAX_AI_LOG, Macro, MacroId, ModelError,
    NetworkOptions, OnLogin, ProxySettings, ProxyType, RecentOpen, RgbColor, SCHEMA_VERSION,
    Session, SessionId, StatusMethod, StatusOptions, StoredKey, Tunnel, TunnelId, TunnelKind,
    VaultData, default_listen_host,
};
pub use secret::{Secret, SecretString};

/// The product name. Every user-visible name, file name and folder name derives from this
/// one constant (decided on 27 Nov 2026).
pub const APP_NAME: &str = "shellf";

/// The version of this build, from `Cargo.toml`.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

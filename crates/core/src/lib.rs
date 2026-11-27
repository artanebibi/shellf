//! `shellf-core`: the data model and the small shared pieces every other crate uses.
//!
//! Nothing here talks to the network or the UI. The only file access is reading and
//! writing the plain `settings.toml`, which by design holds no machine data.

pub mod model;
pub mod paths;
pub mod quick_connect;
pub mod secret;
pub mod settings;

pub use model::{
    Auth, Coordinates, CountryCode, Folder, FolderId, KeyId, KeyKind, KeyRef, KnownHost, Location,
    ModelError, SCHEMA_VERSION, Session, SessionId, StoredKey, VaultData,
};
pub use secret::{Secret, SecretString};

/// The product name. Every user-visible name, file name and folder name derives from this
/// one constant (decided by the owner on 27 Nov 2026).
pub const APP_NAME: &str = "shellf";

/// The version of this build, from `Cargo.toml`.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

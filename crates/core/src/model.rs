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

/// Everything about the user's machines. The whole structure is encrypted on disk.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct VaultData {
    pub folders: Vec<Folder>,
    pub sessions: Vec<Session>,
    pub keys: Vec<StoredKey>,
    pub known_hosts: Vec<KnownHost>,
}

impl fmt::Debug for VaultData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultData")
            .field("folders", &self.folders.len())
            .field("sessions", &self.sessions.len())
            .field("keys", &self.keys.len())
            .field("known_hosts", &self.known_hosts.len())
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
    /// A password: the saved one, or asked for at every connect when `saved` is `None`.
    Password { saved: Option<SecretString> },
    /// A private key, stored in the vault or read from a file, optionally through the agent.
    Key { key: KeyRef, use_agent: bool },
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

    fn sample() -> VaultData {
        let folder = Folder {
            id: FolderId::new(),
            name: "Production".into(),
            parent: None,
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
        }
    }

    #[test]
    fn zeroize_clears_machine_data() {
        let mut data = sample();
        data.sessions[0].auth = Auth::Key {
            key: KeyRef::File("C:\\keys\\id".into()),
            use_agent: true,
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
}

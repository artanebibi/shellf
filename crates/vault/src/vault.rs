//! The decrypted vault in memory, and the sealed (encrypted) file image.

use std::fmt;
use std::io;

use serde::{Deserialize, Serialize};
use shellf_core::{SCHEMA_VERSION, SecretString, VaultData};
use zeroize::{Zeroize, Zeroizing};

use crate::error::{UnlockError, VaultError};
use crate::format::{self, Slot, SlotKind, VaultFile};
use crate::kdf::{self, KdfParams};
use crate::key::SecretKey;
use crate::recovery::RecoveryPhrase;
use crate::store::VaultSource;

/// The decrypted vault, held in memory while the app is unlocked.
///
/// Dropping it wipes the data key and every secret (threading rule 7: locking wipes the
/// vault key and the decrypted session list). `Send + Sync`, so the app can keep it behind
/// a lock and use it from background tasks. `Debug` shows counts only.
pub struct UnlockedVault {
    data_key: SecretKey,
    password_slot: Slot,
    recovery_slot: Slot,
    phrase: RecoveryPhrase,
    data: VaultData,
    source: VaultSource,
}

// Compile-time check of the contract: the app shares the vault between threads.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<UnlockedVault>();
    assert_send_sync::<SealedVault>();
};

impl fmt::Debug for UnlockedVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnlockedVault([redacted])")
    }
}

/// The body as written: borrowed, so nothing is copied before encoding.
#[derive(Serialize)]
struct BodyRef<'a> {
    schema_version: u32,
    recovery_phrase: &'a str,
    data: &'a VaultData,
}

/// Only the schema version, read first so a newer body is refused before full decoding.
#[derive(Deserialize)]
struct BodyVersion {
    schema_version: u32,
}

/// The body as read (`schema_version` was already checked through [`BodyVersion`]).
#[derive(Deserialize)]
struct BodyOwned {
    recovery_phrase: SecretString,
    data: VaultData,
}

/// Why opening one vault file failed.
pub(crate) enum OpenError {
    /// The password or recovery phrase does not unwrap the data key.
    WrongSecret,
    /// The key unwrapped but the body failed authentication or decoding.
    BodyDamaged,
    /// Anything else (too new, crypto failure).
    Vault(VaultError),
}

/// Counts bytes, so the plaintext buffer can be allocated once at its exact size.
struct CountingWriter(usize);

impl io::Write for CountingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for UnlockedVault {
    fn drop(&mut self) {
        // Threading rule 7: locking wipes the decrypted model, not only the key.
        self.data.zeroize();
    }
}

/// A fresh data key with both slots wrapping it.
struct Keys {
    data_key: SecretKey,
    password_slot: Slot,
    recovery_slot: Slot,
}

impl Keys {
    /// *Slow:* two Argon2id derivations, each with a fresh salt.
    fn new(
        password: &SecretString,
        phrase: &RecoveryPhrase,
        params: KdfParams,
    ) -> Result<Self, VaultError> {
        let data_key = SecretKey::random()?;
        let password_slot = Slot::create(
            SlotKind::Password,
            password.expose().as_bytes(),
            params,
            &data_key,
        )?;
        let recovery_slot = Slot::create(
            SlotKind::Recovery,
            phrase.canonical().as_bytes(),
            params,
            &data_key,
        )?;
        Ok(Self {
            data_key,
            password_slot,
            recovery_slot,
        })
    }
}

/// The master password policy (decision 007), enforced here too, not only in the UI.
fn check_password(password: &SecretString, weak_allowed: bool) -> Result<(), VaultError> {
    if weak_allowed || crate::strength::evaluate(password.expose()).acceptable {
        Ok(())
    } else {
        Err(VaultError::WeakPassword)
    }
}

impl UnlockedVault {
    /// First run: a new vault in memory with a random data key and a new recovery phrase.
    /// Nothing is written until the app calls [`Self::seal`] and saves the result, which it
    /// does only after the user confirmed the recovery key.
    ///
    /// Refuses `params` below [`KdfParams::MINIMUM`] and passwords that
    /// [`crate::strength::evaluate`] finds not acceptable (unless built with `test-support`).
    /// *Slow:* two Argon2id derivations (password and recovery phrase). Background only.
    pub fn create(
        password: &SecretString,
        params: KdfParams,
        data: VaultData,
    ) -> Result<Self, VaultError> {
        kdf::check_new_params(params, kdf::WEAK_ALLOWED)?;
        check_password(password, kdf::WEAK_ALLOWED)?;
        let phrase = RecoveryPhrase::generate();
        let keys = Keys::new(password, &phrase, params)?;
        Ok(Self {
            data_key: keys.data_key,
            password_slot: keys.password_slot,
            recovery_slot: keys.recovery_slot,
            phrase,
            data,
            source: VaultSource::Primary,
        })
    }

    /// Opens a parsed file with the password or the canonical recovery phrase. *Slow.*
    pub(crate) fn open(
        file: &VaultFile,
        kind: SlotKind,
        secret: &[u8],
        source: VaultSource,
    ) -> Result<Self, OpenError> {
        let slot = match kind {
            SlotKind::Password => &file.header.password,
            SlotKind::Recovery => &file.header.recovery,
        };
        let data_key = slot
            .open(kind, secret)
            .map_err(OpenError::Vault)?
            .ok_or(OpenError::WrongSecret)?;
        let plaintext = file.decrypt_body(&data_key).ok_or(OpenError::BodyDamaged)?;
        Self::from_plaintext(file, data_key, &plaintext, source)
    }

    /// Opens a parsed file with its data key (decision 144: the key DPAPI kept for this
    /// Windows account). A key that does not decrypt the body is [`OpenError::WrongSecret`]:
    /// after a password change the old key no longer fits.
    pub(crate) fn open_with_data_key(
        file: &VaultFile,
        key: &[u8],
        source: VaultSource,
    ) -> Result<Self, OpenError> {
        if key.len() != crate::key::KEY_LEN {
            return Err(OpenError::WrongSecret);
        }
        let mut data_key = SecretKey::zeroed();
        data_key.as_mut_bytes().copy_from_slice(key);
        let plaintext = file.decrypt_body(&data_key).ok_or(OpenError::WrongSecret)?;
        Self::from_plaintext(file, data_key, &plaintext, source)
    }

    fn from_plaintext(
        file: &VaultFile,
        data_key: SecretKey,
        plaintext: &[u8],
        source: VaultSource,
    ) -> Result<Self, OpenError> {
        let version: BodyVersion =
            rmp_serde::from_slice(plaintext).map_err(|_| OpenError::BodyDamaged)?;
        if version.schema_version > SCHEMA_VERSION {
            return Err(OpenError::Vault(VaultError::TooNew));
        }
        let body: BodyOwned =
            rmp_serde::from_slice(plaintext).map_err(|_| OpenError::BodyDamaged)?;
        let phrase = RecoveryPhrase::parse(body.recovery_phrase.expose())
            .map_err(|_| OpenError::BodyDamaged)?;
        Ok(Self {
            data_key,
            password_slot: file.header.password.clone(),
            recovery_slot: file.header.recovery.clone(),
            phrase,
            data: body.data,
            source,
        })
    }

    /// Which file this vault was opened from (fresh vaults report `Primary`).
    pub fn source(&self) -> VaultSource {
        self.source
    }

    /// The decrypted data model.
    pub fn data(&self) -> &VaultData {
        &self.data
    }

    /// Changes the data model. Seal and save afterwards.
    pub fn data_mut(&mut self) -> &mut VaultData {
        &mut self.data
    }

    /// The recovery phrase. Show it only at setup, or after the user typed the master
    /// password again ([`Self::verify_password`]).
    pub fn recovery_phrase(&self) -> &RecoveryPhrase {
        &self.phrase
    }

    /// The data key, for the opt-in "open shellf without the master password on this
    /// Windows account" (decision 144) only: the app protects it with DPAPI at once and
    /// keeps no other copy. Every password change replaces it (decision 037), so the app
    /// must protect the new one again or remove the old blob.
    pub fn device_unlock_key(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(self.data_key.as_bytes().to_vec())
    }

    /// The Argon2id settings currently used for the password.
    pub fn kdf_params(&self) -> KdfParams {
        self.password_slot.params
    }

    /// Checks a password against this vault, for actions that need the current password.
    /// *Slow* (Argon2id). Background thread only.
    pub fn verify_password(&self, password: &SecretString) -> bool {
        matches!(
            self.password_slot
                .open(SlotKind::Password, password.expose().as_bytes()),
            Ok(Some(key)) if key.as_bytes() == self.data_key.as_bytes()
        )
    }

    /// A copy of this vault with a new master password, built in memory; `self` is left
    /// untouched. Same data and recovery phrase, a **new data key** with both slots wrapped
    /// fresh (decision 037), and `source` set to `Primary`.
    ///
    /// The app seals and saves the result (with `BackupPolicy::ReplaceWithNew`) and swaps it
    /// in only after the save succeeded, so a failed save leaves the session consistent.
    /// Refuses `params` below [`KdfParams::MINIMUM`] and weak passwords (unless built with
    /// `test-support`). *Slow* (two Argon2id). Background thread only.
    pub fn with_new_password(
        &self,
        new_password: &SecretString,
        params: KdfParams,
    ) -> Result<UnlockedVault, VaultError> {
        kdf::check_new_params(params, kdf::WEAK_ALLOWED)?;
        check_password(new_password, kdf::WEAK_ALLOWED)?;
        let keys = Keys::new(new_password, &self.phrase, params)?;
        Ok(Self {
            data_key: keys.data_key,
            password_slot: keys.password_slot,
            recovery_slot: keys.recovery_slot,
            phrase: self.phrase.duplicate(),
            data: self.data.clone(),
            source: VaultSource::Primary,
        })
    }

    /// Sets a new master password in place: [`Self::with_new_password`] swapped into
    /// `self` (so `source` becomes `Primary`). Also used right after a recovery-key unlock.
    ///
    /// The new data key and fresh slots mean an old copy of the file plus the old password
    /// reveals nothing about later files. Save afterwards with `BackupPolicy::ReplaceWithNew`.
    /// *Slow* (two Argon2id). Background thread only. On error the vault is unchanged.
    pub fn change_password(
        &mut self,
        new_password: &SecretString,
        params: KdfParams,
    ) -> Result<(), VaultError> {
        *self = self.with_new_password(new_password, params)?;
        Ok(())
    }

    /// Replaces the recovery phrase with a new random one. Needs the current master password
    /// ([`UnlockError::WrongPassword`] otherwise), because both slots are re-made under a
    /// **new data key** (decision 037). Save afterwards with `BackupPolicy::ReplaceWithNew`.
    /// *Slow* (three Argon2id: check, password slot, recovery slot). On error the vault is
    /// unchanged.
    pub fn rotate_recovery_phrase(
        &mut self,
        current_password: &SecretString,
    ) -> Result<&RecoveryPhrase, UnlockError> {
        if !self.verify_password(current_password) {
            return Err(UnlockError::WrongPassword);
        }
        let phrase = RecoveryPhrase::generate();
        let keys = Keys::new(current_password, &phrase, self.password_slot.params)?;
        self.install(keys);
        self.phrase = phrase;
        Ok(&self.phrase)
    }

    /// Switches to a new data key and slots (the old key is wiped on drop).
    fn install(&mut self, keys: Keys) {
        self.data_key = keys.data_key;
        self.password_slot = keys.password_slot;
        self.recovery_slot = keys.recovery_slot;
    }

    /// Serializes and encrypts the current state with a fresh random nonce, giving the
    /// exact bytes of a vault file. Encrypts, so background thread only.
    pub fn seal(&self) -> Result<SealedVault, VaultError> {
        let phrase = self.phrase.canonical();
        let body = BodyRef {
            schema_version: SCHEMA_VERSION,
            recovery_phrase: &phrase,
            data: &self.data,
        };
        // Two passes: count, then encode into a buffer of exactly that size, so the
        // plaintext is never reallocated (which would leave unwiped copies behind).
        let mut counter = CountingWriter(0);
        rmp_serde::encode::write_named(&mut counter, &body).map_err(|_| VaultError::Encode)?;
        let mut plaintext = Zeroizing::new(Vec::with_capacity(counter.0));
        rmp_serde::encode::write_named(&mut *plaintext, &body).map_err(|_| VaultError::Encode)?;
        let bytes = format::seal(
            &self.password_slot,
            &self.recovery_slot,
            &self.data_key,
            &plaintext,
        )?;
        // A file that could not be read back must never be written (it would read as
        // damaged and the next start would fall back to the older backup).
        format::check_file_len(bytes.len())?;
        Ok(SealedVault { bytes })
    }

    /// Plain-text JSON of the data model for "Export unencrypted" (spec: behind a warning
    /// dialog that needs the master password). The caller must never write it anywhere
    /// except the file the user picked.
    ///
    /// The JSON serializer writes straight into a zeroizing buffer that wipes every block
    /// it outgrows, so no unwiped copy of the plaintext is left in freed memory (decision
    /// 181). The returned text is wiped on drop.
    pub fn export_plaintext(&self) -> Result<SecretString, VaultError> {
        let mut sink = ZeroizingSink(Zeroizing::new(Vec::with_capacity(64 * 1024)));
        serde_json::to_writer_pretty(&mut sink, &self.data).map_err(|_| VaultError::Encode)?;
        let bytes = std::mem::take(&mut *sink.0);
        // The JSON serializer writes UTF-8 only; the buffer moves into the secret as it is.
        String::from_utf8(bytes)
            .map(SecretString::new)
            .map_err(|e| {
                let mut bytes = e.into_bytes();
                bytes.zeroize();
                VaultError::Encode
            })
    }
}

/// A growing byte buffer that wipes each block it outgrows before freeing it.
struct ZeroizingSink(Zeroizing<Vec<u8>>);

impl std::io::Write for ZeroizingSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let needed = self.0.len() + buf.len();
        if needed > self.0.capacity() {
            let mut bigger = Zeroizing::new(Vec::with_capacity(needed.max(self.0.capacity() * 2)));
            bigger.extend_from_slice(&self.0);
            // The old block is wiped (whole capacity) when `bigger` replaces it.
            self.0 = bigger;
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// An encrypted vault file image, ready to write: only the plain header and ciphertext.
#[derive(Clone)]
pub struct SealedVault {
    bytes: Vec<u8>,
}

impl SealedVault {
    /// The file contents.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Wraps raw bytes, for store tests that need a file image of a given size.
    #[cfg(test)]
    pub(crate) fn from_raw_for_tests(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }
}

impl fmt::Debug for SealedVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SealedVault")
            .field("len", &self.bytes.len())
            .finish()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use shellf_core::{
        Auth, Coordinates, CountryCode, Folder, FolderId, KeyId, KeyKind, KeyRef, KnownHost,
        Location, Session, SessionId, StoredKey,
    };

    fn params() -> KdfParams {
        KdfParams::insecure_for_tests()
    }

    fn pw(text: &str) -> SecretString {
        SecretString::from(text)
    }

    fn session(name: &str, auth: Auth) -> Session {
        Session {
            id: SessionId::new(),
            folder: None,
            name: name.into(),
            host: format!("{name}.example.net"),
            port: 2222,
            user: "operator".into(),
            icon: None,
            color: None,
            connection: Default::default(),
            on_login: Default::default(),
            look: Default::default(),
            keys: Default::default(),
            network: Default::default(),
            files: Default::default(),
            status: Default::default(),
            tags: vec!["t1".into()],
            location: Location {
                country: CountryCode::parse("NL").expect("valid"),
                city: Some("Utrecht".into()),
                geonames_id: None,
                coordinates: Some(Coordinates {
                    lat: 52.09,
                    lon: 5.12,
                }),
            },
            auth,
        }
    }

    /// Every model type, including each `Auth` and `KeyRef` variant.
    pub(crate) fn full_model() -> VaultData {
        let folder = Folder {
            id: FolderId::new(),
            name: "Lab".into(),
            parent: None,
            theme: None,
            tab_color: None,
            collapsed: false,
            highlight: Default::default(),
        };
        let child = Folder {
            id: FolderId::new(),
            name: "Lab racks".into(),
            parent: Some(folder.id),
            theme: None,
            tab_color: None,
            collapsed: false,
            highlight: Default::default(),
        };
        let key = StoredKey {
            id: KeyId::new(),
            name: "lab key".into(),
            kind: KeyKind::Ecdsa,
            private_key: SecretString::from("-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n"),
            public_key: "ecdsa-sha2-nistp256 AAAA lab".into(),
        };
        let mut with_folder = session(
            "s-pass",
            Auth::Password {
                saved: Some(SecretString::from("pa55-word")),
            },
        );
        with_folder.folder = Some(child.id);
        VaultData {
            folders: vec![folder, child],
            sessions: vec![
                with_folder,
                session("s-ask", Auth::Password { saved: None }),
                session(
                    "s-vkey",
                    Auth::Key {
                        key: KeyRef::Vault(key.id),
                        use_agent: false,
                        passphrase: None,
                    },
                ),
                session(
                    "s-fkey",
                    Auth::Key {
                        key: KeyRef::File("C:\\Users\\me\\.ssh\\id_ed25519".into()),
                        use_agent: true,
                        passphrase: None,
                    },
                ),
                session("s-agent", Auth::Agent),
                session("s-kbd", Auth::KeyboardInteractive),
            ],
            keys: vec![key],
            known_hosts: vec![KnownHost {
                host: "s-pass.example.net".into(),
                port: 2222,
                key_type: "ssh-ed25519".into(),
                public_key: "AAAAC3NzaC1lZDI1NTE5".into(),
                added_unix_ms: 0,
            }],
            highlight_sets: vec![shellf_core::HighlightSet {
                name: "lab rules".into(),
                rules: vec![shellf_core::HighlightRule {
                    pattern: "lab-db".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            tunnels: vec![shellf_core::Tunnel {
                id: shellf_core::TunnelId::new(),
                name: "db tunnel".into(),
                session: shellf_core::SessionId::new(),
                kind: shellf_core::TunnelKind::Local,
                listen_host: "127.0.0.1".into(),
                listen_port: 15432,
                target_host: "db-tunnel.internal".into(),
                target_port: 5432,
                auto_start: false,
            }],
            recent: vec![shellf_core::RecentOpen {
                session: shellf_core::SessionId::new(),
                at: 1_795_780_000,
            }],
            command_history: Vec::new(),
            macros: vec![shellf_core::Macro {
                id: shellf_core::MacroId::new(),
                name: "login".into(),
                text: "sudo -i{enter}{wait 500}".into(),
            }],
            ai_access: Default::default(),
        }
    }

    fn reopen(
        sealed: &SealedVault,
        kind: SlotKind,
        secret: &[u8],
    ) -> Result<UnlockedVault, OpenError> {
        let file = VaultFile::parse(sealed.as_bytes().to_vec()).expect("parse");
        UnlockedVault::open(&file, kind, secret, VaultSource::Primary)
    }

    #[test]
    fn create_seal_open_round_trip() {
        let data = full_model();
        let vault =
            UnlockedVault::create(&pw("correct horse"), params(), data.clone()).expect("create");
        assert_eq!(vault.source(), VaultSource::Primary);
        assert_eq!(vault.kdf_params(), params());
        let sealed = vault.seal().expect("seal");
        let back = reopen(&sealed, SlotKind::Password, b"correct horse")
            .ok()
            .expect("open");
        assert_eq!(back.data(), &data);
        assert_eq!(
            back.recovery_phrase().words(),
            vault.recovery_phrase().words()
        );
        let phrase = vault.recovery_phrase().canonical();
        let by_phrase = reopen(&sealed, SlotKind::Recovery, phrase.as_bytes())
            .ok()
            .expect("open");
        assert_eq!(by_phrase.data(), &data);
        assert!(matches!(
            reopen(&sealed, SlotKind::Password, b"wrong"),
            Err(OpenError::WrongSecret)
        ));
    }

    #[test]
    fn create_refuses_absurd_settings() {
        let absurd = KdfParams {
            memory_kib: u32::MAX,
            iterations: 1,
            parallelism: 1,
        };
        assert!(matches!(
            UnlockedVault::create(&pw("x"), absurd, VaultData::default()),
            Err(VaultError::BadKdfParams)
        ));
    }

    #[test]
    fn seal_uses_fresh_nonce() {
        let vault = UnlockedVault::create(&pw("pw"), params(), full_model()).expect("create");
        let a = vault.seal().expect("seal");
        let b = vault.seal().expect("seal");
        assert_ne!(a.as_bytes(), b.as_bytes());
        assert_eq!(a.as_bytes().len(), b.as_bytes().len());
    }

    #[test]
    fn verify_and_change_password() {
        let mut vault =
            UnlockedVault::create(&pw("old password"), params(), full_model()).expect("create");
        let phrase = vault.recovery_phrase().canonical();
        assert!(vault.verify_password(&pw("old password")));
        assert!(!vault.verify_password(&pw("new password")));
        vault
            .change_password(&pw("new password"), params())
            .expect("change");
        assert!(vault.verify_password(&pw("new password")));
        assert!(!vault.verify_password(&pw("old password")));
        let sealed = vault.seal().expect("seal");
        assert!(reopen(&sealed, SlotKind::Password, b"new password").is_ok());
        assert!(matches!(
            reopen(&sealed, SlotKind::Password, b"old password"),
            Err(OpenError::WrongSecret)
        ));
        assert!(reopen(&sealed, SlotKind::Recovery, phrase.as_bytes()).is_ok());
    }

    #[test]
    fn change_password_with_new_settings_applies_to_both_slots() {
        let mut vault = UnlockedVault::create(&pw("old"), params(), full_model()).expect("create");
        let phrase = vault.recovery_phrase().canonical();
        let stronger = KdfParams {
            memory_kib: 128,
            ..params()
        };
        vault.change_password(&pw("new"), stronger).expect("change");
        assert_eq!(vault.kdf_params(), stronger);
        assert_eq!(
            vault.recovery_slot.params, stronger,
            "both slots keep the same cost"
        );
        let sealed = vault.seal().expect("seal");
        assert!(reopen(&sealed, SlotKind::Recovery, phrase.as_bytes()).is_ok());
        assert!(reopen(&sealed, SlotKind::Password, b"new").is_ok());
    }

    /// The data key, unwrapped from a sealed file with the password, as an attacker with an
    /// old copy of the file and the old password would do.
    fn steal_key(sealed: &SealedVault, password: &[u8]) -> (VaultFile, SecretKey) {
        let file = VaultFile::parse(sealed.as_bytes().to_vec()).expect("parse");
        let key = file
            .header
            .password
            .open(SlotKind::Password, password)
            .expect("derive")
            .expect("old password opens the old file");
        (file, key)
    }

    #[test]
    fn change_password_replaces_the_data_key() {
        let mut vault =
            UnlockedVault::create(&pw("old password"), params(), full_model()).expect("create");
        let phrase = vault.recovery_phrase().canonical();
        let old_file = vault.seal().expect("seal");
        vault
            .change_password(&pw("new password"), params())
            .expect("change");
        let new_file = vault.seal().expect("seal");

        let (old, stolen) = steal_key(&old_file, b"old password");
        assert!(
            old.decrypt_body(&stolen).is_some(),
            "sanity: it opens the old file"
        );
        let new = VaultFile::parse(new_file.as_bytes().to_vec()).expect("parse");
        assert!(
            new.decrypt_body(&stolen).is_none(),
            "the old data key must not decrypt the new body"
        );
        assert_ne!(
            new.header.recovery, old.header.recovery,
            "recovery slot re-made"
        );
        assert!(reopen(&new_file, SlotKind::Password, b"new password").is_ok());
        assert!(reopen(&new_file, SlotKind::Recovery, phrase.as_bytes()).is_ok());
    }

    #[test]
    fn with_new_password_leaves_self_untouched() {
        let vault = UnlockedVault::create(&pw("old"), params(), full_model()).expect("create");
        let new = vault
            .with_new_password(&pw("new"), params())
            .expect("new vault");
        assert_eq!(new.source(), VaultSource::Primary);
        assert_eq!(new.data(), vault.data());
        assert_eq!(
            new.recovery_phrase().canonical(),
            vault.recovery_phrase().canonical()
        );
        assert_ne!(new.data_key.as_bytes(), vault.data_key.as_bytes());

        let old_file = vault.seal().expect("seal");
        let new_file = new.seal().expect("seal");
        assert!(vault.verify_password(&pw("old")));
        assert!(reopen(&old_file, SlotKind::Password, b"old").is_ok());
        assert!(matches!(
            reopen(&old_file, SlotKind::Password, b"new"),
            Err(OpenError::WrongSecret)
        ));
        assert!(reopen(&new_file, SlotKind::Password, b"new").is_ok());
        assert!(matches!(
            reopen(&new_file, SlotKind::Password, b"old"),
            Err(OpenError::WrongSecret)
        ));
        let phrase = vault.recovery_phrase().canonical();
        assert!(reopen(&new_file, SlotKind::Recovery, phrase.as_bytes()).is_ok());
        // Refused settings leave nothing half-made.
        let absurd = KdfParams {
            memory_kib: u32::MAX,
            ..params()
        };
        assert!(matches!(
            vault.with_new_password(&pw("x"), absurd),
            Err(VaultError::BadKdfParams)
        ));
    }

    #[test]
    fn rotate_recovery_phrase_replaces_the_data_key() {
        let mut vault = UnlockedVault::create(&pw("pw"), params(), full_model()).expect("create");
        let old_file = vault.seal().expect("seal");
        vault.rotate_recovery_phrase(&pw("pw")).expect("rotate");
        let new_file = vault.seal().expect("seal");
        let (_, stolen) = steal_key(&old_file, b"pw");
        let new = VaultFile::parse(new_file.as_bytes().to_vec()).expect("parse");
        assert!(new.decrypt_body(&stolen).is_none());
        assert!(reopen(&new_file, SlotKind::Password, b"pw").is_ok());
    }

    #[test]
    fn rotate_needs_the_current_password() {
        let mut vault = UnlockedVault::create(&pw("pw"), params(), full_model()).expect("create");
        let before = vault.recovery_phrase().canonical();
        assert!(matches!(
            vault.rotate_recovery_phrase(&pw("not it")),
            Err(UnlockError::WrongPassword)
        ));
        assert_eq!(vault.recovery_phrase().canonical(), before, "unchanged");
        assert!(vault.verify_password(&pw("pw")));
    }

    #[test]
    fn weak_passwords_are_refused_by_the_policy_check() {
        for weak in ["", "password", "short", "aaaaaaaaaaaaaaaa", "password1234"] {
            assert!(
                matches!(
                    check_password(&pw(weak), false),
                    Err(VaultError::WeakPassword)
                ),
                "{weak}"
            );
            assert!(check_password(&pw(weak), true).is_ok());
        }
        assert!(check_password(&pw("correct zebra quantum marmalade"), false).is_ok());
    }

    #[test]
    fn drop_wipes_the_model() {
        // `Drop` calls `data.zeroize()`; check that this empties the model it holds.
        let mut data = full_model();
        data.zeroize();
        assert_eq!(data, VaultData::default());
        drop(UnlockedVault::create(&pw("pw"), params(), full_model()).expect("create"));
    }

    #[test]
    fn rotate_recovery_phrase() {
        let mut vault = UnlockedVault::create(&pw("pw"), params(), full_model()).expect("create");
        let old = vault.recovery_phrase().canonical();
        let new = vault
            .rotate_recovery_phrase(&pw("pw"))
            .expect("rotate")
            .canonical();
        assert_ne!(old, new);
        let sealed = vault.seal().expect("seal");
        assert!(reopen(&sealed, SlotKind::Recovery, new.as_bytes()).is_ok());
        assert!(matches!(
            reopen(&sealed, SlotKind::Recovery, old.as_bytes()),
            Err(OpenError::WrongSecret)
        ));
        assert!(reopen(&sealed, SlotKind::Password, b"pw").is_ok());
        let reopened = reopen(&sealed, SlotKind::Password, b"pw")
            .ok()
            .expect("open");
        assert_eq!(reopened.recovery_phrase().canonical(), new);
    }

    #[test]
    fn data_mut_changes_are_sealed() {
        let mut vault =
            UnlockedVault::create(&pw("pw"), params(), VaultData::default()).expect("create");
        vault
            .data_mut()
            .sessions
            .push(session("added", Auth::Agent));
        let sealed = vault.seal().expect("seal");
        let back = reopen(&sealed, SlotKind::Password, b"pw")
            .ok()
            .expect("open");
        assert_eq!(back.data().sessions.len(), 1);
    }

    #[test]
    fn export_plaintext_covers_every_model_type() {
        let data = full_model();
        let vault = UnlockedVault::create(&pw("pw"), params(), data.clone()).expect("create");
        let text = vault.export_plaintext().expect("export");
        let back: VaultData = serde_json::from_str(text.expose()).expect("valid JSON");
        assert_eq!(back, data);
        assert!(text.expose().contains("pa55-word"));
        assert!(text.expose().contains("keyboard-interactive"));
    }

    /// Seals an arbitrary body with the vault's keys, as a newer or broken build might.
    fn seal_raw(vault: &UnlockedVault, plaintext: &[u8]) -> SealedVault {
        SealedVault {
            bytes: format::seal(
                &vault.password_slot,
                &vault.recovery_slot,
                &vault.data_key,
                plaintext,
            )
            .expect("seal"),
        }
    }

    #[test]
    fn body_schema_999_is_too_new() {
        let vault = UnlockedVault::create(&pw("pw"), params(), full_model()).expect("create");
        let phrase = vault.recovery_phrase().canonical();
        let body = BodyRef {
            schema_version: 999,
            recovery_phrase: &phrase,
            data: &VaultData::default(),
        };
        let plaintext = rmp_serde::to_vec_named(&body).expect("encode");
        let sealed = seal_raw(&vault, &plaintext);
        assert!(matches!(
            reopen(&sealed, SlotKind::Password, b"pw"),
            Err(OpenError::Vault(VaultError::TooNew))
        ));
        // The current version opens.
        let ok = BodyRef {
            schema_version: SCHEMA_VERSION,
            ..body
        };
        let sealed = seal_raw(&vault, &rmp_serde::to_vec_named(&ok).expect("encode"));
        assert!(reopen(&sealed, SlotKind::Password, b"pw").is_ok());
    }

    #[test]
    fn undecodable_body_is_damaged() {
        let vault = UnlockedVault::create(&pw("pw"), params(), full_model()).expect("create");
        for body in [
            &b""[..],
            b"\xc1 not msgpack",
            &rmp_serde::to_vec_named(&5u8).expect("encode"),
        ] {
            let sealed = seal_raw(&vault, body);
            assert!(matches!(
                reopen(&sealed, SlotKind::Password, b"pw"),
                Err(OpenError::BodyDamaged)
            ));
        }
    }

    #[test]
    fn debug_is_redacted() {
        let vault = UnlockedVault::create(&pw("hunter2"), params(), full_model()).expect("create");
        let printed = format!("{vault:?} {:?}", vault.seal().expect("seal"));
        for leak in ["hunter2", "example.net", "operator", "Utrecht", "pa55"] {
            assert!(!printed.contains(leak), "{printed}");
        }
    }
}

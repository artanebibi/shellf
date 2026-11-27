//! The vault file format (decision 015). Hand-written, fixed layout, no serde in the header.
//!
//! All integers are little-endian. Offsets in bytes:
//!
//! ```text
//! offset  size  field
//!      0     8  magic "SHELLFVT"
//!      8     2  format version, u16 = 1
//!     10   116  password slot
//!    126   116  recovery slot
//!    242    24  body nonce (XChaCha20-Poly1305)
//!    266     8  body length, u64 (ciphertext including the 16-byte tag)
//!    274     -  body: exactly `body length` bytes, nothing after it
//!
//! slot (116 bytes):
//!      0     4  Argon2id memory in KiB, u32
//!      4     4  Argon2id passes, u32
//!      8     4  Argon2id lanes, u32
//!     12    32  salt
//!     44    24  nonce for the key wrap
//!     68    48  wrapped data key: 32 bytes ciphertext + 16-byte tag
//! ```
//!
//! - Key derivation: Argon2id version 0x13, 32-byte output, from the master password
//!   (UTF-8) or the canonical recovery phrase (12 lower-case words joined by single spaces).
//! - Key wrap: XChaCha20-Poly1305 of the 32-byte data key under the derived key, with
//!   associated data `magic ‖ version ‖ label ‖ KDF settings (12 bytes) ‖ salt`, where the
//!   label is the 8 ASCII bytes `password` or `recovery`. So slots cannot be swapped and
//!   their settings and salt cannot be changed.
//! - Body: XChaCha20-Poly1305 under the data key with the body nonce; associated data is
//!   the whole 274-byte header. Plaintext is MessagePack with named fields of
//!   `{ schema_version: u32, recovery_phrase: string, data: VaultData }`.
//!
//! Every salt and nonce is fresh OS randomness; `seal` draws a new body nonce every time.

use chacha20poly1305::aead::AeadInOut;
use chacha20poly1305::{KeyInit, Tag, XChaCha20Poly1305, XNonce};
use zeroize::{Zeroize, Zeroizing};

use crate::error::VaultError;
use crate::kdf::{self, KdfParams};
use crate::key::{KEY_LEN, SecretKey};

/// The first 8 bytes of every vault file.
pub(crate) const MAGIC: [u8; 8] = *b"SHELLFVT";
/// The only format version this build writes and reads.
pub(crate) const FORMAT_VERSION: u16 = 1;

pub(crate) const SALT_LEN: usize = 32;
pub(crate) const NONCE_LEN: usize = 24;
pub(crate) const TAG_LEN: usize = 16;
const WRAPPED_LEN: usize = KEY_LEN + TAG_LEN;
const KDF_LEN: usize = 12;
const SLOT_LEN: usize = KDF_LEN + SALT_LEN + NONCE_LEN + WRAPPED_LEN;
const PREFIX_LEN: usize = 8 + 2;
/// Offset of the password slot.
pub(crate) const PASSWORD_SLOT_OFFSET: usize = PREFIX_LEN;
/// Offset of the recovery slot.
pub(crate) const RECOVERY_SLOT_OFFSET: usize = PASSWORD_SLOT_OFFSET + SLOT_LEN;
const BODY_NONCE_OFFSET: usize = RECOVERY_SLOT_OFFSET + SLOT_LEN;
const BODY_LEN_OFFSET: usize = BODY_NONCE_OFFSET + NONCE_LEN;
/// Length of the plain header.
pub(crate) const HEADER_LEN: usize = BODY_LEN_OFFSET + 8;
/// Largest vault file read from disk (64 MiB); anything bigger is refused as damaged
/// before it is read.
pub(crate) const MAX_FILE_LEN: u64 = 64 * 1024 * 1024;

/// Refuses a vault file image that could not be read back (bigger than [`MAX_FILE_LEN`]).
pub(crate) fn check_file_len(len: usize) -> Result<(), crate::error::VaultError> {
    if len as u64 > MAX_FILE_LEN {
        Err(crate::error::VaultError::TooLarge)
    } else {
        Ok(())
    }
}

/// Which key slot: the label is bound into the wrap's associated data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotKind {
    Password,
    Recovery,
}

impl SlotKind {
    fn label(self) -> &'static [u8; 8] {
        match self {
            SlotKind::Password => b"password",
            SlotKind::Recovery => b"recovery",
        }
    }
}

/// One wrapped copy of the data key. Holds no secrets (the wrap is encrypted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Slot {
    pub(crate) params: KdfParams,
    salt: [u8; SALT_LEN],
    nonce: [u8; NONCE_LEN],
    wrapped: [u8; WRAPPED_LEN],
}

impl Slot {
    /// Derives a key from `secret` with fresh salt and wraps `data_key` with it. *Slow.*
    pub(crate) fn create(
        kind: SlotKind,
        secret: &[u8],
        params: KdfParams,
        data_key: &SecretKey,
    ) -> Result<Self, VaultError> {
        let salt = crate::random::array::<SALT_LEN>()?;
        let nonce = crate::random::array::<NONCE_LEN>()?;
        let kek = kdf::derive_key(params, secret, &salt)?;
        let ad = slot_ad(kind, params, &salt);
        let mut wrapped = [0u8; WRAPPED_LEN];
        wrapped[..KEY_LEN].copy_from_slice(data_key.as_bytes());
        let (body, tag_out) = wrapped.split_at_mut(KEY_LEN);
        match cipher(&kek)?.encrypt_inout_detached(&XNonce::from(nonce), &ad, body.into()) {
            Ok(tag) => tag_out.copy_from_slice(&tag),
            Err(_) => {
                wrapped.zeroize();
                return Err(VaultError::Crypto);
            }
        }
        Ok(Self {
            params,
            salt,
            nonce,
            wrapped,
        })
    }

    /// Derives a key from `secret` and unwraps the data key. `Ok(None)` means the secret is
    /// wrong (or the slot was changed). *Slow.*
    pub(crate) fn open(
        &self,
        kind: SlotKind,
        secret: &[u8],
    ) -> Result<Option<SecretKey>, VaultError> {
        let kek = kdf::derive_key(self.params, secret, &self.salt)?;
        let ad = slot_ad(kind, self.params, &self.salt);
        let mut key = SecretKey::zeroed();
        key.as_mut_bytes().copy_from_slice(&self.wrapped[..KEY_LEN]);
        let tag = Tag::try_from(&self.wrapped[KEY_LEN..]).map_err(|_| VaultError::Crypto)?;
        let opened = cipher(&kek)?.decrypt_inout_detached(
            &XNonce::from(self.nonce),
            &ad,
            key.as_mut_bytes().into(),
            &tag,
        );
        Ok(opened.ok().map(|()| key))
    }

    fn encode_into(&self, out: &mut [u8]) {
        out[0..4].copy_from_slice(&self.params.memory_kib.to_le_bytes());
        out[4..8].copy_from_slice(&self.params.iterations.to_le_bytes());
        out[8..12].copy_from_slice(&self.params.parallelism.to_le_bytes());
        out[12..44].copy_from_slice(&self.salt);
        out[44..68].copy_from_slice(&self.nonce);
        out[68..116].copy_from_slice(&self.wrapped);
    }

    fn decode(bytes: &[u8]) -> Self {
        let params = KdfParams {
            memory_kib: u32_at(bytes, 0),
            iterations: u32_at(bytes, 4),
            parallelism: u32_at(bytes, 8),
        };
        Self {
            params,
            salt: array_at(bytes, 12),
            nonce: array_at(bytes, 44),
            wrapped: array_at(bytes, 68),
        }
    }
}

/// The plain header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) password: Slot,
    pub(crate) recovery: Slot,
    body_nonce: [u8; NONCE_LEN],
    body_len: u64,
}

impl Header {
    fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..8].copy_from_slice(&MAGIC);
        out[8..10].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        self.password
            .encode_into(&mut out[PASSWORD_SLOT_OFFSET..RECOVERY_SLOT_OFFSET]);
        self.recovery
            .encode_into(&mut out[RECOVERY_SLOT_OFFSET..BODY_NONCE_OFFSET]);
        out[BODY_NONCE_OFFSET..BODY_LEN_OFFSET].copy_from_slice(&self.body_nonce);
        out[BODY_LEN_OFFSET..HEADER_LEN].copy_from_slice(&self.body_len.to_le_bytes());
        out
    }
}

/// A complete vault file whose header parsed and whose length matches. Still encrypted.
#[derive(Clone)]
pub(crate) struct VaultFile {
    bytes: Vec<u8>,
    pub(crate) header: Header,
}

impl std::fmt::Debug for VaultFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultFile")
            .field("len", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl VaultFile {
    /// Strict parse: magic, version, settings within limits, exact length.
    pub(crate) fn parse(bytes: Vec<u8>) -> Result<Self, VaultError> {
        let header = parse_header(&bytes)?;
        Ok(Self { bytes, header })
    }

    /// The whole file.
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Decrypts the body with the data key. `None` if authentication fails.
    pub(crate) fn decrypt_body(&self, data_key: &SecretKey) -> Option<Zeroizing<Vec<u8>>> {
        let body = &self.bytes[HEADER_LEN..];
        let (ciphertext, tag) = body.split_at(body.len() - TAG_LEN);
        let tag = Tag::try_from(tag).ok()?;
        let mut plaintext = Zeroizing::new(ciphertext.to_vec());
        cipher(data_key)
            .ok()?
            .decrypt_inout_detached(
                &XNonce::from(self.header.body_nonce),
                &self.bytes[..HEADER_LEN],
                plaintext.as_mut_slice().into(),
                &tag,
            )
            .ok()?;
        Some(plaintext)
    }
}

/// Parses and checks the header of a complete file.
pub(crate) fn parse_header(bytes: &[u8]) -> Result<Header, VaultError> {
    if bytes.len() < PREFIX_LEN || bytes[..8] != MAGIC {
        return Err(VaultError::Damaged);
    }
    let version = u16::from_le_bytes([bytes[8], bytes[9]]);
    if version > FORMAT_VERSION {
        return Err(VaultError::TooNew);
    }
    if version != FORMAT_VERSION || bytes.len() < HEADER_LEN {
        return Err(VaultError::Damaged);
    }
    let header = Header {
        password: Slot::decode(&bytes[PASSWORD_SLOT_OFFSET..RECOVERY_SLOT_OFFSET]),
        recovery: Slot::decode(&bytes[RECOVERY_SLOT_OFFSET..BODY_NONCE_OFFSET]),
        body_nonce: array_at(bytes, BODY_NONCE_OFFSET),
        body_len: u64::from_le_bytes(array_at(bytes, BODY_LEN_OFFSET)),
    };
    header.password.params.to_argon2()?;
    header.recovery.params.to_argon2()?;
    let actual = (bytes.len() - HEADER_LEN) as u64;
    if header.body_len != actual || actual < TAG_LEN as u64 {
        return Err(VaultError::Damaged);
    }
    Ok(header)
}

/// Encrypts `plaintext` under `data_key` with a fresh body nonce, giving the file bytes.
pub(crate) fn seal(
    password: &Slot,
    recovery: &Slot,
    data_key: &SecretKey,
    plaintext: &[u8],
) -> Result<Vec<u8>, VaultError> {
    let header = Header {
        password: password.clone(),
        recovery: recovery.clone(),
        body_nonce: crate::random::array::<NONCE_LEN>()?,
        body_len: (plaintext.len() + TAG_LEN) as u64,
    };
    let header_bytes = header.encode();
    let mut out = Vec::with_capacity(HEADER_LEN + plaintext.len() + TAG_LEN);
    out.extend_from_slice(&header_bytes);
    out.extend_from_slice(plaintext);
    let result = cipher(data_key).and_then(|c| {
        c.encrypt_inout_detached(
            &XNonce::from(header.body_nonce),
            &header_bytes,
            (&mut out[HEADER_LEN..]).into(),
        )
        .map_err(|_| VaultError::Crypto)
    });
    match result {
        Ok(tag) => {
            out.extend_from_slice(&tag);
            Ok(out)
        }
        Err(err) => {
            // The buffer still holds plaintext.
            out.zeroize();
            Err(err)
        }
    }
}

fn cipher(key: &SecretKey) -> Result<XChaCha20Poly1305, VaultError> {
    XChaCha20Poly1305::new_from_slice(key.as_bytes()).map_err(|_| VaultError::Crypto)
}

fn slot_ad(kind: SlotKind, params: KdfParams, salt: &[u8; SALT_LEN]) -> [u8; 30 + SALT_LEN] {
    let mut ad = [0u8; 30 + SALT_LEN];
    ad[0..8].copy_from_slice(&MAGIC);
    ad[8..10].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    ad[10..18].copy_from_slice(kind.label());
    ad[18..22].copy_from_slice(&params.memory_kib.to_le_bytes());
    ad[22..26].copy_from_slice(&params.iterations.to_le_bytes());
    ad[26..30].copy_from_slice(&params.parallelism.to_le_bytes());
    ad[30..].copy_from_slice(salt);
    ad
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(array_at(bytes, at))
}

fn array_at<const N: usize>(bytes: &[u8], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes[at..at + N]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> KdfParams {
        KdfParams::insecure_for_tests()
    }

    fn sample(plaintext: &[u8]) -> (SecretKey, Vec<u8>) {
        let key = SecretKey::random().expect("key");
        let pw = Slot::create(SlotKind::Password, b"pw", params(), &key).expect("slot");
        let rc = Slot::create(SlotKind::Recovery, b"rc", params(), &key).expect("slot");
        let bytes = seal(&pw, &rc, &key, plaintext).expect("seal");
        (key, bytes)
    }

    #[test]
    fn layout_sizes() {
        assert_eq!(SLOT_LEN, 116);
        assert_eq!(HEADER_LEN, 274);
        let (_, bytes) = sample(b"hello");
        assert_eq!(bytes.len(), HEADER_LEN + 5 + TAG_LEN);
        assert_eq!(&bytes[..8], b"SHELLFVT");
        assert_eq!(&bytes[8..10], &[1, 0]);
        assert_eq!(&bytes[10..14], &64u32.to_le_bytes());
        assert_eq!(&bytes[BODY_LEN_OFFSET..HEADER_LEN], &21u64.to_le_bytes());
    }

    #[test]
    fn header_round_trip() {
        let (_, bytes) = sample(b"data");
        let header = parse_header(&bytes).expect("parse");
        assert_eq!(header.encode().as_slice(), &bytes[..HEADER_LEN]);
    }

    #[test]
    fn slots_open_and_bind_their_kind() {
        let key = SecretKey::random().expect("key");
        let slot = Slot::create(SlotKind::Password, b"secret", params(), &key).expect("slot");
        let opened = slot
            .open(SlotKind::Password, b"secret")
            .expect("open")
            .expect("right secret");
        assert_eq!(opened.as_bytes(), key.as_bytes());
        assert!(
            slot.open(SlotKind::Password, b"Secret")
                .expect("open")
                .is_none()
        );
        // The same slot presented as the recovery slot does not open.
        assert!(
            slot.open(SlotKind::Recovery, b"secret")
                .expect("open")
                .is_none()
        );
    }

    #[test]
    fn body_decrypts_and_nonces_are_fresh() {
        let key = SecretKey::random().expect("key");
        let pw = Slot::create(SlotKind::Password, b"pw", params(), &key).expect("slot");
        let rc = Slot::create(SlotKind::Recovery, b"rc", params(), &key).expect("slot");
        assert_ne!(pw.salt, rc.salt);
        let a = seal(&pw, &rc, &key, b"plaintext body").expect("seal");
        let b = seal(&pw, &rc, &key, b"plaintext body").expect("seal");
        assert_ne!(
            a[BODY_NONCE_OFFSET..BODY_LEN_OFFSET],
            b[BODY_NONCE_OFFSET..BODY_LEN_OFFSET]
        );
        assert_ne!(a[HEADER_LEN..], b[HEADER_LEN..]);
        let file = VaultFile::parse(a).expect("parse");
        assert_eq!(
            file.decrypt_body(&key).expect("decrypt").as_slice(),
            b"plaintext body"
        );
        let other = SecretKey::random().expect("key");
        assert!(file.decrypt_body(&other).is_none());
    }

    #[test]
    fn strict_length_checks() {
        let (_, bytes) = sample(b"body");
        for len in 0..bytes.len() {
            assert!(parse_header(&bytes[..len]).is_err(), "truncated to {len}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(matches!(parse_header(&longer), Err(VaultError::Damaged)));
        assert!(parse_header(&bytes).is_ok());
    }

    #[test]
    fn versions_and_magic() {
        let (_, bytes) = sample(b"body");
        let mut v2 = bytes.clone();
        v2[8..10].copy_from_slice(&2u16.to_le_bytes());
        assert!(matches!(parse_header(&v2), Err(VaultError::TooNew)));
        let mut v0 = bytes.clone();
        v0[8..10].copy_from_slice(&0u16.to_le_bytes());
        assert!(matches!(parse_header(&v0), Err(VaultError::Damaged)));
        let mut magic = bytes;
        magic[0] = b'X';
        assert!(matches!(parse_header(&magic), Err(VaultError::Damaged)));
    }

    #[test]
    fn absurd_kdf_settings_are_refused() {
        let (_, bytes) = sample(b"body");
        for (offset, value) in [
            (PASSWORD_SLOT_OFFSET, u32::MAX),
            (PASSWORD_SLOT_OFFSET + 4, 1_000_000),
            (PASSWORD_SLOT_OFFSET + 8, 1000),
            (PASSWORD_SLOT_OFFSET + 4, 0),
            (RECOVERY_SLOT_OFFSET, 5 * 1024 * 1024),
        ] {
            let mut bad = bytes.clone();
            bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(
                matches!(parse_header(&bad), Err(VaultError::BadKdfParams)),
                "{offset} = {value}"
            );
        }
    }

    #[test]
    fn file_length_limit_matches_the_read_limit() {
        assert!(check_file_len(MAX_FILE_LEN as usize).is_ok());
        assert!(matches!(
            check_file_len(MAX_FILE_LEN as usize + 1),
            Err(crate::error::VaultError::TooLarge)
        ));
    }
}

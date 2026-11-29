//! The file behind "open shellf without the master password on this Windows account"
//! (decision 144, owner feedback item 8): `device-unlock.bin` in the data folder holds the
//! vault's data key protected by Windows DPAPI for the current Windows user.
//!
//! Layout: the magic `SHDU`, a format version byte, then the DPAPI blob. The blob alone is
//! useless on another PC or Windows account, and DPAPI also needs [`ENTROPY`]. A password
//! change replaces the data key (decision 037), so the app writes the file again then (or
//! removes it if that fails); a stale file simply no longer opens the vault, and the
//! password screen shows.

/// Extra DPAPI input chosen by shellf: another program running as the same Windows user
/// cannot unprotect the blob with a plain call.
pub const ENTROPY: &[u8] = b"shellf device unlock v1";

const MAGIC: &[u8; 4] = b"SHDU";
const VERSION: u8 = 1;
/// A DPAPI blob of a 32-byte key is a few hundred bytes; anything far larger is not ours.
const MAX_BLOB: usize = 16 * 1024;

/// The file's bytes for a DPAPI `blob`.
pub fn encode(blob: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(MAGIC.len() + 1 + blob.len());
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(blob);
    out
}

/// The DPAPI blob in a file's bytes; `None` if it is not a file shellf wrote.
pub fn decode(bytes: &[u8]) -> Option<&[u8]> {
    let rest = bytes.strip_prefix(MAGIC.as_slice())?;
    let (&version, blob) = rest.split_first()?;
    (version == VERSION && !blob.is_empty() && blob.len() <= MAX_BLOB).then_some(blob)
}

/// The one plain sentence shown when switching the option on.
pub const WARNING: &str = "Anyone who can sign in to this Windows account can open shellf \
                           and see your sessions and saved passwords.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_rejects() {
        let file = encode(b"blob bytes");
        assert_eq!(decode(&file), Some(b"blob bytes".as_slice()));
        assert_eq!(decode(b"SHDU\x01"), None);
        assert_eq!(decode(b"SHDU\x02abc"), None);
        assert_eq!(decode(b"XXXX\x01abc"), None);
        assert_eq!(decode(b""), None);
        assert_eq!(decode(&encode(&vec![0; MAX_BLOB + 1])), None);
    }
}

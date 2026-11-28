//! The algorithms each session offers (spec "Security": modern only; old ones only with the
//! per-session "allow legacy" switch). Every list lives here so it can be reviewed in one place.

use std::borrow::Cow;

use russh::keys::{Algorithm, EcdsaCurve, HashAlg};
use russh::{Preferred, cipher, compression, kex, mac};

/// Key exchange, most preferred first. The last two entries are protocol extensions (RFC 8308
/// `ext-info-c`, needed for `server-sig-algs`, and OpenSSH strict key exchange against the
/// Terrapin attack), not algorithms.
const KEX_MODERN: &[kex::Name] = &[
    kex::MLKEM768X25519_SHA256,
    kex::CURVE25519,
    kex::CURVE25519_PRE_RFC_8731,
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
];

/// With "allow legacy": NIST curves, finite-field groups (SHA-2 first) and SHA-1 exchanges.
const KEX_LEGACY: &[kex::Name] = &[
    kex::MLKEM768X25519_SHA256,
    kex::CURVE25519,
    kex::CURVE25519_PRE_RFC_8731,
    kex::ECDH_SHA2_NISTP256,
    kex::ECDH_SHA2_NISTP384,
    kex::ECDH_SHA2_NISTP521,
    kex::DH_GEX_SHA256,
    kex::DH_G16_SHA512,
    kex::DH_G18_SHA512,
    kex::DH_G14_SHA256,
    kex::DH_GEX_SHA1,
    kex::DH_G14_SHA1,
    kex::DH_G1_SHA1,
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
];

/// Host key and signature algorithms: Ed25519, ECDSA and RSA with SHA-2.
const KEY_MODERN: &[Algorithm] = &[
    Algorithm::Ed25519,
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP256,
    },
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP384,
    },
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP521,
    },
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha512),
    },
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha256),
    },
];

/// With "allow legacy" also `ssh-rsa` (RSA with SHA-1).
const KEY_LEGACY: &[Algorithm] = &[
    Algorithm::Ed25519,
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP256,
    },
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP384,
    },
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP521,
    },
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha512),
    },
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha256),
    },
    Algorithm::Rsa { hash: None },
];

/// Authenticated ciphers first; AES-CTR for servers without them (paired with SHA-2 MACs).
const CIPHER_MODERN: &[cipher::Name] = &[
    cipher::CHACHA20_POLY1305,
    cipher::AES_256_GCM,
    cipher::AES_128_GCM,
    cipher::AES_256_CTR,
    cipher::AES_192_CTR,
    cipher::AES_128_CTR,
];

/// With "allow legacy" also the CBC modes.
const CIPHER_LEGACY: &[cipher::Name] = &[
    cipher::CHACHA20_POLY1305,
    cipher::AES_256_GCM,
    cipher::AES_128_GCM,
    cipher::AES_256_CTR,
    cipher::AES_192_CTR,
    cipher::AES_128_CTR,
    cipher::AES_256_CBC,
    cipher::AES_192_CBC,
    cipher::AES_128_CBC,
];

/// SHA-2 HMACs, encrypt-then-MAC first (only used with AES-CTR; the AEAD ciphers need none).
const MAC_MODERN: &[mac::Name] = &[
    mac::HMAC_SHA512_ETM,
    mac::HMAC_SHA256_ETM,
    mac::HMAC_SHA512,
    mac::HMAC_SHA256,
];

/// With "allow legacy" also `hmac-sha1`.
const MAC_LEGACY: &[mac::Name] = &[
    mac::HMAC_SHA512_ETM,
    mac::HMAC_SHA256_ETM,
    mac::HMAC_SHA512,
    mac::HMAC_SHA256,
    mac::HMAC_SHA1_ETM,
    mac::HMAC_SHA1,
];

/// Without the session's compression switch: no compression.
const COMPRESSION_OFF: &[compression::Name] = &[compression::NONE];

/// With the switch: zlib after login (`zlib@openssh.com`, what OpenSSH servers offer by
/// default), then zlib from the start, then none for servers without compression.
const COMPRESSION_ON: &[compression::Name] = &[
    compression::ZLIB_LEGACY,
    compression::ZLIB,
    compression::NONE,
];

/// The algorithm preferences for one session; `compress` is the session's compression switch.
pub(crate) fn preferred(allow_legacy: bool, compress: bool) -> Preferred {
    let (kex, key, cipher, mac) = if allow_legacy {
        (KEX_LEGACY, KEY_LEGACY, CIPHER_LEGACY, MAC_LEGACY)
    } else {
        (KEX_MODERN, KEY_MODERN, CIPHER_MODERN, MAC_MODERN)
    };
    Preferred {
        kex: Cow::Borrowed(kex),
        key: Cow::Borrowed(key),
        host_key_certificates: Cow::Borrowed(&[]),
        cipher: Cow::Borrowed(cipher),
        mac: Cow::Borrowed(mac),
        compression: Cow::Borrowed(if compress {
            COMPRESSION_ON
        } else {
            COMPRESSION_OFF
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kex_names(p: &Preferred) -> Vec<String> {
        p.kex.iter().map(|n| n.as_ref().to_owned()).collect()
    }
    fn key_names(p: &Preferred) -> Vec<String> {
        p.key.iter().map(|a| a.to_string()).collect()
    }
    fn cipher_names(p: &Preferred) -> Vec<String> {
        p.cipher.iter().map(|n| n.as_ref().to_owned()).collect()
    }
    fn mac_names(p: &Preferred) -> Vec<String> {
        p.mac.iter().map(|n| n.as_ref().to_owned()).collect()
    }

    #[test]
    fn modern_mode_offers_exactly_the_modern_lists() {
        let p = preferred(false, false);
        assert_eq!(
            kex_names(&p),
            [
                "mlkem768x25519-sha256",
                "curve25519-sha256",
                "curve25519-sha256@libssh.org",
                "ext-info-c",
                "kex-strict-c-v00@openssh.com",
            ]
        );
        assert_eq!(
            key_names(&p),
            [
                "ssh-ed25519",
                "ecdsa-sha2-nistp256",
                "ecdsa-sha2-nistp384",
                "ecdsa-sha2-nistp521",
                "rsa-sha2-512",
                "rsa-sha2-256",
            ]
        );
        assert_eq!(
            cipher_names(&p),
            [
                "chacha20-poly1305@openssh.com",
                "aes256-gcm@openssh.com",
                "aes128-gcm@openssh.com",
                "aes256-ctr",
                "aes192-ctr",
                "aes128-ctr",
            ]
        );
        assert_eq!(
            mac_names(&p),
            [
                "hmac-sha2-512-etm@openssh.com",
                "hmac-sha2-256-etm@openssh.com",
                "hmac-sha2-512",
                "hmac-sha2-256",
            ]
        );
        assert!(p.host_key_certificates.is_empty());
        let compression: Vec<&str> = p.compression.iter().map(|n| n.as_ref()).collect();
        assert_eq!(compression, ["none"]);
    }

    #[test]
    fn modern_mode_has_no_sha1_cbc_or_ssh_rsa() {
        let p = preferred(false, false);
        let all: Vec<String> = [
            kex_names(&p),
            key_names(&p),
            cipher_names(&p),
            mac_names(&p),
        ]
        .concat();
        for name in &all {
            assert!(!name.contains("sha1"), "{name}");
            assert!(!name.contains("cbc"), "{name}");
            assert_ne!(name, "ssh-rsa");
            assert!(!name.contains("group1-"), "{name}");
        }
    }

    #[test]
    fn legacy_mode_adds_the_old_algorithms_after_the_modern_ones() {
        let modern = preferred(false, false);
        let legacy = preferred(true, false);
        let kex = kex_names(&legacy);
        for name in [
            "diffie-hellman-group14-sha1",
            "diffie-hellman-group-exchange-sha1",
            "diffie-hellman-group1-sha1",
        ] {
            assert!(kex.iter().any(|k| k == name), "{name}");
        }
        assert!(key_names(&legacy).iter().any(|k| k == "ssh-rsa"));
        assert_eq!(
            key_names(&legacy).last().map(String::as_str),
            Some("ssh-rsa")
        );
        assert!(cipher_names(&legacy).iter().any(|c| c == "aes256-cbc"));
        assert!(mac_names(&legacy).iter().any(|m| m == "hmac-sha1"));
        // The modern algorithms keep their places at the front.
        assert_eq!(kex_names(&legacy)[..3], kex_names(&modern)[..3]);
        assert_eq!(key_names(&legacy)[..6], key_names(&modern)[..]);
        assert_eq!(cipher_names(&legacy)[..6], cipher_names(&modern)[..]);
        assert_eq!(mac_names(&legacy)[..4], mac_names(&modern)[..]);
    }

    #[test]
    fn both_modes_keep_the_protocol_extensions() {
        for legacy in [false, true] {
            let kex = kex_names(&preferred(legacy, false));
            assert!(kex.iter().any(|k| k == "ext-info-c"));
            assert!(kex.iter().any(|k| k == "kex-strict-c-v00@openssh.com"));
        }
    }

    #[test]
    fn compression_switch_offers_zlib_then_none() {
        for legacy in [false, true] {
            let on = preferred(legacy, true);
            let names: Vec<&str> = on.compression.iter().map(|n| n.as_ref()).collect();
            assert_eq!(names, ["zlib@openssh.com", "zlib", "none"]);
            let off = preferred(legacy, false);
            let names: Vec<&str> = off.compression.iter().map(|n| n.as_ref()).collect();
            assert_eq!(names, ["none"]);
        }
    }
}

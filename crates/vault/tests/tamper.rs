//! Spec Security: "Any change to the file is detected and refused."

use shellf_core::{Auth, CountryCode, Location, SecretString, Session, SessionId, VaultData};
use shellf_vault::{
    KdfParams, RecoveryPhrase, UnlockError, UnlockedVault, VaultError, VaultSource, VaultStore,
};

const PASSWORD: &str = "tamper test password";

fn sealed_file() -> (Vec<u8>, RecoveryPhrase) {
    let data = VaultData {
        sessions: vec![Session {
            id: SessionId::new(),
            folder: None,
            name: "box".into(),
            host: "10.9.8.7".into(),
            port: 22,
            user: "root".into(),
            icon: None,
            color: None,
            connection: Default::default(),
            on_login: Default::default(),
            look: Default::default(),
            keys: Default::default(),
            network: Default::default(),
            files: Default::default(),
            status: Default::default(),
            tags: Vec::new(),
            location: Location::country(CountryCode::parse("FR").expect("valid")),
            auth: Auth::Agent,
        }],
        ..VaultData::default()
    };
    let vault = UnlockedVault::create(
        &SecretString::from(PASSWORD),
        KdfParams::insecure_for_tests(),
        data,
    )
    .expect("create");
    let phrase = RecoveryPhrase::parse(&vault.recovery_phrase().words().join(" ")).expect("parse");
    (vault.seal().expect("seal").as_bytes().to_vec(), phrase)
}

fn try_both(dir: &std::path::Path, bytes: &[u8], phrase: &RecoveryPhrase) -> [bool; 2] {
    let path = dir.join("candidate.bin");
    std::fs::write(&path, bytes).expect("write");
    match VaultStore::load_external(&path) {
        Err(_) => [false, false],
        Ok(locked) => [
            locked
                .unlock_with_password(&SecretString::from(PASSWORD))
                .is_ok(),
            locked.unlock_with_recovery(phrase).is_ok(),
        ],
    }
}

#[test]
fn every_flipped_byte_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (bytes, phrase) = sealed_file();
    assert_eq!(try_both(dir.path(), &bytes, &phrase), [true, true]);
    for i in 0..bytes.len() {
        for mask in [0x01u8, 0xFF] {
            let mut bad = bytes.clone();
            bad[i] ^= mask;
            assert_eq!(
                try_both(dir.path(), &bad, &phrase),
                [false, false],
                "byte {i} ^ {mask:#x} was not detected"
            );
        }
    }
}

#[test]
fn password_slot_damage_reads_as_wrong_password() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (bytes, _) = sealed_file();
    // Salt, nonce and wrapped key of the password slot (offsets 22..126).
    for i in 22..126 {
        let mut bad = bytes.clone();
        bad[i] ^= 0x01;
        let path = dir.path().join("candidate.bin");
        std::fs::write(&path, &bad).expect("write");
        let locked = VaultStore::load_external(&path).expect("header still parses");
        assert!(
            matches!(
                locked.unlock_with_password(&SecretString::from(PASSWORD)),
                Err(UnlockError::WrongPassword)
            ),
            "byte {i}"
        );
    }
}

#[test]
fn truncation_and_trailing_bytes_are_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (bytes, _) = sealed_file();
    let path = dir.path().join("candidate.bin");
    for len in 0..bytes.len() {
        std::fs::write(&path, &bytes[..len]).expect("write");
        assert!(
            matches!(VaultStore::load_external(&path), Err(VaultError::Damaged)),
            "truncated to {len}"
        );
    }
    for extra in [&[0u8][..], b"trailing", &[0u8; 4096]] {
        let mut longer = bytes.clone();
        longer.extend_from_slice(extra);
        std::fs::write(&path, &longer).expect("write");
        assert!(matches!(
            VaultStore::load_external(&path),
            Err(VaultError::Damaged)
        ));
    }
}

#[test]
fn format_version_2_is_too_new() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut bytes, _) = sealed_file();
    bytes[8..10].copy_from_slice(&2u16.to_le_bytes());
    let path = dir.path().join("v2.bin");
    std::fs::write(&path, &bytes).expect("write");
    assert!(matches!(
        VaultStore::load_external(&path),
        Err(VaultError::TooNew)
    ));
}

#[test]
fn absurd_kdf_settings_are_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (bytes, _) = sealed_file();
    let path = dir.path().join("absurd.bin");
    // Password slot memory = 1 GiB + 1 KiB, passes = 33 or 1000, lanes = 0.
    for (offset, value) in [(10, 1024 * 1024 + 1), (14, 33), (14, 1000), (18, 0u32)] {
        let mut bad = bytes.clone();
        bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        std::fs::write(&path, &bad).expect("write");
        assert!(
            matches!(
                VaultStore::load_external(&path),
                Err(VaultError::BadKdfParams)
            ),
            "offset {offset}"
        );
    }
}

#[test]
fn external_restore_reports_its_source() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (bytes, phrase) = sealed_file();
    let path = dir.path().join("backup.bin");
    std::fs::write(&path, &bytes).expect("write");
    let locked = VaultStore::load_external(&path).expect("load");
    let vault = locked.unlock_with_recovery(&phrase).expect("unlock");
    assert_eq!(vault.source(), VaultSource::External);
    assert_eq!(vault.data().sessions[0].host, "10.9.8.7");
}

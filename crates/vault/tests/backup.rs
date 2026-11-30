//! Spec F9 Backup: an encrypted backup file opens on another PC with the master password it
//! was made with, or the recovery key; restoring keeps the old vault encrypted.

use shellf_core::paths::DataDir;
use shellf_core::{SecretString, VaultData};
use shellf_vault::{
    BackupPolicy, KdfParams, RecoveryPhrase, UnlockError, UnlockedVault, VaultError, VaultSource,
    VaultStore,
};

fn pw(s: &str) -> SecretString {
    SecretString::from(s)
}

fn vault(password: &str, marker: &str) -> UnlockedVault {
    let mut data = VaultData::default();
    data.macros.push(shellf_core::Macro {
        id: shellf_core::MacroId::new(),
        name: marker.into(),
        text: String::new(),
    });
    UnlockedVault::create(&pw(password), KdfParams::insecure_for_tests(), data).expect("create")
}

fn marker(v: &UnlockedVault) -> &str {
    &v.data().macros[0].name
}

#[test]
fn backup_opens_with_the_password_it_was_made_with_and_the_recovery_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("shellf-backup-2026-11-30.shellfbak");
    let mut v = vault("old password", "before");
    VaultStore::export_backup(&v.seal().expect("seal"), &file).expect("export");
    let phrase = RecoveryPhrase::parse(&v.recovery_phrase().words().join(" ")).expect("phrase");
    // A later password change does not change the backup.
    v.change_password(&pw("new password"), KdfParams::insecure_for_tests())
        .expect("change");

    let locked = VaultStore::load_external(&file).expect("load");
    assert!(matches!(
        locked.unlock_with_password(&pw("new password")),
        Err(UnlockError::WrongPassword)
    ));
    let opened = locked
        .unlock_with_password(&pw("old password"))
        .expect("old password opens it");
    assert_eq!(opened.source(), VaultSource::External);
    assert_eq!(marker(&opened), "before");
    let by_phrase = locked.unlock_with_recovery(&phrase).expect("recovery key");
    assert_eq!(marker(&by_phrase), "before");

    let other = vault("x", "other");
    let wrong = RecoveryPhrase::parse(&other.recovery_phrase().words().join(" ")).expect("p");
    assert!(matches!(
        locked.unlock_with_recovery(&wrong),
        Err(UnlockError::WrongRecoveryKey)
    ));
    assert!(
        !dir.path()
            .join("shellf-backup-2026-11-30.shellfbak.tmp")
            .exists()
    );
}

#[test]
fn damaged_missing_and_too_large_backups_are_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("b.shellfbak");
    let v = vault("pw", "m");
    VaultStore::export_backup(&v.seal().expect("seal"), &file).expect("export");
    let mut bytes = std::fs::read(&file).expect("read");
    let last = bytes.len() - 1;
    bytes[last] ^= 0x40;
    std::fs::write(&file, &bytes).expect("write");
    let locked = VaultStore::load_external(&file).expect("still parses");
    assert!(matches!(
        locked.unlock_with_password(&pw("pw")),
        Err(UnlockError::Vault(VaultError::Damaged))
    ));

    std::fs::write(&file, b"not a vault at all").expect("write");
    assert!(matches!(
        VaultStore::load_external(&file),
        Err(VaultError::Damaged)
    ));

    let big = std::fs::File::create(&file).expect("create");
    big.set_len(65 * 1024 * 1024).expect("sparse file");
    assert!(matches!(
        VaultStore::load_external(&file),
        Err(VaultError::Damaged)
    ));

    assert!(matches!(
        VaultStore::load_external(&dir.path().join("missing")),
        Err(VaultError::Io(_))
    ));
}

#[test]
fn restore_keeps_the_old_vault_encrypted_and_replaces_both_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let data_dir = DataDir::at(dir.path().join("data"));
    let store = VaultStore::new(&data_dir);
    let old = vault("this pc", "old");
    store
        .save(&old.seal().expect("seal"), BackupPolicy::ReplaceWithNew)
        .expect("save");
    let old_bytes = std::fs::read(data_dir.vault_file()).expect("read");

    let restored = vault("other pc", "restored");
    let kept = store
        .restore(&restored.seal().expect("seal"), "20261130-140501")
        .expect("restore")
        .expect("an old vault was kept");
    assert_eq!(kept, "vault-before-restore-20261130-140501.bin");
    assert_eq!(
        std::fs::read(data_dir.path().join(&kept)).expect("kept"),
        old_bytes
    );
    // Both files now hold the restored vault; the old password opens neither.
    let locked = store.load().expect("load");
    assert!(locked.unlock_with_password(&pw("this pc")).is_err());
    assert_eq!(
        marker(&locked.unlock_with_password(&pw("other pc")).expect("open")),
        "restored"
    );
    assert_eq!(
        std::fs::read(data_dir.vault_file()).expect("primary"),
        std::fs::read(data_dir.vault_backup_file()).expect("backup")
    );
    // A second restore in the same second does not overwrite the kept file.
    assert!(
        store
            .restore(&restored.seal().expect("seal"), "20261130-140501")
            .is_err()
    );

    // No spare copy is kept when it holds the same bytes as `vault.bin`.
    assert!(
        !data_dir
            .path()
            .join("vault-before-restore-20261130-140501.bin.bak")
            .exists()
    );

    // A first-run PC has nothing to keep.
    let empty = VaultStore::new(&DataDir::at(dir.path().join("fresh")));
    assert_eq!(
        empty
            .restore(&restored.seal().expect("seal"), "x")
            .expect("restore"),
        None
    );
}

#[test]
fn restore_also_keeps_a_spare_copy_that_differs() {
    // `vault.bin` is damaged and `vault.bin.bak` is the only good copy: both are kept.
    let dir = tempfile::tempdir().expect("tempdir");
    let data_dir = DataDir::at(dir.path().join("data"));
    let store = VaultStore::new(&data_dir);
    let old = vault("this pc", "old");
    store
        .save(&old.seal().expect("seal"), BackupPolicy::ReplaceWithNew)
        .expect("save");
    let good = std::fs::read(data_dir.vault_backup_file()).expect("read");
    std::fs::write(data_dir.vault_file(), b"damaged").expect("damage");

    let restored = vault("other pc", "restored");
    let kept = store
        .restore(&restored.seal().expect("seal"), "20261130-150000")
        .expect("restore")
        .expect("an old vault was kept");
    assert_eq!(
        std::fs::read(data_dir.path().join(&kept)).expect("kept"),
        b"damaged"
    );
    let spare = data_dir.path().join(format!("{kept}.bak"));
    assert_eq!(std::fs::read(spare).expect("spare kept"), good);
}

#[test]
fn plaintext_export_is_json_with_everything() {
    let v = vault("pw", "export-marker");
    let text = v.export_plaintext().expect("export");
    let back: VaultData = serde_json::from_str(text.expose()).expect("json");
    assert_eq!(&back, v.data());
}

//! Acceptance test (hard rule 5): nothing about the user's machines is readable in
//! `vault.bin` or `vault.bin.bak`, in UTF-8 or UTF-16LE, in any letter case.

use shellf_core::paths::DataDir;
use shellf_core::{
    Auth, CountryCode, Folder, FolderId, KeyId, KeyKind, KeyRef, KnownHost, Location, SecretString,
    Session, SessionId, StoredKey, VaultData,
};
use shellf_vault::{BackupPolicy, KdfParams, UnlockedVault, VaultStore};

const PASSWORD: &str = "Saved-Pa55word-Quetzal";
const PRIVATE_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\n\
    b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\n\
    -----END OPENSSH PRIVATE KEY-----\n";

fn session(name: &str, host: &str, user: &str, city: &str, auth: Auth) -> Session {
    Session {
        id: SessionId::new(),
        folder: None,
        name: name.into(),
        host: host.into(),
        port: 22,
        user: user.into(),
        icon: None,
        color: None,
        connection: Default::default(),
        on_login: Default::default(),
        look: Default::default(),
        keys: Default::default(),
        network: Default::default(),
        files: Default::default(),
        status: Default::default(),
        tags: vec!["zanzibar-tag".into()],
        location: Location {
            country: CountryCode::parse("IS").expect("valid"),
            city: Some(city.into()),
            geonames_id: Some(3_413_829),
            coordinates: None,
        },
        auth,
    }
}

fn data() -> VaultData {
    let key_id = KeyId::new();
    let folder = Folder {
        id: FolderId::new(),
        name: "Hyperion-Racks".into(),
        parent: None,
        theme: None,
        tab_color: None,
        collapsed: false,
        highlight: Default::default(),
    };
    let mut first = session(
        "orchid-gateway",
        "orchid-gw.fjordnet.example",
        "svc-marmoset",
        "Reykjavik",
        Auth::Password {
            saved: Some(SecretString::from(PASSWORD)),
        },
    );
    first.folder = Some(folder.id);
    let mut data = VaultData {
        folders: vec![folder],
        sessions: vec![
            first,
            session(
                "kestrel-db",
                "203.0.113.77",
                "dba-pelican",
                "Akureyri",
                Auth::Key {
                    key: KeyRef::Vault(key_id),
                    use_agent: false,
                    passphrase: None,
                },
            ),
            session(
                "lynx-backup",
                "2001:db8::4242",
                "backup-wombat",
                "Hafnarfjordur",
                Auth::Agent,
            ),
        ],
        keys: vec![StoredKey {
            id: key_id,
            name: "kestrel deploy key".into(),
            kind: KeyKind::Ed25519,
            private_key: SecretString::from(PRIVATE_KEY),
            public_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIQuokka quokka@laptop".into(),
        }],
        known_hosts: vec![KnownHost {
            host: "orchid-gw.fjordnet.example".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            public_key: "AAAAC3NzaC1lZDI1NTE5AAAAIKnownHostKeyZebu".into(),
            added_unix_ms: 0,
        }],
        highlight_sets: vec![shellf_core::HighlightSet {
            name: "Narwhal-Rules".into(),
            rules: vec![shellf_core::HighlightRule {
                pattern: "gecko-cluster-9".into(),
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
            target_host: "walrus-tunnel-target".into(),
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
            name: "ocelot-macro".into(),
            text: "su - armadillo-admin{enter}".into(),
        }],
        ai_access: Default::default(),
    };
    // Autocomplete history (decision 161) is machine data too.
    let first = data.sessions[0].id;
    assert!(data.record_command(first, "systemctl restart capybara-daemon"));
    data
}

/// Strings that must never be readable in the files.
fn needles() -> Vec<String> {
    [
        "orchid-gateway",
        "walrus-tunnel-target",
        "orchid-gw.fjordnet.example",
        "fjordnet",
        "kestrel-db",
        "ocelot-macro",
        "armadillo-admin",
        "203.0.113.77",
        "lynx-backup",
        "2001:db8::4242",
        "svc-marmoset",
        "dba-pelican",
        "backup-wombat",
        "Reykjavik",
        "Akureyri",
        "Hafnarfjordur",
        "Hyperion-Racks",
        "Narwhal-Rules",
        "gecko-cluster-9",
        "zanzibar-tag",
        "kestrel deploy key",
        "quokka",
        "capybara-daemon",
        "KnownHostKeyZebu",
        PASSWORD,
        "BEGIN OPENSSH PRIVATE KEY",
        "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn encodings(text: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for variant in [text.to_owned(), text.to_lowercase(), text.to_uppercase()] {
        out.push(variant.as_bytes().to_vec());
        out.push(
            variant
                .encode_utf16()
                .flat_map(|unit| unit.to_le_bytes())
                .collect(),
        );
    }
    out
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn vault_files_contain_no_machine_data() {
    let dir = tempfile::tempdir().expect("tempdir");
    let data_dir = DataDir::at(dir.path());
    let store = VaultStore::new(&data_dir);
    let mut vault = UnlockedVault::create(
        &SecretString::from("master password for the test"),
        KdfParams::insecure_for_tests(),
        data(),
    )
    .expect("create");

    store
        .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
        .expect("first save");
    vault.data_mut().sessions[0].port = 2222;
    store
        .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
        .expect("second save");

    let files = [data_dir.vault_file(), data_dir.vault_backup_file()];
    let phrase = vault.recovery_phrase().words().join(" ");
    let mut all = needles();
    all.push(phrase);
    for path in &files {
        let bytes = std::fs::read(path).expect("both files exist");
        for needle in &all {
            for encoded in encodings(needle) {
                assert!(
                    !contains(&bytes, &encoded),
                    "{} contains a plaintext string",
                    path.display()
                );
            }
        }
    }

    // Sanity check that the search works and the data really is in there.
    let locked = store.load().expect("load");
    let opened = locked
        .unlock_with_password(&SecretString::from("master password for the test"))
        .expect("unlock");
    assert_eq!(opened.data().sessions[0].host, "orchid-gw.fjordnet.example");
    assert!(contains(b"xx orchid-gateway xx", b"orchid-gateway"));
}

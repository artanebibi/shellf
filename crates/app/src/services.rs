//! Shared state of the running app, handed to every view as `Rc<Services>`.
//!
//! The unlocked vault lives only in [`Services::vault`] (one [`Slot`]); views keep at most
//! its generation number. Locking clears the slot, which drops the vault and wipes its keys,
//! and cancels every unlock attempt in flight through [`Services::gate`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui::{App, AppContext as _, Task};
use shellf_core::paths::DataDir;
use shellf_core::settings::Settings;
use shellf_vault::{UnlockGuard, UnlockedVault, VaultStore, VaultWriter};

use crate::logic::gate::AttemptGate;
use crate::logic::sequencer::Sequencer;
use crate::logic::slot::Slot;

/// Everything the views share.
pub struct Services {
    pub data_dir: DataDir,
    pub store: VaultStore,
    /// The single vault writer thread (threading rule 6).
    pub writer: VaultWriter,
    /// The one place the unlocked vault lives.
    pub vault: Arc<Slot<UnlockedVault>>,
    /// A vault with a new master password while it is being saved (M0 review N-A): kept
    /// here, not in a local, so a lock wipes it too. See [`Services::clear_vaults`].
    pub pending_vault: Arc<Slot<UnlockedVault>>,
    /// Unlock attempts in flight; a lock cancels them.
    pub gate: RefCell<AttemptGate>,
    /// Current settings; saved with [`Services::save_settings`].
    pub settings: RefCell<Settings>,
    /// The wrong-password counter (decision 008), shared by the unlock screen and Settings.
    /// `None` until `unlock-guard.toml` has been read.
    guard: RefCell<Option<UnlockGuard>>,
    /// Cold start time, set once the first lock-screen frame has been drawn.
    pub cold_start_ms: Cell<Option<u64>>,
    /// `--stress-tabs N`.
    pub stress_tabs: Option<usize>,
    settings_saves: Arc<Sequencer>,
    guard_saves: Arc<Sequencer>,
}

impl Services {
    pub fn new(
        data_dir: DataDir,
        store: VaultStore,
        settings: Settings,
        stress_tabs: Option<usize>,
    ) -> Rc<Self> {
        let writer = VaultWriter::spawn(store.clone());
        Rc::new(Self {
            data_dir,
            store,
            writer,
            vault: Arc::new(Slot::new()),
            pending_vault: Arc::new(Slot::new()),
            gate: RefCell::new(AttemptGate::new()),
            settings: RefCell::new(settings),
            guard: RefCell::new(None),
            cold_start_ms: Cell::new(None),
            stress_tabs,
            settings_saves: Arc::new(Sequencer::new()),
            guard_saves: Arc::new(Sequencer::new()),
        })
    }

    /// Writes `settings.toml` on a background thread. Only the newest snapshot is written
    /// if saves overlap. The returned task resolves when done.
    pub fn save_settings(&self, cx: &App) -> Task<()> {
        let settings = self.settings.borrow().clone();
        let path = self.data_dir.settings_file();
        let saves = self.settings_saves.clone();
        let number = saves.next();
        cx.background_spawn(async move {
            match saves.write_if_newest(number, || settings.save(&path)) {
                Some(Ok(())) => log::info!("settings saved"),
                Some(Err(err)) => log::warn!("could not save the settings: {err}"),
                None => {}
            }
        })
    }

    /// Reads `unlock-guard.toml` on a background thread.
    pub fn load_guard(&self, cx: &App) -> Task<UnlockGuard> {
        let path = self.data_dir.unlock_guard_file();
        cx.background_spawn(async move { UnlockGuard::load(&path) })
    }

    /// Stores the guard read from disk (only if none is held yet).
    pub fn set_guard(&self, guard: UnlockGuard) {
        let mut slot = self.guard.borrow_mut();
        if slot.is_none() {
            *slot = Some(guard);
        }
    }

    /// True once the guard has been read; attempts wait until then.
    pub fn guard_ready(&self) -> bool {
        self.guard.borrow().is_some()
    }

    /// How long the user must still wait before the next password or recovery-key try.
    pub fn guard_wait(&self) -> Option<Duration> {
        self.guard
            .borrow_mut()
            .as_mut()
            .and_then(|g| g.remaining_wait(SystemTime::now()))
    }

    /// Counts a wrong password or recovery key and saves the counter.
    pub fn record_failure(&self, cx: &App) {
        let mut guard = self.guard.borrow_mut();
        let guard = guard.get_or_insert_with(UnlockGuard::default);
        guard.record_failure(SystemTime::now());
        log::info!(
            "wrong password or recovery key ({} in a row)",
            guard.failures()
        );
        self.save_guard(guard.clone(), cx);
    }

    /// Clears the counter after a right password or recovery key, and saves it.
    pub fn record_success(&self, cx: &App) {
        let mut guard = self.guard.borrow_mut();
        let guard = guard.get_or_insert_with(UnlockGuard::default);
        if guard.failures() > 0 {
            guard.record_success();
            self.save_guard(guard.clone(), cx);
        }
    }

    /// Writes `unlock-guard.toml` on a background thread, newest snapshot wins.
    fn save_guard(&self, guard: UnlockGuard, cx: &App) {
        let path = self.data_dir.unlock_guard_file();
        let saves = self.guard_saves.clone();
        let number = saves.next();
        cx.background_spawn(async move {
            if let Some(Err(err)) = saves.write_if_newest(number, || guard.save(&path)) {
                log::warn!("could not save the wrong-password counter: {err}");
            }
        })
        .detach();
    }
}

/// How a master password change ended.
pub enum PasswordChange {
    /// Saved and now in use.
    Changed,
    /// The current password typed for the check was wrong; nothing changed.
    WrongCurrent,
    /// The app locked meanwhile; the in-memory vault is gone (the file may hold the change).
    Locked,
    /// Not saved: the old password still works. Plain words for the screen.
    Failed(String),
}

impl Services {
    /// Drops every decrypted vault this app holds: the unlocked one and one still being
    /// saved after a password change. Never blocks (threading rule 7).
    pub fn clear_vaults(&self) {
        self.vault.clear();
        self.pending_vault.clear();
    }

    /// Changes the master password (F4 in the M0 review): builds a new vault in memory with
    /// `with_new_password`, seals and saves it with `ReplaceWithNew`, and only after the save
    /// succeeded swaps it into the slot. A failed save leaves everything as it was.
    ///
    /// With `current`, the current password is checked first. *Slow* (up to three Argon2id
    /// runs, on background threads).
    pub async fn change_master_password(
        self: Rc<Self>,
        generation: crate::logic::slot::Generation,
        current: Option<shellf_core::SecretString>,
        new: shellf_core::SecretString,
        cx: &gpui::AsyncApp,
    ) -> PasswordChange {
        let slot = self.vault.clone();
        let built = cx
            .background_spawn(async move {
                slot.with(generation, |vault| {
                    if let Some(current) = &current
                        && !vault.verify_password(current)
                    {
                        return Ok(None);
                    }
                    let next = vault.with_new_password(&new, vault.kdf_params())?;
                    let sealed = next.seal()?;
                    Ok::<_, shellf_vault::VaultError>(Some((next, sealed)))
                })
            })
            .await;
        let (next, sealed) = match built {
            None => return PasswordChange::Locked,
            Some(Ok(None)) => return PasswordChange::WrongCurrent,
            Some(Err(err)) => return PasswordChange::Failed(crate::ui::plain_vault_error(&err)),
            Some(Ok(Some(pair))) => pair,
        };
        // While the save runs, the new vault waits where a lock can wipe it.
        let pending = self.pending_vault.clone();
        let pending_generation = cx.background_spawn(async move { pending.put(next) }).await;
        let saved = match self
            .writer
            .save(sealed, shellf_vault::BackupPolicy::ReplaceWithNew)
            .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(crate::ui::plain_vault_error(&err)),
            Err(_) => Err("The vault writer stopped.".to_string()),
        };
        let pending = self.pending_vault.clone();
        let next = cx
            .background_spawn(async move { pending.take(pending_generation) })
            .await;
        if let Err(message) = saved {
            return PasswordChange::Failed(message);
        }
        let Some(next) = next else {
            // A lock wiped the new vault while it was being saved.
            return PasswordChange::Locked;
        };
        let slot = self.vault.clone();
        let swapped = cx
            .background_spawn(async move { slot.replace(generation, next) })
            .await;
        if swapped {
            log::info!("master password changed and saved");
            PasswordChange::Changed
        } else {
            PasswordChange::Locked
        }
    }
}

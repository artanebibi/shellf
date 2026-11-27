//! Shared state of the running app, handed to every view as `Rc<Services>`.
//!
//! The unlocked vault lives only in [`Services::vault`] (one [`Slot`]); views keep at most
//! its generation number. Locking clears the slot, which drops the vault and wipes its keys.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{App, AppContext as _};
use shellf_core::paths::DataDir;
use shellf_core::settings::Settings;
use shellf_vault::{UnlockGuard, UnlockedVault, VaultStore, VaultWriter};

use crate::logic::slot::Slot;

/// Everything the views share.
pub struct Services {
    pub data_dir: DataDir,
    pub store: VaultStore,
    /// The single vault writer thread (threading rule 6).
    pub writer: VaultWriter,
    /// The one place the unlocked vault lives.
    pub vault: Arc<Slot<UnlockedVault>>,
    /// Current settings; saved with [`Services::save_settings`].
    pub settings: RefCell<Settings>,
    /// Cold start time, set when the first lock-screen frame renders.
    pub cold_start_ms: Cell<Option<u64>>,
    /// `--stress-tabs N`.
    pub stress_tabs: Option<usize>,
    /// Serialises settings saves, so two quick changes never race on the temp file.
    settings_lock: Arc<Mutex<()>>,
    /// Serialises unlock-guard saves for the same reason.
    guard_lock: Arc<Mutex<()>>,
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
            settings: RefCell::new(settings),
            cold_start_ms: Cell::new(None),
            stress_tabs,
            settings_lock: Arc::new(Mutex::new(())),
            guard_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Writes `settings.toml` on a background thread. The returned task resolves when done.
    pub fn save_settings(&self, cx: &App) -> gpui::Task<()> {
        let settings = self.settings.borrow().clone();
        let path = self.data_dir.settings_file();
        let lock = self.settings_lock.clone();
        cx.background_spawn(async move {
            let _serial = lock.lock().unwrap_or_else(|e| e.into_inner());
            match settings.save(&path) {
                Ok(()) => log::info!("settings saved"),
                Err(err) => log::warn!("could not save the settings: {err}"),
            }
        })
    }

    /// Writes `unlock-guard.toml` on a background thread.
    pub fn save_guard(&self, guard: UnlockGuard, cx: &App) {
        let path = self.data_dir.unlock_guard_file();
        let lock = self.guard_lock.clone();
        cx.background_spawn(async move {
            let _serial = lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(err) = guard.save(&path) {
                log::warn!("could not save the wrong-password counter: {err}");
            }
        })
        .detach();
    }
}

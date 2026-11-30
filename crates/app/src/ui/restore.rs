//! Restore from an encrypted backup (spec F9 Backup): pick the file, open it with its
//! master password or its recovery key, confirm, and it replaces the vault on this PC.
//!
//! The old vault is kept, still encrypted, as `vault-before-restore-<stamp>.bin` in the data
//! folder; the Windows account key file goes (its key belongs to the old vault). Nothing is
//! ever written in plain text. The opened backup waits in `Services::pending_vault` until
//! it is written, so a lock wipes it.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FontWeight, PathPromptOptions, SharedString,
    Subscription, Window, div, prelude::*,
};
use shellf_vault::{RecoveryPhrase, UnlockError, VaultError, VaultStore};

use super::text_field::{TextField, TextFieldEvent};
use super::theme::{self, px};
use super::unlock::phrase_error_text;
use super::widgets::{ButtonKind, button, error_text, heading, paragraph};
use crate::logic::gate::Verdict;
use crate::logic::slot::Generation;
use crate::services::Services;

/// What the restore screen tells the root view.
pub enum RestoreEvent {
    /// Back to the screen before (setup or unlock).
    Cancelled,
    /// The backup replaced the vault and is open (generation in the vault slot). With
    /// `needs_new_password` (opened with the recovery key) a new master password comes next.
    Restored {
        generation: Generation,
        needs_new_password: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Password,
    Recovery,
}

enum Step {
    Pick,
    Open(PathBuf),
    /// Opened; waiting for "Replace" (generation in `pending_vault`).
    Confirm {
        pending: Generation,
        by_recovery: bool,
    },
    Writing,
}

pub struct RestoreView {
    services: Rc<Services>,
    step: Step,
    mode: Mode,
    password: Entity<TextField>,
    phrase: Entity<TextField>,
    busy: bool,
    message: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<RestoreEvent> for RestoreView {}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl RestoreView {
    pub fn new(services: Rc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let password = cx.new(|cx| TextField::new(cx, "The backup's master password", true, 1));
        let phrase = cx.new(|cx| TextField::new(cx, "word word word \u{2026}", false, 1));
        let submitted = |this: &mut Self,
                         _: &Entity<TextField>,
                         e: &TextFieldEvent,
                         w: &mut Window,
                         cx: &mut Context<Self>| {
            if *e == TextFieldEvent::Submitted {
                this.open(w, cx);
            }
        };
        let subscriptions = vec![
            cx.subscribe_in(&password, window, submitted),
            cx.subscribe_in(&phrase, window, submitted),
        ];
        Self {
            services,
            step: Step::Pick,
            mode: Mode::Password,
            password,
            phrase,
            busy: false,
            message: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &gpui::App) {
        match self.mode {
            Mode::Password => self.password.read(cx).focus(window),
            Mode::Recovery => self.phrase.read(cx).focus(window),
        }
    }

    /// An opened backup is waiting or being written (the idle lock watches this screen).
    pub fn holds_secrets(&self) -> bool {
        matches!(self.step, Step::Confirm { .. } | Step::Writing)
    }

    /// Wipes the fields and drops an opened backup that was not written yet.
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.password.update(cx, |f, cx| f.clear(cx));
        self.phrase.update(cx, |f, cx| f.clear(cx));
        if let Step::Confirm { pending, .. } = self.step {
            let slot = self.services.pending_vault.clone();
            cx.background_spawn(async move { slot.clear_if(pending) })
                .detach();
        }
        self.step = Step::Pick;
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.wipe(cx);
        cx.emit(RestoreEvent::Cancelled);
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Restore".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.step = Step::Open(path);
                this.message = None;
                this.focus(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the picked backup with the typed password or recovery key. *Slow* (Argon2id),
    /// on a background thread.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Step::Open(path) = &self.step else {
            return;
        };
        if self.busy {
            return;
        }
        let path = path.clone();
        enum Secret {
            Password(shellf_core::SecretString),
            Phrase(RecoveryPhrase),
        }
        let secret = match self.mode {
            Mode::Password => {
                if self.password.read(cx).is_empty() {
                    return;
                }
                Secret::Password(self.password.update(cx, |f, cx| f.take_secret(cx)))
            }
            Mode::Recovery => match RecoveryPhrase::parse(self.phrase.read(cx).text()) {
                Ok(phrase) => {
                    self.phrase.update(cx, |f, cx| f.clear(cx));
                    Secret::Phrase(phrase)
                }
                Err(err) => {
                    self.message = Some(phrase_error_text(&err).into());
                    cx.notify();
                    return;
                }
            },
        };
        let by_recovery = self.mode == Mode::Recovery;
        self.busy = true;
        self.message = None;
        cx.notify();
        let ticket = self.services.gate.borrow().begin();
        let pending = self.services.pending_vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            let opened = cx
                .background_spawn(async move {
                    let locked = VaultStore::load_external(&path)?;
                    let vault = match &secret {
                        Secret::Password(p) => locked.unlock_with_password(p),
                        Secret::Phrase(p) => locked.unlock_with_recovery(p),
                    };
                    match vault {
                        Ok(vault) => Ok(pending.put(vault)),
                        Err(UnlockError::WrongPassword | UnlockError::WrongRecoveryKey) => {
                            Err(None)
                        }
                        Err(UnlockError::Vault(err)) => Err(Some(err)),
                    }
                    .map_err(|e| e.map_or(RestoreFailure::Wrong, RestoreFailure::Vault))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                let verdict = this.services.gate.borrow().finish(ticket);
                match (verdict, opened) {
                    (Verdict::Discard, Ok(generation)) => {
                        // Locked meanwhile: drop the opened backup.
                        let slot = this.services.pending_vault.clone();
                        cx.background_spawn(async move { slot.clear_if(generation) })
                            .detach();
                    }
                    (Verdict::Discard, Err(_)) => {}
                    (_, Ok(generation)) => {
                        log::info!(
                            "backup opened with the {}",
                            if by_recovery {
                                "recovery key"
                            } else {
                                "master password"
                            }
                        );
                        this.step = Step::Confirm {
                            pending: generation,
                            by_recovery,
                        };
                    }
                    (_, Err(RestoreFailure::Wrong)) => {
                        this.message = Some(
                            if by_recovery {
                                "That recovery key does not open this backup."
                            } else {
                                "That password does not open this backup. Use the master \
                                 password from when the backup was made."
                            }
                            .into(),
                        );
                        this.focus(window, cx);
                    }
                    (_, Err(RestoreFailure::Vault(err))) => {
                        log::warn!("a backup file could not be opened: {err}");
                        this.message = Some(backup_error(&err).into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Writes the opened backup over the vault on this PC (keeping the old one), removes
    /// the Windows account key, and opens it.
    fn replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Step::Confirm {
            pending,
            by_recovery,
        } = self.step
        else {
            return;
        };
        self.step = Step::Writing;
        self.message = None;
        cx.notify();
        let services = self.services.clone();
        let ticket = services.gate.borrow().begin();
        let stamp = crate::logic::time::file_stamp(std::time::SystemTime::now());
        cx.spawn_in(window, async move |this, cx| {
            let pending_slot = services.pending_vault.clone();
            let sealed = cx
                .background_spawn(async move { pending_slot.with(pending, |v| v.seal()) })
                .await;
            let result = match sealed {
                None => Err("shellf locked before the backup was written.".to_string()),
                Some(Err(err)) => Err(super::plain_vault_error(&err)),
                Some(Ok(sealed)) => match services.writer.restore(sealed, stamp).await {
                    Ok(Ok(kept)) => Ok(kept),
                    Ok(Err(err)) => Err(super::plain_vault_error(&err)),
                    Err(_) => Err("The vault writer stopped.".to_string()),
                },
            };
            let device_file = services.data_dir.device_unlock_file();
            let pending_slot = services.pending_vault.clone();
            let slot = services.vault.clone();
            let opened = match &result {
                Ok(_) => {
                    cx.background_spawn(async move {
                        // The Windows account key opens the old vault only.
                        let removed = crate::device::remove(&device_file);
                        let vault = pending_slot.take(pending)?;
                        Some((slot.put(vault), removed))
                    })
                    .await
                }
                Err(_) => None,
            };
            let _ = this.update_in(cx, |this, _, cx| {
                let verdict = this.services.gate.borrow().finish(ticket);
                match (result, opened) {
                    (Ok(kept), Some((generation, removed))) => {
                        log::info!(
                            "vault restored from a backup (old vault kept: {}, Windows account \
                             key removed: {removed})",
                            kept.is_some()
                        );
                        if verdict == Verdict::Discard {
                            // Locked while writing: the restored vault stays on disk, closed.
                            let slot = this.services.vault.clone();
                            cx.background_spawn(async move { slot.clear_if(generation) })
                                .detach();
                            this.step = Step::Pick;
                        } else {
                            cx.emit(RestoreEvent::Restored {
                                generation,
                                needs_new_password: by_recovery,
                            });
                        }
                    }
                    (Ok(_), None) => {
                        this.step = Step::Pick;
                        this.message = Some(
                            "The backup was written, but shellf locked before opening it. \
                             Unlock it with the backup's master password or recovery key."
                                .into(),
                        );
                    }
                    (Err(message), _) => {
                        log::error!("restoring a backup failed: {message}");
                        this.step = Step::Pick;
                        let slot = this.services.pending_vault.clone();
                        cx.background_spawn(async move { slot.clear_if(pending) })
                            .detach();
                        this.message = Some(
                            format!("The backup was not restored: {message} Nothing changed.")
                                .into(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = mode;
        self.message = None;
        self.password.update(cx, |f, cx| f.clear(cx));
        self.phrase.update(cx, |f, cx| f.clear(cx));
        self.focus(window, cx);
        cx.notify();
    }
}

enum RestoreFailure {
    Wrong,
    Vault(VaultError),
}

impl From<VaultError> for RestoreFailure {
    fn from(err: VaultError) -> Self {
        Self::Vault(err)
    }
}

/// Plain words for a backup file that cannot be used.
fn backup_error(err: &VaultError) -> &'static str {
    match err {
        VaultError::Damaged => "This file is not a shellf backup, or it is damaged.",
        VaultError::TooNew => "This backup was made by a newer version of shellf. Update first.",
        VaultError::Io(_) => "shellf could not read this file.",
        _ => "This backup cannot be opened.",
    }
}

impl Render for RestoreView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let replaces = self.services.store.state() == shellf_vault::StoreState::Present;
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(theme::space::LG))
            .child(heading("Restore from a backup"));
        body = match &self.step {
            Step::Pick => body
                .child(paragraph(
                    "Choose a shellf backup file (.shellfbak). You open it with the master \
                     password it was made with, or with its recovery key.",
                ))
                .child(
                    button(
                        "restore-pick",
                        "Choose a backup file\u{2026}",
                        ButtonKind::Primary,
                        true,
                        cx.listener(|this, _: &ClickEvent, window, cx| this.pick(window, cx)),
                    )
                    .w_full(),
                ),
            Step::Open(path) => {
                let (link, other) = match self.mode {
                    Mode::Password => ("Use the recovery key instead", Mode::Recovery),
                    Mode::Recovery => ("Use the master password instead", Mode::Password),
                };
                body.child(
                    div()
                        .text_size(px(theme::text::MD))
                        .font_weight(FontWeight::MEDIUM)
                        .child(SharedString::from(file_name(path))),
                )
                .child(match self.mode {
                    Mode::Password => self.password.clone(),
                    Mode::Recovery => self.phrase.clone(),
                })
                .child(
                    button(
                        "restore-open",
                        if self.busy {
                            "Opening\u{2026}"
                        } else {
                            "Open backup"
                        },
                        ButtonKind::Primary,
                        !self.busy,
                        cx.listener(|this, _: &ClickEvent, window, cx| this.open(window, cx)),
                    )
                    .w_full(),
                )
                .child(div().flex().justify_center().child(button(
                    "restore-mode",
                    link,
                    ButtonKind::Link,
                    !self.busy,
                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.set_mode(other, window, cx)
                    }),
                )))
            }
            Step::Confirm { by_recovery, .. } => body
                .child(paragraph(if replaces {
                    "The backup opened. Restoring replaces the vault on this PC. The current \
                     vault is kept, still encrypted, as vault-before-restore-\u{2026}.bin in \
                     shellf's data folder."
                } else {
                    "The backup opened. Restoring makes it the vault on this PC."
                }))
                .when(*by_recovery, |d| {
                    d.child(paragraph(
                        "You opened it with the recovery key, so you choose a new master \
                         password next.",
                    ))
                })
                .when(replaces, |d| {
                    d.child(paragraph(
                        "\"Open without the master password\" is switched off: it belongs to \
                         the old vault.",
                    ))
                })
                .child(
                    button(
                        "restore-replace",
                        if replaces {
                            "Replace the vault on this PC"
                        } else {
                            "Restore"
                        },
                        ButtonKind::Primary,
                        true,
                        cx.listener(|this, _: &ClickEvent, window, cx| this.replace(window, cx)),
                    )
                    .w_full(),
                ),
            Step::Writing => body.child(paragraph("Restoring\u{2026}")),
        };
        if let Some(message) = &self.message {
            body = body.child(error_text(message.clone()));
        }
        body = body.child(div().flex().justify_center().child(button(
            "restore-cancel",
            "Cancel",
            ButtonKind::Link,
            !self.busy && !matches!(self.step, Step::Writing),
            cx.listener(|this, _: &ClickEvent, _, cx| this.cancel(cx)),
        )));
        super::centered_card(body, px(440.))
    }
}

//! The unlock screen (spec F9, "UI layout: Unlock screen") and the recovery-key unlock
//! (decision 013). Shows only the app name, one field, an Unlock button and a link.

use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FontWeight, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use shellf_vault::{
    LockedVault, PhraseError, RecoveryPhrase, UnlockError, UnlockGuard, UnlockedVault, VaultError,
    VaultSource, VaultStore,
};

use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{ButtonKind, button, error_text, paragraph};
use crate::logic::format::wait_message;
use crate::logic::slot::{Generation, Slot};
use crate::services::Services;

/// Why the vault cannot be opened at all (shown on the vault-error screen).
#[derive(Debug, Clone)]
pub enum VaultProblem {
    TooNew,
    Damaged,
    Other(String),
}

impl From<VaultError> for VaultProblem {
    fn from(err: VaultError) -> Self {
        match err {
            VaultError::TooNew => Self::TooNew,
            VaultError::Damaged => Self::Damaged,
            other => Self::Other(other.to_string()),
        }
    }
}

/// What the unlock screen tells the root view.
pub enum UnlockEvent {
    /// Opened with the master password.
    Unlocked {
        generation: Generation,
        from_backup: bool,
    },
    /// Opened with the recovery key: a new master password must be set next.
    Recovered {
        generation: Generation,
        from_backup: bool,
    },
    /// The vault files cannot be read or opened.
    Problem(VaultProblem),
}

enum Attempt {
    Opened {
        generation: Generation,
        from_backup: bool,
    },
    Wrong,
    Problem(VaultProblem),
}

/// Loads the vault files and tries to open them. *Slow* (Argon2id): background only.
fn attempt(
    store: &VaultStore,
    slot: &Slot<UnlockedVault>,
    open: impl FnOnce(&LockedVault) -> Result<UnlockedVault, UnlockError>,
) -> Attempt {
    let locked = match store.load() {
        Ok(locked) => locked,
        Err(err) => return Attempt::Problem(err.into()),
    };
    let primary_damaged = locked.primary_damaged();
    match open(&locked) {
        Ok(vault) => {
            let from_backup = primary_damaged || vault.source() == VaultSource::Backup;
            Attempt::Opened {
                generation: slot.put(vault),
                from_backup,
            }
        }
        Err(UnlockError::WrongPassword | UnlockError::WrongRecoveryKey) => Attempt::Wrong,
        Err(UnlockError::Vault(err)) => Attempt::Problem(err.into()),
    }
}

/// Plain words for a recovery key that cannot be read. Never repeats the typed words.
pub fn phrase_error_text(err: &PhraseError) -> String {
    match err {
        PhraseError::WrongWordCount { found } => {
            format!("A recovery key has 12 words. You typed {found}.")
        }
        PhraseError::UnknownWord { position } => {
            format!("Word {position} is not a recovery key word. Check its spelling.")
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Password,
    Recovery,
}

pub struct UnlockView {
    services: Rc<Services>,
    mode: Mode,
    password: Entity<TextField>,
    phrase: Entity<TextField>,
    /// `None` until `unlock-guard.toml` has been read.
    guard: Option<UnlockGuard>,
    busy: bool,
    ticking: bool,
    message: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<UnlockEvent> for UnlockView {}

impl UnlockView {
    pub fn new(services: Rc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let password = cx.new(|cx| TextField::new(cx, "Master password", true, 1));
        let phrase = cx.new(|cx| TextField::new(cx, "word word word \u{2026}", false, 1));
        let subscriptions = vec![
            cx.subscribe_in(&password, window, |this, _, event, window, cx| {
                if *event == TextFieldEvent::Submitted {
                    this.submit_password(window, cx);
                }
            }),
            cx.subscribe_in(&phrase, window, |this, _, event, window, cx| match event {
                TextFieldEvent::Submitted => this.submit_phrase(window, cx),
                TextFieldEvent::Changed => {}
            }),
        ];

        let path = services.data_dir.unlock_guard_file();
        cx.spawn(async move |this, cx| {
            let guard = cx
                .background_spawn(async move { UnlockGuard::load(&path) })
                .await;
            this.update(cx, |this, cx| {
                this.guard = Some(guard);
                this.ensure_ticking(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();

        Self {
            services,
            mode: Mode::Password,
            password,
            phrase,
            guard: None,
            busy: false,
            ticking: false,
            message: None,
            _subscriptions: subscriptions,
        }
    }

    /// Focuses the field of the current mode.
    pub fn focus(&self, window: &mut Window, cx: &gpui::App) {
        match self.mode {
            Mode::Password => self.password.read(cx).focus(window),
            Mode::Recovery => self.phrase.read(cx).focus(window),
        }
    }

    /// Wipes both fields.
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.password.update(cx, |f, cx| f.clear(cx));
        self.phrase.update(cx, |f, cx| f.clear(cx));
    }

    fn remaining_wait(&mut self) -> Option<Duration> {
        self.guard
            .as_mut()
            .and_then(|g| g.remaining_wait(SystemTime::now()))
    }

    fn can_try(&mut self) -> bool {
        !self.busy && self.guard.is_some() && self.remaining_wait().is_none()
    }

    /// Re-renders every second while a wait is running, for the live countdown.
    fn ensure_ticking(&mut self, cx: &mut Context<Self>) {
        if self.ticking || self.remaining_wait().is_none() {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let still_waiting = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        let waiting = this.remaining_wait().is_some();
                        if !waiting {
                            this.ticking = false;
                        }
                        waiting
                    })
                    .unwrap_or(false);
                if !still_waiting {
                    break;
                }
            }
        })
        .detach();
    }

    fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = mode;
        self.message = None;
        self.wipe(cx);
        self.focus(window, cx);
        cx.notify();
    }

    fn submit_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_try() || self.password.read(cx).is_empty() {
            return;
        }
        let password = self.password.update(cx, |f, cx| f.take_secret(cx));
        let store = self.services.store.clone();
        let slot = self.services.vault.clone();
        self.run_attempt(Mode::Password, window, cx, move || {
            attempt(&store, &slot, |locked| {
                locked.unlock_with_password(&password)
            })
        });
    }

    fn submit_phrase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_try() || self.phrase.read(cx).is_empty() {
            return;
        }
        let phrase = match RecoveryPhrase::parse(self.phrase.read(cx).text()) {
            Ok(phrase) => phrase,
            Err(err) => {
                self.message = Some(phrase_error_text(&err).into());
                self.phrase.update(cx, |f, cx| f.set_invalid(true, cx));
                cx.notify();
                return;
            }
        };
        self.phrase.update(cx, |f, cx| {
            f.clear(cx);
            f.set_invalid(false, cx);
        });
        let store = self.services.store.clone();
        let slot = self.services.vault.clone();
        self.run_attempt(Mode::Recovery, window, cx, move || {
            attempt(&store, &slot, |locked| locked.unlock_with_recovery(&phrase))
        });
    }

    fn run_attempt(
        &mut self,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Attempt + Send + 'static,
    ) {
        self.busy = true;
        self.message = None;
        self.set_fields_enabled(false, cx);
        cx.notify();
        let slot = self.services.vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx.background_spawn(async move { work() }).await;
            let opened = match &outcome {
                Attempt::Opened { generation, .. } => Some(*generation),
                _ => None,
            };
            let handled = this.update_in(cx, |this, window, cx| {
                this.finish(mode, outcome, window, cx);
            });
            if handled.is_err()
                && let Some(generation) = opened
            {
                // Nobody is left to show the workspace: drop the vault again.
                cx.background_spawn(async move { slot.clear_if(generation) })
                    .detach();
            }
        })
        .detach();
    }

    fn set_fields_enabled(&self, enabled: bool, cx: &mut Context<Self>) {
        self.password.update(cx, |f, cx| f.set_enabled(enabled, cx));
        self.phrase.update(cx, |f, cx| f.set_enabled(enabled, cx));
    }

    fn finish(
        &mut self,
        mode: Mode,
        outcome: Attempt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        self.set_fields_enabled(true, cx);
        match outcome {
            Attempt::Opened {
                generation,
                from_backup,
            } => {
                if let Some(guard) = self.guard.as_mut() {
                    guard.record_success();
                    self.services.save_guard(guard.clone(), cx);
                }
                log::info!(
                    "vault unlocked with the {}{}",
                    if mode == Mode::Password {
                        "master password"
                    } else {
                        "recovery key"
                    },
                    if from_backup {
                        " (from the backup copy)"
                    } else {
                        ""
                    }
                );
                self.wipe(cx);
                cx.emit(match mode {
                    Mode::Password => UnlockEvent::Unlocked {
                        generation,
                        from_backup,
                    },
                    Mode::Recovery => UnlockEvent::Recovered {
                        generation,
                        from_backup,
                    },
                });
            }
            Attempt::Wrong => {
                if let Some(guard) = self.guard.as_mut() {
                    guard.record_failure(SystemTime::now());
                    log::info!("wrong unlock attempt ({} in a row)", guard.failures());
                    self.services.save_guard(guard.clone(), cx);
                }
                self.message = Some(
                    match mode {
                        Mode::Password => "That password is not correct. Try again.",
                        Mode::Recovery => {
                            "That recovery key is not correct. Check the words and try again."
                        }
                    }
                    .into(),
                );
                self.ensure_ticking(cx);
                self.focus(window, cx);
            }
            Attempt::Problem(problem) => {
                log::error!("the vault cannot be opened: {problem:?}");
                cx.emit(UnlockEvent::Problem(problem));
            }
        }
        cx.notify();
    }
}

impl Render for UnlockView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wait = self.remaining_wait();
        let enabled = self.can_try();
        let unlock_label = if self.busy {
            "Unlocking\u{2026}"
        } else {
            "Unlock"
        };

        let mut body = div().flex().flex_col().gap(px(14.)).child(
            div()
                .flex()
                .justify_center()
                .pb(px(10.))
                .text_size(px(34.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .child(shellf_core::APP_NAME),
        );

        body = match self.mode {
            Mode::Password => body.child(self.password.clone()),
            Mode::Recovery => body
                .child(paragraph(
                    "Type your 12-word recovery key, with spaces between the words",
                ))
                .child(self.phrase.clone()),
        };

        if let Some(wait) = wait {
            body = body.child(error_text(wait_message(wait)));
        } else if let Some(message) = &self.message {
            body = body.child(error_text(message.clone()));
        }

        let (link_label, other_mode) = match self.mode {
            Mode::Password => ("Use recovery key", Mode::Recovery),
            Mode::Recovery => ("Use master password", Mode::Password),
        };
        body = body
            .child(
                button(
                    "unlock",
                    unlock_label,
                    ButtonKind::Primary,
                    enabled,
                    cx.listener(|this, _: &ClickEvent, window, cx| match this.mode {
                        Mode::Password => this.submit_password(window, cx),
                        Mode::Recovery => this.submit_phrase(window, cx),
                    }),
                )
                .w_full(),
            )
            .child(
                div().flex().justify_center().child(
                    button(
                        "unlock-switch-mode",
                        link_label,
                        ButtonKind::Link,
                        !self.busy,
                        cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.set_mode(other_mode, window, cx)
                        }),
                    )
                    .text_size(px(13.)),
                ),
            );

        super::centered_card(body, px(380.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrase_errors_never_echo_words() {
        assert_eq!(
            phrase_error_text(&PhraseError::WrongWordCount { found: 11 }),
            "A recovery key has 12 words. You typed 11."
        );
        assert_eq!(
            phrase_error_text(&PhraseError::UnknownWord { position: 4 }),
            "Word 4 is not a recovery key word. Check its spelling."
        );
    }
}

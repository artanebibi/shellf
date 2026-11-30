//! The unlock screen (spec F9, "UI layout: Unlock screen") and the recovery-key unlock
//! (decision 013). Shows only the app name, one field, an Unlock button and a link.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FontWeight, SharedString, Subscription, Window, div,
    prelude::*,
};

use super::theme::px;
use shellf_vault::{
    LockedVault, PhraseError, RecoveryPhrase, UnlockError, UnlockedVault, VaultError, VaultSource,
    VaultStore,
};

use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{ButtonKind, button, error_text, paragraph};
use crate::logic::format::wait_message;
use crate::logic::gate::Verdict;
use crate::logic::slot::{Generation, Slot};
use crate::services::Services;

/// Why the vault cannot be opened at all (shown on the vault-error screen).
#[derive(Debug, Clone)]
pub enum VaultProblem {
    TooNew,
    Damaged,
    /// `vault.bin` exists but cannot be read right now (decision 017), for example while
    /// antivirus or sync software holds it. Trying again may work.
    Unreadable(String),
    Other(String),
}

impl From<VaultError> for VaultProblem {
    fn from(err: VaultError) -> Self {
        match err {
            VaultError::TooNew => Self::TooNew,
            VaultError::Damaged => Self::Damaged,
            VaultError::Io(io) => Self::Unreadable(io.to_string()),
            other => Self::Other(super::plain_vault_error(&other)),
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
    /// "Restore from a backup…" (spec F9).
    Restore,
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
    busy: bool,
    ticking: bool,
    message: Option<SharedString>,
    /// "Open shellf without the master password on this Windows account" is on (decision
    /// 144): the screen offers a one-click unlock.
    device_on: bool,
    /// The attempt in flight uses the Windows account key, not a typed password.
    device_attempt: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<UnlockEvent> for UnlockView {}

impl UnlockView {
    pub fn new(services: Rc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let password = cx.new(|cx| TextField::new(cx, "Master password", true, 1));
        let phrase = cx.new(|cx| TextField::new(cx, "word word word \u{2026}", false, 1));
        let subscriptions = vec![
            cx.subscribe_in(
                &password,
                window,
                |this, _, event: &TextFieldEvent, window, cx| {
                    if *event == TextFieldEvent::Submitted {
                        this.submit_password(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &phrase,
                window,
                |this, _, event: &TextFieldEvent, window, cx| match event {
                    TextFieldEvent::Submitted => this.submit_phrase(window, cx),
                    TextFieldEvent::Changed => {}
                },
            ),
        ];

        if !services.guard_ready() {
            let load = services.load_guard(cx);
            cx.spawn(async move |this, cx| {
                let guard = load.await;
                this.update(cx, |this, cx| {
                    this.services.set_guard(guard);
                    this.ensure_ticking(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }

        let device_on = services.device_unlock_on();
        let mut this = Self {
            services,
            mode: Mode::Password,
            password,
            phrase,
            busy: false,
            ticking: false,
            message: None,
            device_on,
            device_attempt: false,
            _subscriptions: subscriptions,
        };
        this.ensure_ticking(cx);
        // Decision 144: at app start, open without the password screen when Windows can
        // give the key back. After a lock it waits for a click.
        if device_on && !this.services.unlocked_once.get() {
            this.submit_device(window, cx);
        }
        this
    }

    /// Unlocks with the key Windows keeps for this account (decision 144). If it does not
    /// work, the normal password screen stays.
    fn submit_device(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let store = self.services.store.clone();
        let slot = self.services.vault.clone();
        let path = self.services.data_dir.device_unlock_file();
        self.device_attempt = true;
        self.run_attempt(Mode::Password, window, cx, move || {
            let Some(key) = crate::device::read_key(&path) else {
                return Attempt::Wrong;
            };
            attempt(&store, &slot, |locked| locked.unlock_with_device_key(&key))
        });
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

    fn remaining_wait(&self) -> Option<Duration> {
        self.services.guard_wait()
    }

    fn can_try(&self) -> bool {
        !self.busy && self.services.guard_ready() && self.remaining_wait().is_none()
    }

    /// The app locked while this screen was open (F13): wipe what was typed, and make an
    /// attempt in flight throw its result away (the gate was cancelled by the caller).
    pub fn on_lock(&mut self, cx: &mut Context<Self>) {
        self.wipe(cx);
        self.message = None;
        cx.notify();
    }

    /// Re-renders every second while a wait is running, for the live countdown.
    fn ensure_ticking(&mut self, cx: &mut Context<Self>) {
        if self.ticking || self.remaining_wait().is_none() {
            return;
        }
        self.ticking = true;
        super::tick_every_second(cx, |this: &mut Self, _| {
            let waiting = this.remaining_wait().is_some();
            this.ticking = waiting;
            waiting
        });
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
        let ticket = self.services.gate.borrow().begin();
        let slot = self.services.vault.clone();
        let services = self.services.clone();
        cx.spawn_in(window, async move |this, cx| {
            // N3: a save still queued (for example right after a password change, then a
            // quick lock and unlock) must reach the disk before the files are read.
            let _ = services.writer.flush().await;
            drop(services);
            let outcome = cx.background_spawn(async move { work() }).await;
            let opened = match &outcome {
                Attempt::Opened { generation, .. } => Some(*generation),
                _ => None,
            };
            let handled = this.update_in(cx, |this, window, cx| {
                let verdict = this.services.gate.borrow().finish(ticket);
                this.finish(mode, outcome, verdict, window, cx);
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
        verdict: Verdict,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        let device = std::mem::take(&mut self.device_attempt);
        self.set_fields_enabled(true, cx);
        if verdict == Verdict::Discard {
            // The app locked during the attempt (F1): count the result, open nothing.
            match outcome {
                Attempt::Opened { generation, .. } => {
                    self.services.record_success(cx);
                    let slot = self.services.vault.clone();
                    cx.background_spawn(async move { slot.clear_if(generation) })
                        .detach();
                    log::info!("unlock attempt finished after a lock; result discarded");
                }
                Attempt::Wrong if !device => self.services.record_failure(cx),
                Attempt::Wrong | Attempt::Problem(_) => {}
            }
            self.wipe(cx);
            self.ensure_ticking(cx);
            cx.notify();
            return;
        }
        match outcome {
            Attempt::Opened {
                generation,
                from_backup,
            } => {
                self.services.record_success(cx);
                log::info!(
                    "vault unlocked with the {}{}",
                    if device {
                        "Windows account key"
                    } else if mode == Mode::Password {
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
            Attempt::Wrong if device => {
                // Not a guess at the password: no failure is counted.
                self.message = Some(
                    "Windows could not open shellf this time. Enter your master password.".into(),
                );
                self.focus(window, cx);
            }
            Attempt::Wrong => {
                self.services.record_failure(cx);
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

        let mut body = div().flex().flex_col().gap(px(theme::space::LG)).child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(theme::space::SM))
                .pb(px(theme::space::MD))
                .child(super::icon::app_mark(px(52.)))
                .child(
                    div()
                        .text_size(px(26.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text())
                        .child(shellf_core::APP_NAME),
                )
                .child(
                    div()
                        .text_size(px(theme::text::SM))
                        .text_color(theme::text_muted())
                        .child(match self.mode {
                            Mode::Password => "Enter your master password to unlock.",
                            Mode::Recovery => "Unlock with your recovery key.",
                        }),
                ),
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
            .when(self.device_on && self.mode == Mode::Password, |d| {
                d.child(
                    button(
                        "unlock-device",
                        "Open with this Windows account",
                        ButtonKind::Normal,
                        !self.busy,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.submit_device(window, cx)
                        }),
                    )
                    .w_full(),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_center()
                    .gap(px(theme::space::LG))
                    .child(
                        button(
                            "unlock-switch-mode",
                            link_label,
                            ButtonKind::Link,
                            !self.busy,
                            cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.set_mode(other_mode, window, cx)
                            }),
                        )
                        .text_size(px(theme::text::MD)),
                    )
                    .child(
                        button(
                            "unlock-restore",
                            "Restore from a backup\u{2026}",
                            ButtonKind::Link,
                            !self.busy,
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.wipe(cx);
                                cx.emit(UnlockEvent::Restore);
                            }),
                        )
                        .text_size(px(theme::text::MD)),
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

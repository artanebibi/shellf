//! First run (spec F9, decisions 006 and 007): welcome, create the master password, set up
//! the vault, show the recovery key once, check 4 of its words, then save.
//!
//! Nothing is written to disk before the last step. If the app closes during setup, the next
//! start is a first run again.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FocusHandle, FontWeight, SharedString, Subscription,
    Window, div, prelude::*, relative,
};

use super::theme::px;
use shellf_core::VaultData;
use shellf_vault::recovery::CHALLENGE_WORDS;
use shellf_vault::{BackupPolicy, Challenge, KdfParams, UnlockedVault};
use zeroize::Zeroizing;

use super::password_form::{PasswordForm, PasswordSubmitted};
use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{ButtonKind, button, checkbox, error_text, heading, paragraph};
use crate::logic::format::challenge_prompt;
use crate::logic::slot::Generation;
use crate::services::Services;

/// What setup tells the root view.
pub enum SetupEvent {
    /// The vault is saved and unlocked (generation in the vault slot).
    Finished { generation: Generation },
    /// The save failed; the screen shows why. A lock waiting for the save applies now.
    SaveFailed,
    /// "Restore from a backup…" (spec F9) instead of a new vault.
    Restore,
}

enum Step {
    Welcome,
    Password,
    Working,
    RecoveryKey,
    Confirm,
    Saving,
    Failed(SharedString),
}

pub struct SetupView {
    services: Rc<Services>,
    step: Step,
    form: Entity<PasswordForm>,
    generation: Option<Generation>,
    words: Vec<Zeroizing<String>>,
    written_down: bool,
    challenge: Option<Challenge>,
    answers: Vec<Entity<TextField>>,
    wrong: [bool; CHALLENGE_WORDS],
    /// Keyboard focus for the main control of button-only steps (F9).
    start_focus: FocusHandle,
    checkbox_focus: FocusHandle,
    failed_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SetupEvent> for SetupView {}

impl SetupView {
    pub fn new(services: Rc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let form = cx.new(|cx| PasswordForm::new(cx, "Continue", 1));
        let answers: Vec<Entity<TextField>> = (0..CHALLENGE_WORDS)
            .map(|i| cx.new(|cx| TextField::new(cx, "", false, 10 + i as isize)))
            .collect();
        let mut subscriptions = vec![cx.subscribe_in(
            &form,
            window,
            |this, _, _: &PasswordSubmitted, window, cx| this.create_vault(window, cx),
        )];
        for (i, field) in answers.iter().enumerate() {
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                move |this, _, event: &TextFieldEvent, window, cx| match event {
                    TextFieldEvent::Submitted => this.submit_answer(i, window, cx),
                    TextFieldEvent::Changed => {
                        if this.wrong[i] {
                            this.wrong[i] = false;
                            this.answers[i].update(cx, |f, cx| f.set_invalid(false, cx));
                            cx.notify();
                        }
                    }
                },
            ));
        }
        Self {
            services,
            step: Step::Welcome,
            form,
            generation: None,
            words: Vec::new(),
            written_down: false,
            challenge: None,
            answers,
            wrong: [false; CHALLENGE_WORDS],
            start_focus: control_focus(cx),
            checkbox_focus: control_focus(cx),
            failed_focus: control_focus(cx),
            _subscriptions: subscriptions,
        }
    }

    /// True while the vault is being written; a lock request then waits (decision 025).
    pub fn is_saving(&self) -> bool {
        matches!(self.step, Step::Saving)
    }

    /// True when this screen holds something secret: a typed password, the new vault in
    /// memory or the recovery words. A lock then restarts setup (decision 025).
    pub fn holds_secrets(&self) -> bool {
        self.generation.is_some()
            || matches!(
                self.step,
                Step::Password | Step::Working | Step::RecoveryKey | Step::Confirm
            )
    }

    /// Wipes every typed secret and the copy of the recovery words.
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.form.update(cx, |f, cx| f.clear(cx));
        for field in &self.answers {
            field.update(cx, |f, cx| f.clear(cx));
        }
        self.words.clear();
        if self.generation.take().is_some() {
            // Only setup's own vault can be in the slot now; `clear` never blocks.
            self.services.clear_vaults();
        }
    }

    /// Puts keyboard focus on the main control of the current step.
    pub fn focus(&self, window: &mut Window, cx: &gpui::App) {
        match self.step {
            Step::Welcome => window.focus(&self.start_focus),
            Step::Password => self.form.read(cx).focus(window, cx),
            Step::RecoveryKey => window.focus(&self.checkbox_focus),
            Step::Confirm => {
                if let Some(first) = self.answers.first() {
                    first.read(cx).focus(window);
                }
            }
            Step::Failed(_) => window.focus(&self.failed_focus),
            Step::Working | Step::Saving => {}
        }
    }

    fn start(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.step = Step::Password;
        self.form.read(cx).focus(window, cx);
        cx.notify();
    }

    fn create_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.step, Step::Password) {
            return;
        }
        let Some(password) = self.form.update(cx, |f, cx| f.take_password(cx)) else {
            return;
        };
        self.step = Step::Working;
        cx.notify();
        let slot = self.services.vault.clone();
        cx.spawn_in(window, async move |this, cx| {
            let bg_slot = slot.clone();
            let created = cx
                .background_spawn(async move {
                    let params = KdfParams::calibrate(Duration::from_secs(1));
                    log::info!(
                        "password hashing tuned: {} MiB, {} passes",
                        params.memory_kib / 1024,
                        params.iterations
                    );
                    let vault = UnlockedVault::create(&password, params, VaultData::default())?;
                    let words: Vec<Zeroizing<String>> = vault
                        .recovery_phrase()
                        .words()
                        .iter()
                        .map(|w| Zeroizing::new((*w).to_string()))
                        .collect();
                    Ok::<_, shellf_vault::VaultError>((bg_slot.put(vault), words))
                })
                .await;
            let generation = created.as_ref().ok().map(|(g, _)| *g);
            let shown = this.update_in(cx, |this, window, cx| {
                this.vault_created(created, window, cx)
            });
            if shown.is_err()
                && let Some(generation) = generation
            {
                // The view is gone (locked or closed): do not keep the vault.
                cx.background_spawn(async move { slot.clear_if(generation) })
                    .detach();
            }
        })
        .detach();
    }

    fn vault_created(
        &mut self,
        created: Result<(Generation, Vec<Zeroizing<String>>), shellf_vault::VaultError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match created {
            Ok((generation, words)) => {
                self.generation = Some(generation);
                self.words = words;
                self.written_down = false;
                self.step = Step::RecoveryKey;
            }
            Err(err) => {
                log::error!("could not create the vault: {err}");
                self.step = Step::Failed(
                    format!(
                        "shellf could not set up your vault. {}",
                        super::plain_vault_error(&err)
                    )
                    .into(),
                );
            }
        }
        self.focus(window, cx);
        cx.notify();
    }

    fn toggle_written_down(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.written_down = !self.written_down;
        cx.notify();
    }

    fn show_confirm(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.written_down {
            return;
        }
        if self.challenge.is_none() {
            self.challenge = Some(Challenge::random());
        }
        self.wrong = [false; CHALLENGE_WORDS];
        for field in &self.answers {
            field.update(cx, |f, cx| {
                f.clear(cx);
                f.set_invalid(false, cx);
            });
        }
        self.step = Step::Confirm;
        if let Some(first) = self.answers.first() {
            first.read(cx).focus(window);
        }
        cx.notify();
    }

    fn back_to_words(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        for field in &self.answers {
            field.update(cx, |f, cx| f.clear(cx));
        }
        self.step = Step::RecoveryKey;
        window.focus(&self.checkbox_focus);
        cx.notify();
    }

    /// Enter in answer field `index`: move to the next empty field, or check all four.
    fn submit_answer(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let next_empty =
            (index + 1..CHALLENGE_WORDS).find(|&i| self.answers[i].read(cx).is_empty());
        match next_empty {
            Some(i) => self.answers[i].read(cx).focus(window),
            None => self.check_answers(window, cx),
        }
    }

    fn check_clicked(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.check_answers(window, cx);
    }

    fn check_answers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(challenge), Some(generation)) = (self.challenge.as_ref(), self.generation) else {
            return;
        };
        let result = {
            let texts: Vec<&str> = self.answers.iter().map(|f| f.read(cx).text()).collect();
            let answers: [&str; CHALLENGE_WORDS] = std::array::from_fn(|i| texts[i]);
            // Comparing words is cheap and the vault is idle here, so the short lock on the
            // UI thread is fine.
            self.services.vault.with(generation, |v| {
                challenge.check(v.recovery_phrase(), &answers)
            })
        };
        let Some(result) = result else {
            self.step =
                Step::Failed("The new vault is no longer in memory. Please start again.".into());
            cx.notify();
            return;
        };
        self.wrong = result.map(|ok| !ok);
        for (field, wrong) in self.answers.iter().zip(self.wrong) {
            field.update(cx, |f, cx| f.set_invalid(wrong, cx));
        }
        if let Some(first_wrong) = self.wrong.iter().position(|w| *w) {
            self.answers[first_wrong].read(cx).focus(window);
            cx.notify();
            return;
        }
        for field in &self.answers {
            field.update(cx, |f, cx| f.clear(cx));
        }
        self.words.clear();
        self.save(generation, cx);
    }

    fn save(&mut self, generation: Generation, cx: &mut Context<Self>) {
        self.step = Step::Saving;
        cx.notify();
        let services = self.services.clone();
        let slot = services.vault.clone();
        cx.spawn(async move |this, cx| {
            let sealed = cx
                .background_spawn(async move { slot.with(generation, |v| v.seal()) })
                .await;
            let saved = match sealed {
                Some(Ok(sealed)) => match services
                    .writer
                    .save(sealed, BackupPolicy::KeepPrevious)
                    .await
                {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(err)) => Err(super::plain_vault_error(&err)),
                    Err(_) => Err("the vault writer stopped".to_string()),
                },
                Some(Err(err)) => Err(super::plain_vault_error(&err)),
                None => Err("the new vault is no longer in memory".to_string()),
            };
            this.update(cx, |this, cx| match saved {
                Ok(()) => {
                    log::info!("first-run setup finished; vault saved");
                    this.generation = None;
                    cx.emit(SetupEvent::Finished { generation });
                }
                Err(err) => {
                    log::error!("could not save the new vault: {err}");
                    this.step = Step::Failed(
                        format!(
                            "shellf could not save your vault: {err} Nothing was changed on disk."
                        )
                        .into(),
                    );
                    cx.emit(SetupEvent::SaveFailed);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn retry_save(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(generation) = self.generation
            && self.services.vault.holds(generation)
        {
            self.save(generation, cx);
            return;
        }
        self.restart(cx);
    }

    fn restart_clicked(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.restart(cx);
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        self.wipe(cx);
        self.challenge = None;
        self.written_down = false;
        self.step = Step::Welcome;
        cx.notify();
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(heading(format!("Welcome to {}", shellf_core::APP_NAME)))
            .child(paragraph(
                "shellf keeps your sessions, passwords and keys in an encrypted vault. \
                 Your master password opens it, and you type it every time shellf starts.",
            ))
            .child(
                div()
                    .p(px(12.))
                    .rounded(px(theme::radius::LG))
                    .bg(theme::notice_bg())
                    .text_color(theme::warning())
                    .text_size(px(theme::text::MD))
                    .child(
                        "If you forget your master password and lose your recovery key, \
                         nobody can get your data back.",
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .child(button(
                        "setup-restore",
                        "Restore from a backup\u{2026}",
                        ButtonKind::Link,
                        true,
                        cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SetupEvent::Restore)),
                    ))
                    .child(
                        button(
                            "setup-start",
                            "Create master password",
                            ButtonKind::Primary,
                            true,
                            cx.listener(Self::start),
                        )
                        .track_focus(&self.start_focus),
                    ),
            )
    }

    fn render_password(&self) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(heading("Create your master password"))
            .child(paragraph(
                "A short sentence or a few random words is easy to remember and hard to guess.",
            ))
            .child(self.form.clone())
    }

    fn render_busy(text: &'static str) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .items_center()
            .py(px(40.))
            .child(heading(text))
            .child(paragraph("This takes a few seconds."))
    }

    fn render_words(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut grid = div().flex().flex_col().gap(px(10.));
        for row in self.words.chunks(3).enumerate() {
            let (row_index, words) = row;
            let mut line = div().flex().gap(px(10.));
            for (col, word) in words.iter().enumerate() {
                let number = row_index * 3 + col + 1;
                line = line.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w(px(0.))
                        .w(relative(1. / 3.))
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(theme::radius::LG))
                        .bg(theme::field_bg())
                        .border_1()
                        .border_color(theme::border())
                        .child(
                            div()
                                .w(px(24.))
                                .text_size(px(theme::text::MD))
                                .text_color(theme::text_muted())
                                .child(format!("{number}.")),
                        )
                        .child(
                            div()
                                .text_size(px(theme::text::XL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .font_family(theme::MONO_FONT)
                                .text_color(theme::text())
                                // A per-frame copy for drawing; the words leave memory
                                // with this screen.
                                .child(SharedString::from(word.as_str().to_string())),
                        ),
                );
            }
            grid = grid.child(line);
        }
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(heading("Your recovery key"))
            .child(paragraph(
                "Write these 12 words on paper, in order, and keep the paper somewhere safe. \
                 If you ever forget your master password, these words open your vault.",
            ))
            .child(grid)
            .child(paragraph(
                "This is the only time shellf shows them. Later you can see them again only in \
                 Settings, after typing your master password.",
            ))
            .child(
                checkbox(
                    "written-down",
                    self.written_down,
                    "I have written down my recovery key",
                    cx.listener(Self::toggle_written_down),
                )
                .track_focus(&self.checkbox_focus),
            )
            .child(div().flex().justify_end().child(button(
                "words-continue",
                "Continue",
                ButtonKind::Primary,
                self.written_down,
                cx.listener(Self::show_confirm),
            )))
    }

    fn render_confirm(&self, cx: &mut Context<Self>) -> gpui::Div {
        let positions = self
            .challenge
            .as_ref()
            .map(|c| *c.positions())
            .unwrap_or([0; CHALLENGE_WORDS]);
        let mut fields = div().flex().flex_col().gap(px(10.));
        for (i, field) in self.answers.iter().enumerate() {
            fields = fields.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(theme::text::MD))
                            .text_color(theme::text_muted())
                            .child(format!("Word #{}", positions[i])),
                    )
                    .child(field.clone())
                    .when(self.wrong[i], |d| {
                        d.child(error_text(format!(
                            "Word #{} is not right. Check what you wrote down.",
                            positions[i]
                        )))
                    }),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(heading("Check your recovery key"))
            .child(paragraph(format!(
                "{} from the words you wrote down.",
                challenge_prompt(&positions)
            )))
            .child(fields)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .child(button(
                        "confirm-back",
                        "Back to the words",
                        ButtonKind::Normal,
                        true,
                        cx.listener(Self::back_to_words),
                    ))
                    .child(button(
                        "confirm-check",
                        "Continue",
                        ButtonKind::Primary,
                        true,
                        cx.listener(Self::check_clicked),
                    )),
            )
    }

    fn render_failed(&self, message: SharedString, cx: &mut Context<Self>) -> gpui::Div {
        let can_retry = self
            .generation
            .is_some_and(|g| self.services.vault.holds(g));
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(heading("Something went wrong"))
            .child(error_text(message))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(10.))
                    .child(
                        button(
                            "setup-restart",
                            "Start again",
                            ButtonKind::Normal,
                            true,
                            cx.listener(Self::restart_clicked),
                        )
                        .track_focus(&self.failed_focus),
                    )
                    .when(can_retry, |d| {
                        d.child(button(
                            "setup-retry",
                            "Try saving again",
                            ButtonKind::Primary,
                            true,
                            cx.listener(Self::retry_save),
                        ))
                    }),
            )
    }
}

impl Render for SetupView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.step {
            Step::Welcome => self.render_welcome(cx),
            Step::Password => self.render_password(),
            Step::Working => Self::render_busy("Setting up your vault\u{2026}"),
            Step::RecoveryKey => self.render_words(cx),
            Step::Confirm => self.render_confirm(cx),
            Step::Saving => Self::render_busy("Saving your vault\u{2026}"),
            Step::Failed(message) => self.render_failed(message.clone(), cx),
        };
        super::centered_card(body, px(560.))
    }
}

/// A focus handle for a button or checkbox that Tab reaches after the text fields.
fn control_focus(cx: &mut Context<SetupView>) -> FocusHandle {
    cx.focus_handle()
        .tab_index(super::widgets::CONTROL_TAB_INDEX)
        .tab_stop(true)
}

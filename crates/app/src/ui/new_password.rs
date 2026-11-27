//! "Set a new master password", shown after a recovery-key unlock (decision 013). The
//! recovery key stays the same; the new password replaces the old one, in the backup too.

use std::rc::Rc;

use gpui::{
    Context, Entity, EventEmitter, SharedString, Subscription, Window, div, prelude::*, px,
};
use shellf_vault::BackupPolicy;

use super::password_form::{PasswordForm, PasswordSubmitted};
use super::widgets::{error_text, heading, paragraph};
use crate::logic::slot::Generation;
use crate::services::Services;

/// The new password is saved; open the workspace.
pub struct NewPasswordSaved;

pub struct NewPasswordView {
    services: Rc<Services>,
    generation: Generation,
    form: Entity<PasswordForm>,
    saving: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NewPasswordSaved> for NewPasswordView {}

impl NewPasswordView {
    pub fn new(
        services: Rc<Services>,
        generation: Generation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let form = cx.new(|cx| PasswordForm::new(cx, "Save new password", 1));
        let subscriptions =
            vec![
                cx.subscribe_in(&form, window, |this, _, _: &PasswordSubmitted, _, cx| {
                    this.save(cx)
                }),
            ];
        Self {
            services,
            generation,
            form,
            saving: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &gpui::App) {
        self.form.read(cx).focus(window, cx);
    }

    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.form.update(cx, |f, cx| f.clear(cx));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some(password) = self.form.update(cx, |f, cx| f.take_password(cx)) else {
            return;
        };
        self.saving = true;
        self.error = None;
        cx.notify();
        let services = self.services.clone();
        let slot = services.vault.clone();
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let sealed = cx
                .background_spawn(async move {
                    slot.with(generation, |vault| {
                        let params = vault.kdf_params();
                        vault.change_password(&password, params)?;
                        vault.seal()
                    })
                })
                .await;
            let result = match sealed {
                Some(Ok(sealed)) => {
                    match services
                        .writer
                        .save(sealed, BackupPolicy::ReplaceWithNew)
                        .await
                    {
                        Ok(Ok(())) => Ok(()),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err("the vault writer stopped".to_string()),
                    }
                }
                Some(Err(err)) => Err(err.to_string()),
                None => Err("the vault is no longer open".to_string()),
            };
            this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(()) => {
                        log::info!("new master password set after a recovery-key unlock");
                        cx.emit(NewPasswordSaved);
                    }
                    Err(err) => {
                        log::error!("could not save the new master password: {err}");
                        this.error = Some(
                            format!("shellf could not save the new password: {err}. Try again.")
                                .into(),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for NewPasswordView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(heading("Set a new master password"))
            .child(paragraph(
                "You opened shellf with your recovery key. Choose a new master password now. \
                 Your recovery key stays the same.",
            ));
        let body = if self.saving {
            body.child(paragraph("Saving your new password\u{2026}"))
        } else {
            body.child(self.form.clone())
        };
        super::centered_card(
            body.when_some(self.error.clone(), |d, e| d.child(error_text(e))),
            px(520.),
        )
    }
}

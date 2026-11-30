//! Questions from an SSH session (spec F2 "Auth", F9 "Known hosts"), shown one at a time
//! as a modal over the terminal: unknown host key, changed host key, password, key
//! passphrase and keyboard-interactive prompts.

use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Entity, FocusHandle, FontWeight, SharedString, Subscription, Window, div,
    prelude::*,
};

use super::theme::px;

use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{ButtonKind, button, checkbox, dialog_title, error_text, paragraph};
use crate::actions::CloseOverlay;
use crate::services::Services;
use crate::sessions::{Answer, DialogId, DialogInfo, SaveOffer, SessionId};

pub struct PromptView {
    services: Rc<Services>,
    session: SessionId,
    dialog: DialogId,
    info: DialogInfo,
    /// The jump host this question is about (its saved session's name), if any.
    via: Option<String>,
    fields: Vec<Entity<TextField>>,
    /// "Save in the vault" is ticked (saved sessions; saved only after the login worked).
    save_login: bool,
    /// The card itself, focused when the dialog has no fields (Tab reaches the buttons).
    main_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl PromptView {
    pub fn new(
        services: Rc<Services>,
        session: SessionId,
        dialog: DialogId,
        info: DialogInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let fields: Vec<Entity<TextField>> = match &info {
            DialogInfo::Password { .. } => {
                vec![cx.new(|cx| TextField::new(cx, "Password", true, 1))]
            }
            DialogInfo::KeyPassphrase { .. } => {
                vec![cx.new(|cx| TextField::new(cx, "Passphrase", true, 1))]
            }
            DialogInfo::KeyboardInteractive { prompts, .. } => prompts
                .iter()
                .enumerate()
                .map(|(i, p)| cx.new(|cx| TextField::new(cx, "", !p.echo, 1 + i as isize)))
                .collect(),
            DialogInfo::UnknownHostKey { .. } | DialogInfo::HostKeyChanged { .. } => Vec::new(),
        };
        let mut subscriptions = Vec::new();
        for (i, field) in fields.iter().enumerate() {
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                move |this, _, event: &TextFieldEvent, window, cx| {
                    if *event == TextFieldEvent::Submitted {
                        if i + 1 < this.fields.len() {
                            this.fields[i + 1].read(cx).focus(window);
                        } else {
                            this.submit(cx);
                        }
                    }
                },
            ));
        }
        let via = services
            .sessions
            .borrow()
            .get(session)
            .and_then(|s| s.hop.as_ref().map(|(_, name)| name.clone()));
        let main_focus = cx.focus_handle();
        match fields.first() {
            Some(first) => first.read(cx).focus(window),
            None => window.focus(&main_focus),
        }
        Self {
            services,
            session,
            dialog,
            info,
            via,
            fields,
            save_login: false,
            main_focus,
            _subscriptions: subscriptions,
        }
    }

    /// Which dialog this view shows.
    pub fn shows(&self, session: SessionId, dialog: DialogId) -> bool {
        self.session == session && self.dialog == dialog
    }

    /// Wipes typed secrets (also on lock).
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        for field in &self.fields {
            field.update(cx, |f, cx| f.clear(cx));
        }
    }

    fn answer(&mut self, answer: Answer, cx: &mut Context<Self>) {
        self.services
            .sessions
            .borrow_mut()
            .answer(self.session, self.dialog, answer);
        self.wipe(cx);
        self.services.notify_sessions(cx);
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let answer = match &self.info {
            DialogInfo::UnknownHostKey { .. } => Answer::Trust(true),
            DialogInfo::HostKeyChanged { .. } => Answer::Dismiss,
            DialogInfo::Password { .. } | DialogInfo::KeyPassphrase { .. } => {
                let Some(field) = self.fields.first() else {
                    return;
                };
                let secret = field.update(cx, |f, cx| f.take_secret(cx));
                if self.save_login && matches!(self.info, DialogInfo::Password { .. }) {
                    // Kept by the session only until the server accepted it (decision 063).
                    self.services
                        .sessions
                        .borrow_mut()
                        .remember_login(self.session, secret.clone());
                }
                Answer::Secret(Some(secret))
            }
            DialogInfo::KeyboardInteractive { .. } => {
                let answers = self
                    .fields
                    .iter()
                    .map(|f| f.update(cx, |f, cx| f.take_secret(cx)))
                    .collect();
                Answer::Responses(Some(answers))
            }
        };
        self.answer(answer, cx);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        let answer = match &self.info {
            DialogInfo::UnknownHostKey { .. } => Answer::Trust(false),
            DialogInfo::Password { .. } | DialogInfo::KeyPassphrase { .. } => Answer::Secret(None),
            DialogInfo::KeyboardInteractive { .. } => Answer::Responses(None),
            DialogInfo::HostKeyChanged { .. } => Answer::Dismiss,
        };
        self.answer(answer, cx);
    }

    fn close_action(&mut self, _: &CloseOverlay, _: &mut Window, cx: &mut Context<Self>) {
        self.cancel(cx);
    }

    fn mono(text: impl Into<SharedString>) -> gpui::Div {
        div()
            .p(px(8.))
            .rounded(px(theme::radius::MD))
            .bg(theme::field_bg())
            .font_family(super::terminal_font::FAMILY)
            .text_size(px(theme::text::MD))
            .text_color(theme::text())
            .child(text.into())
    }

    fn buttons(
        &self,
        cancel: Option<&'static str>,
        main: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut row = div().flex().flex_wrap().justify_end().gap(px(10.));
        if let Some(cancel) = cancel {
            row = row.child(button(
                "prompt-cancel",
                cancel,
                ButtonKind::Normal,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.cancel(cx)),
            ));
        }
        let main_button = button(
            "prompt-main",
            main,
            ButtonKind::Primary,
            true,
            cx.listener(|this, _: &ClickEvent, _, cx| this.submit(cx)),
        );
        row.child(main_button)
    }

    fn label(text: impl Into<SharedString>) -> gpui::Div {
        div()
            .text_size(px(theme::text::MD))
            .text_color(theme::text_muted())
            .child(text.into())
    }
}

impl Render for PromptView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap(px(12.));
        if let Some(via) = &self.via {
            body = body.child(paragraph(format!("Jump host \u{201c}{via}\u{201d}")));
        }
        match self.info.clone() {
            DialogInfo::UnknownHostKey {
                host,
                port,
                key_type,
                fingerprint,
                other_types_known,
            } => {
                body = body
                    .child(dialog_title("Is this the right server?"))
                    .child(paragraph(format!(
                        "This is the first time shellf connects to {host}:{port}. Check that \
                         the fingerprint below matches the server's key before you trust it."
                    )))
                    .when(other_types_known, |b| {
                        b.child(paragraph(format!(
                            "shellf already knows another type of key for this server. It now \
                             offers a {key_type} key."
                        )))
                    })
                    .child(Self::label(format!("Key type: {key_type}")))
                    .child(Self::mono(fingerprint))
                    .child(self.buttons(Some("Cancel"), "Trust and connect", cx));
            }
            DialogInfo::HostKeyChanged {
                host,
                port,
                key_type,
                known_fingerprint,
                offered_fingerprint,
            } => {
                body = body
                    .child(
                        div()
                            .text_size(px(theme::text::XL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::error())
                            .child("Warning: the server's key has changed"),
                    )
                    .child(
                        div()
                            .text_size(px(theme::text::MD))
                            .text_color(theme::error())
                            .child(format!(
                                "The {key_type} key that {host}:{port} offered is not the one you \
                                 trusted before. Someone may be intercepting the connection, or \
                                 the server was reinstalled. shellf blocked the connection."
                            )),
                    )
                    .child(Self::label("Trusted before:"))
                    .child(Self::mono(known_fingerprint))
                    .child(Self::label("Offered now:"))
                    .child(Self::mono(offered_fingerprint))
                    .child(paragraph(
                        "If you know the server's key really changed, remove the old key on \
                         purpose in Settings \u{2192} Known hosts, then connect again.",
                    ))
                    .child(self.buttons(None, "Close", cx));
            }
            DialogInfo::Password { user, retry, save } => {
                let save_label = match save {
                    SaveOffer::Save => Some("Save in the vault"),
                    SaveOffer::Replace => Some("Replace the saved password with this one"),
                    SaveOffer::No => None,
                };
                body = body
                    .child(dialog_title(format!("Password for {user}")))
                    .when(retry, |b| {
                        b.child(error_text(if save == SaveOffer::Replace {
                            "The saved password was not accepted. Type the right one."
                        } else {
                            "That password was not accepted. Try again."
                        }))
                    })
                    .children(self.fields.first().cloned())
                    .when_some(save_label, |b, label| {
                        b.child(checkbox(
                            "prompt-save-login",
                            self.save_login,
                            label,
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.save_login = !this.save_login;
                                cx.notify();
                            }),
                        ))
                        .child(paragraph(
                            "It is saved only after the server accepts it, inside the \
                             encrypted vault.",
                        ))
                    })
                    .child(self.buttons(Some("Cancel"), "Log in", cx));
            }
            DialogInfo::KeyPassphrase { key, retry } => {
                body = body
                    .child(dialog_title("Key passphrase"))
                    .child(paragraph(format!("Type the passphrase of the key {key}.")))
                    .when(retry, |b| {
                        b.child(error_text("That passphrase is not right. Try again."))
                    })
                    .children(self.fields.first().cloned())
                    .child(self.buttons(Some("Cancel"), "Unlock key", cx));
            }
            DialogInfo::KeyboardInteractive {
                name,
                instructions,
                prompts,
            } => {
                let title = if name.trim().is_empty() {
                    "The server asks".to_string()
                } else {
                    name
                };
                body = body.child(dialog_title(title));
                if !instructions.trim().is_empty() {
                    body = body.child(paragraph(instructions));
                }
                for (prompt, field) in prompts.iter().zip(&self.fields) {
                    body = body
                        .child(Self::label(prompt.text.clone()))
                        .child(field.clone());
                }
                body = body.child(self.buttons(Some("Cancel"), "Send", cx));
            }
        }
        div()
            .id("prompt-card")
            .key_context("Overlay")
            .on_action(cx.listener(Self::close_action))
            .when(self.fields.is_empty(), |d| d.track_focus(&self.main_focus))
            .w(px(480.))
            .max_w(gpui::relative(0.94))
            .p(px(20.))
            .rounded(px(theme::radius::LG))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text())
            .child(body)
    }
}

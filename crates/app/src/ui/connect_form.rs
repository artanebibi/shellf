//! The connect form (New, Ctrl+Shift+N): host, port, user, how to log in, and the
//! "Allow old algorithms" switch (spec F2, "Security").

use std::path::PathBuf;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, SharedString, Subscription, Window, div, prelude::*,
    px,
};

use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{ButtonKind, button, checkbox, chip, error_text, heading, paragraph};
use crate::actions::CloseOverlay;
use crate::logic::connect_form::{FormError, check};
use crate::sessions::{AuthChoice, Target};

/// What the form asks its owner to do.
pub enum ConnectFormEvent {
    Connect(Target),
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AuthKind {
    Auto,
    Password,
    KeyFile,
    Agent,
    KeyboardInteractive,
}

const AUTH_KINDS: [(AuthKind, &str); 5] = [
    (AuthKind::Auto, "Automatic"),
    (AuthKind::Password, "Password"),
    (AuthKind::KeyFile, "Key file"),
    (AuthKind::Agent, "SSH agent"),
    (AuthKind::KeyboardInteractive, "Keyboard-interactive"),
];

pub struct ConnectForm {
    host: Entity<TextField>,
    port: Entity<TextField>,
    user: Entity<TextField>,
    key_path: Entity<TextField>,
    auth: AuthKind,
    allow_legacy: bool,
    error: Option<FormError>,
    key_error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ConnectFormEvent> for ConnectForm {}

impl ConnectForm {
    /// `prefill`: host and port from quick connect when the user was missing.
    pub fn new(
        prefill: Option<(String, u16)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let host = cx.new(|cx| TextField::new(cx, "web-01 or 10.0.1.21", false, 1));
        let port = cx.new(|cx| TextField::new(cx, "22", false, 2));
        let user = cx.new(|cx| TextField::new(cx, "deploy", false, 3));
        let key_path =
            cx.new(|cx| TextField::new(cx, "C:\\Users\\you\\.ssh\\id_ed25519", false, 4));
        let mut subscriptions = Vec::new();
        for field in [&host, &port, &user, &key_path] {
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                |this, _, event: &TextFieldEvent, _, cx| {
                    if *event == TextFieldEvent::Submitted {
                        this.submit(cx);
                    }
                },
            ));
        }
        match prefill {
            Some((h, p)) => {
                host.update(cx, |f, cx| f.set_text(&h, cx));
                if p != 22 {
                    port.update(cx, |f, cx| f.set_text(&p.to_string(), cx));
                }
                user.read(cx).focus(window);
            }
            None => host.read(cx).focus(window),
        }
        Self {
            host,
            port,
            user,
            key_path,
            auth: AuthKind::Auto,
            allow_legacy: false,
            error: None,
            key_error: None,
            _subscriptions: subscriptions,
        }
    }

    /// Wipes the fields (host and user are machine data).
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        for field in [&self.host, &self.port, &self.user, &self.key_path] {
            field.update(cx, |f, cx| f.clear(cx));
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let checked = check(
            self.host.read(cx).text(),
            self.port.read(cx).text(),
            self.user.read(cx).text(),
        );
        let target = match checked {
            Ok(target) => target,
            Err(err) => {
                self.error = Some(err);
                cx.notify();
                return;
            }
        };
        let auth = match self.auth {
            AuthKind::Auto => AuthChoice::Auto,
            AuthKind::Password => AuthChoice::Password,
            AuthKind::Agent => AuthChoice::Agent,
            AuthKind::KeyboardInteractive => AuthChoice::KeyboardInteractive,
            AuthKind::KeyFile => {
                let path = self
                    .key_path
                    .read(cx)
                    .text()
                    .trim()
                    .trim_matches('"')
                    .to_string();
                if path.is_empty() {
                    self.key_error = Some("Type the path of your private key file.".into());
                    cx.notify();
                    return;
                }
                AuthChoice::KeyFile(PathBuf::from(path))
            }
        };
        self.error = None;
        self.key_error = None;
        cx.emit(ConnectFormEvent::Connect(Target {
            host: target.host,
            port: target.port,
            user: target.user,
            auth,
            allow_legacy: self.allow_legacy,
            look: Default::default(),
        }));
    }

    fn close_action(&mut self, _: &CloseOverlay, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ConnectFormEvent::Cancel);
    }

    fn field(label: &'static str, field: &Entity<TextField>, error: Option<String>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme::text_muted())
                    .child(label),
            )
            .child(field.clone())
            .when_some(error, |d, e| d.child(error_text(e)))
    }
}

impl Render for ConnectForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (host_err, port_err, user_err) = match self.error.clone() {
            Some(FormError::Host(e)) => (Some(e), None, None),
            Some(FormError::Port(e)) => (None, Some(e), None),
            Some(FormError::User(e)) => (None, None, Some(e)),
            None => (None, None, None),
        };
        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for (kind, label) in AUTH_KINDS {
            chips = chips.child(chip(
                SharedString::from(format!("auth-{label}")),
                label,
                self.auth == kind,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.auth = kind;
                    cx.notify();
                }),
            ));
        }
        let hint = match self.auth {
            AuthKind::Auto => {
                "Tries your SSH agent, then your key files, then asks for a password."
            }
            AuthKind::Password => "shellf asks for the password when it connects.",
            AuthKind::KeyFile => "shellf asks for the key's passphrase if it has one.",
            AuthKind::Agent => "Uses keys from the Windows OpenSSH agent or Pageant.",
            AuthKind::KeyboardInteractive => {
                "The server asks its own questions, for example a one-time code."
            }
        };
        div()
            .id("connect-form")
            .key_context("Overlay")
            .on_action(cx.listener(Self::close_action))
            .w(px(520.))
            .p(px(20.))
            .rounded(px(8.))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text())
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(heading("New SSH session").text_size(px(18.)))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .child(Self::field("Host", &self.host, host_err)),
                    )
                    .child(
                        div()
                            .w(px(90.))
                            .child(Self::field("Port", &self.port, port_err)),
                    ),
            )
            .child(Self::field("User", &self.user, user_err))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme::text_muted())
                    .child("How to log in"),
            )
            .child(chips)
            .child(paragraph(hint))
            .when(self.auth == AuthKind::KeyFile, |d| {
                d.child(Self::field(
                    "Private key file",
                    &self.key_path,
                    self.key_error.as_ref().map(|e| e.to_string()),
                ))
            })
            .child(checkbox(
                "allow-legacy",
                self.allow_legacy,
                "Allow old algorithms",
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.allow_legacy = !this.allow_legacy;
                    cx.notify();
                }),
            ))
            .when(self.allow_legacy, |d| {
                d.child(div().text_size(px(13.)).text_color(theme::warning()).child(
                    "Old algorithms (SHA-1, CBC ciphers) are weaker. Use this only for \
                             old devices that cannot do better.",
                ))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(button(
                        "connect-cancel",
                        "Cancel",
                        ButtonKind::Normal,
                        true,
                        cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(ConnectFormEvent::Cancel)),
                    ))
                    .child(button(
                        "connect-go",
                        "Connect",
                        ButtonKind::Primary,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.submit(cx)),
                    )),
            )
    }
}

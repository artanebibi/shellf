//! The tunnel manager dialog (spec F7): saved local, remote and SOCKS tunnels, each with a
//! saved session, started and stopped with one click, optionally with its session.
//!
//! The list and every save go through the vault on a background thread; the status comes
//! from the running tunnels in the session manager and is refreshed twice a second while
//! the dialog is open.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FocusHandle, FontWeight, IntoElement, ParentElement,
    Render, SharedString, Styled, Window, div, prelude::*,
};

use super::theme::px;
use shellf_core::{SessionId, Tunnel, TunnelId, TunnelKind, VaultData};
use shellf_ssh::TunnelState;

use super::text_field::TextField;
use super::theme;
use super::widgets::{ButtonKind, button, checkbox, chip, dialog_title, error_text};
use crate::actions::CloseOverlay;
use crate::logic::tunnels::{TunnelField, TunnelInput, check, is_loopback, summary};
use crate::services::Services;

/// The dialog asks to close.
pub struct TunnelsClosed;

/// One saved tunnel as listed (machine data: on screen only).
#[derive(Clone)]
struct Row {
    id: TunnelId,
    name: String,
    session_name: String,
    summary: String,
    auto_start: bool,
    open_to_network: bool,
}

struct Form {
    editing: Option<TunnelId>,
    kind: TunnelKind,
    session: Option<SessionId>,
    auto_start: bool,
    name: Entity<TextField>,
    listen_host: Entity<TextField>,
    listen_port: Entity<TextField>,
    target_host: Entity<TextField>,
    target_port: Entity<TextField>,
    errors: Vec<(TunnelField, String)>,
}

pub struct TunnelManager {
    services: Rc<Services>,
    focus: FocusHandle,
    rows: Vec<Row>,
    sessions: Vec<(SessionId, String)>,
    loaded: bool,
    form: Option<Form>,
    error: Option<SharedString>,
    confirm_delete: Option<TunnelId>,
}

impl EventEmitter<TunnelsClosed> for TunnelManager {}

fn read_rows(data: &VaultData) -> (Vec<Row>, Vec<(SessionId, String)>) {
    let name_of = |id: SessionId| {
        data.sessions
            .iter()
            .find(|s| s.id == id)
            .map_or_else(|| "(deleted session)".to_owned(), |s| s.name.clone())
    };
    let rows = data
        .tunnels
        .iter()
        .map(|t| Row {
            id: t.id,
            name: t.name.clone(),
            session_name: name_of(t.session),
            summary: summary(
                t.kind,
                &t.listen_host,
                t.listen_port,
                &t.target_host,
                t.target_port,
            ),
            auto_start: t.auto_start,
            open_to_network: t.kind != TunnelKind::Remote && !is_loopback(&t.listen_host),
        })
        .collect();
    let mut sessions: Vec<(SessionId, String)> = data
        .sessions
        .iter()
        .map(|s| (s.id, s.name.clone()))
        .collect();
    sessions.sort_by_key(|(_, n)| n.to_lowercase());
    (rows, sessions)
}

impl TunnelManager {
    pub fn new(services: Rc<Services>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = Self {
            services,
            focus: cx.focus_handle(),
            rows: Vec::new(),
            sessions: Vec::new(),
            loaded: false,
            form: None,
            error: None,
            confirm_delete: None,
        };
        this.reload(cx);
        // Tunnel states change on the runtime: look again twice a second while open.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    /// Wipes machine data held by the dialog (on close and lock).
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        self.sessions.clear();
        if let Some(form) = self.form.take() {
            for f in [
                &form.name,
                &form.listen_host,
                &form.listen_port,
                &form.target_host,
                &form.target_port,
            ] {
                f.update(cx, |f, cx| f.clear(cx));
            }
        }
    }

    fn reload(&self, cx: &mut Context<Self>) {
        let read = self.services.read_vault(read_rows, cx);
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Some((rows, sessions)) => {
                        this.rows = rows;
                        this.sessions = sessions;
                        this.loaded = true;
                    }
                    None => this.error = Some("shellf is locked.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn close(&mut self, _: &CloseOverlay, _: &mut Window, cx: &mut Context<Self>) {
        if self.form.take().is_some() {
            cx.notify();
            return;
        }
        cx.emit(TunnelsClosed);
    }

    fn new_form(&mut self, editing: Option<&Tunnel>, window: &mut Window, cx: &mut Context<Self>) {
        let mut tab = 0;
        let mut field = |cx: &mut Context<Self>, placeholder: &'static str| {
            tab += 1;
            let index = tab;
            cx.new(|cx| TextField::new(cx, placeholder, false, index))
        };
        let form = Form {
            editing: editing.map(|t| t.id),
            kind: editing.map_or(TunnelKind::Local, |t| t.kind),
            session: editing.map(|t| t.session),
            auto_start: editing.is_some_and(|t| t.auto_start),
            name: field(cx, "Database"),
            listen_host: field(cx, "127.0.0.1"),
            listen_port: field(cx, "15432"),
            target_host: field(cx, "localhost"),
            target_port: field(cx, "5432"),
            errors: Vec::new(),
        };
        if let Some(t) = editing {
            let set = |f: &Entity<TextField>, text: &str, cx: &mut Context<Self>| {
                f.update(cx, |f, cx| f.set_text(text, cx));
            };
            set(&form.name, &t.name, cx);
            set(&form.listen_host, &t.listen_host, cx);
            set(&form.listen_port, &t.listen_port.to_string(), cx);
            set(&form.target_host, &t.target_host, cx);
            if t.target_port != 0 {
                set(&form.target_port, &t.target_port.to_string(), cx);
            }
        }
        form.name.read(cx).focus(window);
        self.form = Some(form);
        cx.notify();
    }

    fn edit(&mut self, id: TunnelId, window: &mut Window, cx: &mut Context<Self>) {
        let read = self.services.read_vault(
            move |data| data.tunnels.iter().find(|t| t.id == id).cloned(),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if let Some(Some(tunnel)) = read.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.new_form(Some(&tunnel), window, cx)
                });
            }
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else {
            return;
        };
        let checked = {
            let text = |f: &Entity<TextField>| f.read(cx).text().to_owned();
            let (name, lh, lp, th, tp) = (
                text(&form.name),
                text(&form.listen_host),
                text(&form.listen_port),
                text(&form.target_host),
                text(&form.target_port),
            );
            check(&TunnelInput {
                name: &name,
                kind: form.kind,
                listen_host: &lh,
                listen_port: &lp,
                target_host: &th,
                target_port: &tp,
            })
        };
        let mut errors = match &checked {
            Ok(_) => Vec::new(),
            Err(e) => e.clone(),
        };
        if form.session.is_none() {
            errors.push((
                TunnelField::Session,
                "Choose the saved session the tunnel runs on.".to_owned(),
            ));
        }
        let (Ok(checked), Some(session), true) = (checked, form.session, errors.is_empty()) else {
            form.errors = errors;
            cx.notify();
            return;
        };
        let tunnel = Tunnel {
            id: form.editing.unwrap_or_default(),
            name: checked.name,
            session,
            kind: form.kind,
            listen_host: checked.listen_host,
            listen_port: checked.listen_port,
            target_host: checked.target_host,
            target_port: checked.target_port,
            auto_start: form.auto_start,
        };
        let task = self.services.edit_vault(
            move |data| {
                match data.tunnels.iter_mut().find(|t| t.id == tunnel.id) {
                    Some(old) => *old = tunnel,
                    None => data.tunnels.push(tunnel),
                }
                Ok::<(), String>(())
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {
                        log::info!("a tunnel was saved in the vault");
                        this.form = None;
                        this.error = None;
                        this.reload(cx);
                    }
                    Ok(Err(e)) | Err(e) => this.error = Some(e.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete(&mut self, id: TunnelId, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        self.services.sessions.borrow_mut().stop_tunnel(id);
        let task = self.services.edit_vault(
            move |data| {
                data.tunnels.retain(|t| t.id != id);
                Ok::<(), String>(())
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(e)) | Err(e) = result {
                    this.error = Some(e.into());
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn status(&self, id: TunnelId) -> (String, bool) {
        match self.services.sessions.borrow().tunnel_state(id) {
            None | Some(TunnelState::Stopped) => ("Stopped".to_owned(), false),
            Some(TunnelState::Waiting) => ("Waiting for the session to log in".to_owned(), true),
            Some(TunnelState::Running { port, open }) => {
                (format!("Running on port {port} \u{b7} {open} open"), true)
            }
            Some(TunnelState::Failed(e)) => (format!("Failed: {e}"), false),
        }
    }

    fn render_list(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut list = div().flex().flex_col().gap(px(8.));
        if self.loaded && self.rows.is_empty() {
            list = list.child(
                div()
                    .text_size(px(theme::text::MD))
                    .text_color(theme::text_muted())
                    .child("No tunnels yet. A tunnel runs on the connection of a saved session."),
            );
        }
        for (i, row) in self.rows.iter().enumerate() {
            let (status, active) = self.status(row.id);
            let id = row.id;
            let confirming = self.confirm_delete == Some(id);
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(8.))
                    .rounded(px(theme::radius::MD))
                    .border_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(theme::text::MD))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(SharedString::from(row.name.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .child(if active {
                                        button(
                                            ("tunnel-stop", i),
                                            "Stop",
                                            ButtonKind::Normal,
                                            true,
                                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                                this.services.sessions.borrow_mut().stop_tunnel(id);
                                                cx.notify();
                                            }),
                                        )
                                    } else {
                                        button(
                                            ("tunnel-start", i),
                                            "Start",
                                            ButtonKind::Primary,
                                            true,
                                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                                this.services.start_saved_tunnel(id, cx);
                                                cx.notify();
                                            }),
                                        )
                                    })
                                    .child(button(
                                        ("tunnel-edit", i),
                                        "Edit",
                                        ButtonKind::Normal,
                                        true,
                                        cx.listener(move |this, _: &ClickEvent, window, cx| {
                                            this.edit(id, window, cx)
                                        }),
                                    ))
                                    .child(button(
                                        ("tunnel-delete", i),
                                        if confirming {
                                            "Really delete"
                                        } else {
                                            "Delete"
                                        },
                                        ButtonKind::Normal,
                                        true,
                                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            if this.confirm_delete == Some(id) {
                                                this.delete(id, cx);
                                            } else {
                                                this.confirm_delete = Some(id);
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(theme::text::SM))
                            .text_color(theme::text_muted())
                            .child(SharedString::from(format!(
                                "{} \u{b7} via {}{}",
                                row.summary,
                                row.session_name,
                                if row.auto_start {
                                    " \u{b7} starts with the session"
                                } else {
                                    ""
                                }
                            ))),
                    )
                    .when(row.open_to_network, |d| {
                        d.child(div().text_size(px(theme::text::SM)).text_color(theme::warning()).child(
                            "Listens beyond this computer: others on your network can use it.",
                        ))
                    })
                    .child(
                        div()
                            .text_size(px(theme::text::SM))
                            .text_color(if status.starts_with("Failed") {
                                theme::error()
                            } else {
                                theme::text()
                            })
                            .child(SharedString::from(status)),
                    ),
            );
        }
        list
    }

    fn render_form(&self, form: &Form, cx: &mut Context<Self>) -> gpui::Div {
        let error_for = |field: TunnelField| {
            form.errors
                .iter()
                .find(|(f, _)| *f == field)
                .map(|(_, e)| e.clone())
        };
        let labelled = |label: &'static str,
                        help: Option<&'static str>,
                        body: Entity<TextField>,
                        error: Option<String>| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(theme::text::MD))
                        .text_color(theme::text_muted())
                        .child(label),
                )
                .child(body)
                .when_some(help, |d, h| {
                    d.child(
                        div()
                            .text_size(px(theme::text::SM))
                            .text_color(theme::text_disabled())
                            .child(h),
                    )
                })
                .when_some(error, |d, e| d.child(error_text(e)))
        };
        let kinds = [
            (TunnelKind::Local, "Local (-L)"),
            (TunnelKind::Remote, "Remote (-R)"),
            (TunnelKind::Dynamic, "SOCKS (-D)"),
        ];
        let mut kind_row = div().flex().gap(px(6.));
        for (kind, label) in kinds {
            kind_row = kind_row.child(chip(
                SharedString::from(format!("tunnel-kind-{label}")),
                label,
                form.kind == kind,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(f) = &mut this.form {
                        f.kind = kind;
                    }
                    cx.notify();
                }),
            ));
        }
        let kind_help = match form.kind {
            TunnelKind::Local => {
                "A port on this computer reaches a host and port as seen from the server."
            }
            TunnelKind::Remote => {
                "A port on the server reaches a host and port as seen from this computer."
            }
            TunnelKind::Dynamic => {
                "A SOCKS5 proxy on this computer: programs set to use it go out through the server."
            }
        };
        let mut sessions = div()
            .id("tunnel-sessions")
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .max_h(px(120.))
            .overflow_y_scroll();
        for (i, (id, name)) in self.sessions.iter().enumerate() {
            let id = *id;
            sessions = sessions.child(chip(
                ("tunnel-session", i),
                SharedString::from(name.clone()),
                form.session == Some(id),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(f) = &mut this.form {
                        f.session = Some(id);
                    }
                    cx.notify();
                }),
            ));
        }
        let listen_label = if form.kind == TunnelKind::Remote {
            "Server listens on"
        } else {
            "Listen on"
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(labelled(
                "Name",
                None,
                form.name.clone(),
                error_for(TunnelField::Name),
            ))
            .child(kind_row)
            .child(
                div()
                    .text_size(px(theme::text::SM))
                    .text_color(theme::text_disabled())
                    .child(kind_help),
            )
            .child(
                div()
                    .text_size(px(theme::text::MD))
                    .text_color(theme::text_muted())
                    .child("Session"),
            )
            .child(sessions)
            .when_some(error_for(TunnelField::Session), |d, e| {
                d.child(error_text(e))
            })
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(labelled(
                        listen_label,
                        Some("Empty: 127.0.0.1 (only this machine)."),
                        form.listen_host.clone(),
                        error_for(TunnelField::ListenHost),
                    ))
                    .child(labelled(
                        "Port",
                        None,
                        form.listen_port.clone(),
                        error_for(TunnelField::ListenPort),
                    )),
            )
            .when(form.kind != TunnelKind::Dynamic, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(labelled(
                            "Goes to host",
                            None,
                            form.target_host.clone(),
                            error_for(TunnelField::TargetHost),
                        ))
                        .child(labelled(
                            "Port",
                            None,
                            form.target_port.clone(),
                            error_for(TunnelField::TargetPort),
                        )),
                )
            })
            .child(checkbox(
                "tunnel-auto",
                form.auto_start,
                "Start with the session",
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(f) = &mut this.form {
                        f.auto_start = !f.auto_start;
                    }
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(button(
                        "tunnel-save",
                        "Save",
                        ButtonKind::Primary,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx)),
                    ))
                    .child(button(
                        "tunnel-cancel",
                        "Cancel",
                        ButtonKind::Normal,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.form = None;
                            cx.notify();
                        }),
                    )),
            )
    }
}

impl Render for TunnelManager {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.form {
            Some(form) => self.render_form(form, cx),
            None => self.render_list(cx),
        };
        div()
            .id("tunnel-manager")
            .key_context("Overlay")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .flex()
            .flex_col()
            .gap(px(12.))
            .w(px(560.))
            .max_w(gpui::relative(0.94))
            .max_h(gpui::relative(0.92))
            .overflow_y_scroll()
            .p(px(20.))
            .rounded(px(theme::radius::LG))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(dialog_title("Tunnels"))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .when(self.form.is_none(), |d| {
                                d.child(button(
                                    "tunnel-new",
                                    "New tunnel",
                                    ButtonKind::Primary,
                                    true,
                                    cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.new_form(None, window, cx)
                                    }),
                                ))
                            })
                            .child(button(
                                "tunnel-close",
                                "Close",
                                ButtonKind::Normal,
                                true,
                                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(TunnelsClosed)),
                            )),
                    ),
            )
            .when_some(self.error.clone(), |d, e| d.child(error_text(e)))
            .child(body)
    }
}

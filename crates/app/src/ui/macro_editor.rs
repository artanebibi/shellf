//! The macro editor (spec F8): the list of saved macros (new, rename, duplicate, delete),
//! a multi-line body with live parse errors, and "Run in this pane" or "Run in MultiExec
//! panes".
//!
//! Macro names and text are machine data (they can hold a typed password): read from the
//! vault on a background thread, shown on screen only, wiped when the dialog closes or the
//! app locks, never logged.

use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FocusHandle, FontWeight, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Window, div, prelude::*,
};
use shellf_core::macros::{HELP, parse};
use shellf_core::{Macro, MacroId};
use zeroize::Zeroizing;

use super::text_field::{TextField, TextFieldEvent};
use super::theme::{self, px, radius, space, text};
use super::widgets::{ButtonKind, button, dialog_title, error_text, paragraph, truncated};
use crate::actions::CloseOverlay;
use crate::services::Services;

/// The dialog asks to close.
pub struct MacrosClosed;

pub struct MacroEditor {
    services: Rc<Services>,
    focus: FocusHandle,
    /// Saved macros by name (machine data: on screen only).
    rows: Vec<(MacroId, String)>,
    loaded: bool,
    /// The macro in the fields; `None` with fields shown: a new, unsaved macro.
    selected: Option<MacroId>,
    editing: bool,
    name: Entity<TextField>,
    body: Entity<TextField>,
    parse_error: Option<SharedString>,
    error: Option<SharedString>,
    note: Option<SharedString>,
    confirm_delete: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<MacrosClosed> for MacroEditor {}

impl MacroEditor {
    pub fn new(
        services: Rc<Services>,
        select: Option<MacroId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| TextField::new(cx, "Macro name", false, 1));
        let body = cx.new(|cx| TextField::new(cx, "ls -la{enter}", false, 2).multiline(10));
        let subscriptions = vec![cx.subscribe_in(
            &body,
            window,
            |this: &mut Self, _, event: &TextFieldEvent, _, cx| {
                if *event == TextFieldEvent::Changed {
                    this.check(cx);
                }
            },
        )];
        let this = Self {
            services,
            focus: cx.focus_handle(),
            rows: Vec::new(),
            loaded: false,
            selected: None,
            editing: false,
            name,
            body,
            parse_error: None,
            error: None,
            note: None,
            confirm_delete: false,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        if let Some(id) = select {
            cx.defer_in(window, move |this, window, cx| {
                this.select(id, window, cx);
            });
        }
        this
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    /// Wipes the machine data the dialog holds (close and lock).
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        self.name.update(cx, |f, cx| f.clear(cx));
        self.body.update(cx, |f, cx| f.clear(cx));
    }

    fn reload(&self, cx: &mut Context<Self>) {
        let read = self.services.read_vault(
            |data| {
                let mut rows: Vec<(MacroId, String)> =
                    data.macros.iter().map(|m| (m.id, m.name.clone())).collect();
                rows.sort_by_key(|(_, n)| n.to_lowercase());
                rows
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let rows = read.await;
            let _ = this.update(cx, |this, cx| {
                match rows {
                    Some(rows) => {
                        this.rows = rows;
                        this.loaded = true;
                    }
                    None => this.error = Some("shellf is locked.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows macro `id` in the fields, with the name field focused (after a recording).
    pub fn select(&mut self, id: MacroId, window: &mut Window, cx: &mut Context<Self>) {
        let read = self.services.read_vault(
            move |data| {
                data.macros.iter().find(|m| m.id == id).map(|m| {
                    (
                        Zeroizing::new(m.name.clone()),
                        Zeroizing::new(m.text.clone()),
                    )
                })
            },
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if let Some(Some((name, text))) = read.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.fill(Some(id), &name, &text, window, cx);
                });
            }
        })
        .detach();
    }

    fn fill(
        &mut self,
        id: Option<MacroId>,
        name: &str,
        body: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = id;
        self.editing = true;
        self.confirm_delete = false;
        self.error = None;
        self.note = None;
        self.name.update(cx, |f, cx| f.set_text(name, cx));
        self.body.update(cx, |f, cx| f.set_text(body, cx));
        self.check(cx);
        self.name.read(cx).focus(window);
        cx.notify();
    }

    /// Parses the body again and shows the first error, if any.
    fn check(&mut self, cx: &mut Context<Self>) {
        let result = parse(self.body.read(cx).text());
        self.parse_error = result.err().map(|e| SharedString::from(e.to_string()));
        let invalid = self.parse_error.is_some();
        self.body.update(cx, |f, cx| f.set_invalid(invalid, cx));
        cx.notify();
    }

    fn close(&mut self, _: &CloseOverlay, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(MacrosClosed);
    }

    fn save(&mut self, duplicate: bool, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_owned();
        if name.is_empty() {
            self.error = Some("Give the macro a name.".into());
            cx.notify();
            return;
        }
        let text = self.body.read(cx).text().to_owned();
        let (id, name) = match (duplicate, self.selected) {
            (false, Some(id)) => (id, name),
            (true, _) => (MacroId::new(), format!("{name} (copy)")),
            (false, None) => (MacroId::new(), name),
        };
        let shown_name = Zeroizing::new(name.clone());
        let shown_text = Zeroizing::new(text.clone());
        let task = self.services.edit_vault(
            move |data| {
                let m = Macro { id, name, text };
                match data.macros.iter_mut().find(|x| x.id == id) {
                    Some(old) => *old = m,
                    None => data.macros.push(m),
                }
            },
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(()) => {
                        log::info!("a macro was saved in the vault");
                        this.reload(cx);
                        if duplicate {
                            this.fill(Some(id), &shown_name, &shown_text, window, cx);
                        } else {
                            this.selected = Some(id);
                        }
                        this.note = Some("Saved.".into());
                        this.error = None;
                    }
                    Err(e) => this.error = Some(e.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        self.confirm_delete = false;
        let Some(id) = self.selected else {
            self.editing = false;
            cx.notify();
            return;
        };
        let task = self.services.edit_vault(
            move |data| {
                data.macros.retain(|m| m.id != id);
                // A session's start macro that is gone is ignored when it runs; clear it.
                for s in &mut data.sessions {
                    if s.on_login.start_macro == Some(id) {
                        s.on_login.start_macro = None;
                    }
                }
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.selected = None;
                        this.editing = false;
                        this.name.update(cx, |f, cx| f.clear(cx));
                        this.body.update(cx, |f, cx| f.clear(cx));
                        this.note = Some("Deleted.".into());
                    }
                    Err(e) => this.error = Some(e.into()),
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    /// Runs the body as it is in the field (saved or not), then closes so the panes show.
    fn run(&mut self, multiexec: bool, cx: &mut Context<Self>) {
        let targets = {
            let sessions = self.services.sessions.borrow();
            if multiexec {
                sessions.multiexec_panes()
            } else {
                sessions.active_id().into_iter().collect()
            }
        };
        let text = Zeroizing::new(self.body.read(cx).text().to_owned());
        match self.services.run_macro_text(&text, targets, cx) {
            Ok(()) => cx.emit(MacrosClosed),
            Err(e) => {
                self.error = Some(e.into());
                cx.notify();
            }
        }
    }

    fn render_list(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let mut list = div()
            .id("macro-list")
            .flex()
            .flex_col()
            .gap(px(2.))
            .w(px(180.))
            .flex_none()
            .max_h(px(360.))
            .overflow_y_scroll();
        if self.loaded && self.rows.is_empty() {
            list = list.child(
                div()
                    .text_size(px(text::SM))
                    .text_color(theme::text_muted())
                    .child("No macros yet. Make one here, or record one with Ctrl+Shift+R."),
            );
        }
        for (i, (id, name)) in self.rows.iter().enumerate() {
            let id = *id;
            let selected = self.selected == Some(id);
            list = list.child(
                div()
                    .id(("macro-row", i))
                    .px(px(space::SM))
                    .py(px(space::XS))
                    .rounded(px(radius::MD))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .cursor_pointer()
                    .text_size(px(text::MD))
                    .when(selected, |d| {
                        d.bg(theme::accent_soft()).text_color(theme::accent())
                    })
                    .hover(|s| s.bg(theme::hover()))
                    .tab_index(3)
                    .focus(|s| s.border_color(theme::border_focus()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.select(id, window, cx)
                    }))
                    .child(truncated(SharedString::from(name.clone()))),
            );
        }
        list
    }

    fn render_body(&self, cx: &mut Context<Self>) -> gpui::Div {
        if !self.editing {
            return div().flex_1().min_w(px(0.)).child(paragraph(
                "Choose a macro on the left, or make a new one. A macro types text and keys \
                 into a terminal, with pauses: for example a login sequence or a few commands.",
            ));
        }
        let (has_pane, multiexec) = {
            let sessions = self.services.sessions.borrow();
            (
                sessions.active_id().is_some(),
                !sessions.multiexec_panes().is_empty(),
            )
        };
        let ok = self.parse_error.is_none();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .gap(px(space::SM))
            .child(self.name.clone())
            .child(
                div()
                    .id("macro-body")
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .child(self.body.clone()),
            )
            .child(
                div()
                    .text_size(px(text::SM))
                    .text_color(theme::text_muted())
                    .child(HELP),
            )
            .when_some(self.parse_error.clone(), |d, e| d.child(error_text(e)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(space::SM))
                    .child(button(
                        "macro-save",
                        "Save",
                        ButtonKind::Primary,
                        true,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.save(false, window, cx)
                        }),
                    ))
                    .child(button(
                        "macro-run",
                        "Run in this pane",
                        ButtonKind::Normal,
                        ok && has_pane,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.run(false, cx)),
                    ))
                    .child(button(
                        "macro-run-all",
                        "Run in MultiExec panes",
                        ButtonKind::Normal,
                        ok && multiexec,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.run(true, cx)),
                    ))
                    .when(self.selected.is_some(), |d| {
                        d.child(button(
                            "macro-duplicate",
                            "Duplicate",
                            ButtonKind::Normal,
                            true,
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.save(true, window, cx)
                            }),
                        ))
                    })
                    .child(button(
                        "macro-delete",
                        if self.confirm_delete {
                            "Really delete"
                        } else {
                            "Delete"
                        },
                        ButtonKind::Danger,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            if this.confirm_delete {
                                this.delete(cx);
                            } else {
                                this.confirm_delete = true;
                            }
                            cx.notify();
                        }),
                    )),
            )
    }
}

impl Render for MacroEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("macro-editor")
            .key_context("Overlay")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .flex()
            .flex_col()
            .gap(px(12.))
            .w(px(760.))
            .max_w(gpui::relative(0.94))
            .max_h(gpui::relative(0.92))
            .overflow_y_scroll()
            .p(px(20.))
            .rounded(px(radius::LG))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(dialog_title("Macros"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(button(
                                "macro-new",
                                "New macro",
                                ButtonKind::Primary,
                                true,
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.fill(None, "", "", window, cx)
                                }),
                            ))
                            .child(button(
                                "macro-close",
                                "Close",
                                ButtonKind::Normal,
                                true,
                                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(MacrosClosed)),
                            )),
                    ),
            )
            .when_some(self.error.clone(), |d, e| d.child(error_text(e)))
            .when_some(self.note.clone(), |d, n| {
                d.child(
                    div()
                        .text_size(px(text::SM))
                        .text_color(theme::success())
                        .font_weight(FontWeight::MEDIUM)
                        .child(n),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(px(space::LG))
                    .child(self.render_list(cx))
                    .child(self.render_body(cx)),
            )
    }
}

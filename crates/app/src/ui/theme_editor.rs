//! The theme editor (spec F11 "Editor"): the 16 ANSI colours, text, background, cursor and
//! selection, each with a colour picker and a hex field; a live preview on the terminal and
//! a sample; readability warnings in plain words; Save as a user theme.

use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    SharedString, Subscription, Window, div, prelude::*,
};

use super::theme::px;
use shellf_themes::Theme;
use shellf_themes::color::Hsv;

use super::color_picker::{color_picker, swatch};
use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{ButtonKind, button, error_text};
use crate::logic::theme_editor::{EditorState, Slot};
use crate::services::Services;

pub enum ThemeEditorEvent {
    /// Saved under this name.
    Saved(String),
    Cancelled,
}

pub struct ThemeEditor {
    services: Rc<Services>,
    focus_handle: FocusHandle,
    state: EditorState,
    /// The user theme this edit replaces (`None`: a new copy).
    replaces: Option<String>,
    hex: Entity<TextField>,
    name: Entity<TextField>,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ThemeEditorEvent> for ThemeEditor {}

impl Focusable for ThemeEditor {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ThemeEditor {
    /// Edits `theme`; `replaces` names the user theme it overwrites when saved.
    pub fn new(
        services: Rc<Services>,
        theme: Theme,
        replaces: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hex = cx.new(|cx| TextField::new(cx, "#rrggbb", false, 1));
        let name = cx.new(|cx| TextField::new(cx, "Theme name", false, 2));
        name.update(cx, |f, cx| f.set_text(&theme.name, cx));
        let subscriptions = vec![cx.subscribe_in(
            &hex,
            window,
            |this, field, event: &TextFieldEvent, _, cx| {
                if matches!(event, TextFieldEvent::Changed) {
                    let text = field.read(cx).text().to_string();
                    let ok = this.state.set_hex(&text);
                    field.update(cx, |f, cx| f.set_invalid(!ok && !text.is_empty(), cx));
                    if ok {
                        this.preview(cx);
                    }
                }
            },
        )];
        let this = Self {
            services,
            focus_handle: cx.focus_handle(),
            state: EditorState::new(theme),
            replaces,
            hex,
            name,
            error: None,
            _subscriptions: subscriptions,
        };
        this.sync_hex(cx);
        this.preview(cx);
        this
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus_handle);
    }

    fn preview(&self, cx: &mut Context<Self>) {
        self.services.preview_theme_value(&self.state.theme, cx);
        cx.notify();
    }

    fn sync_hex(&self, cx: &mut Context<Self>) {
        let hex = self.state.color().to_hex();
        self.hex.update(cx, |f, cx| {
            f.set_text(&hex, cx);
            f.set_invalid(false, cx);
        });
    }

    fn select(&mut self, slot: Slot, cx: &mut Context<Self>) {
        self.state.select(slot);
        self.sync_hex(cx);
        cx.notify();
    }

    fn set_hsv(&mut self, hsv: Hsv, cx: &mut Context<Self>) {
        self.state.set_hsv(hsv);
        self.sync_hex(cx);
        self.preview(cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let mut theme = self.state.theme.clone();
        let typed = Theme::clean_name(self.name.read(cx).text());
        let services = self.services.clone();
        let same_name = self
            .replaces
            .as_deref()
            .is_some_and(|old| old.eq_ignore_ascii_case(&typed));
        if let Some(old) = self.replaces.clone().filter(|_| !same_name) {
            services.delete_user_theme(&old, cx).detach();
        }
        theme.name = if same_name {
            typed
        } else {
            services.themes.borrow().unique_name(&typed)
        };
        let (name, task) = services.save_user_theme(theme, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => cx.emit(ThemeEditorEvent::Saved(name)),
                Err(err) => {
                    this.error = Some(err.into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            cx.emit(ThemeEditorEvent::Cancelled);
        }
    }

    fn render_slots(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut list = div().flex().flex_col().gap(px(1.)).w(px(190.)).flex_none();
        for (i, slot) in Slot::all().enumerate() {
            let selected = slot == self.state.slot();
            let color = slot.get(&self.state.theme);
            if i == 4 {
                list = list.child(div().h(px(6.)));
            }
            list = list.child(
                div()
                    .id(("slot", i))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(theme::radius::MD))
                    .cursor_pointer()
                    .text_size(px(theme::text::MD))
                    .map(|d| {
                        if selected {
                            d.bg(theme::accent_soft())
                        } else {
                            d.hover(|s| s.bg(theme::hover()))
                        }
                    })
                    .child(swatch(color, 14.))
                    .child(div().flex_1().min_w(px(0.)).child(slot.label()))
                    .child(
                        div()
                            .font_family(theme::MONO_FONT)
                            .text_color(theme::text_muted())
                            .child(color.to_hex()),
                    )
                    .on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.select(slot, cx)),
                    ),
            );
        }
        list
    }

    fn render_sample(&self) -> gpui::Div {
        let t = &self.state.theme;
        let c = |c| theme::rgba(c);
        let mut normal = div().flex().gap(px(6.));
        let mut bright = div().flex().gap(px(6.));
        for i in 0..8 {
            normal = normal.child(div().text_color(c(t.ansi[i])).child(format!("{i}")));
            bright = bright.child(
                div()
                    .text_color(c(t.ansi[i + 8]))
                    .child(format!("{}", i + 8)),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p(px(8.))
            .rounded(px(theme::radius::LG))
            .border_1()
            .border_color(theme::border())
            .bg(c(t.background))
            .text_color(c(t.foreground))
            .font_family(theme::MONO_FONT)
            .text_size(px(theme::text::MD))
            .child(
                div()
                    .flex()
                    .child(div().text_color(c(t.ansi[2])).child("user@host"))
                    .child(":")
                    .child(div().text_color(c(t.ansi[4])).child("~/logs"))
                    .child("$ tail app.log"),
            )
            .child(
                div()
                    .flex()
                    .child(div().text_color(c(t.ansi[1])).child("ERROR "))
                    .child(div().text_color(c(t.ansi[3])).child("WARN "))
                    .child(div().text_color(c(t.ansi[6])).child("INFO "))
                    .child(div().text_color(c(t.ansi[5])).child("DEBUG")),
            )
            .child(
                div()
                    .flex()
                    .child("Some ")
                    .child(div().bg(c(t.effective_selection())).child("selected"))
                    .child(" text ")
                    .child(div().w(px(8.)).h(px(16.)).bg(c(t.cursor))),
            )
            .child(normal)
            .child(bright)
    }
}

impl Render for ThemeEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picker = color_picker(self.state.hsv(), cx, |this: &mut Self, hsv, _, cx| {
            this.set_hsv(hsv, cx)
        });
        let warnings = shellf_themes::contrast::warnings(&self.state.theme);
        let mut warning_list = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(px(theme::text::SM));
        if warnings.is_empty() {
            warning_list = warning_list.child(
                div()
                    .text_color(theme::success())
                    .child("All text in this theme is easy to read."),
            );
        }
        for w in warnings.iter().take(4) {
            warning_list =
                warning_list.child(div().text_color(theme::warning()).child(w.message.clone()));
        }
        if warnings.len() > 4 {
            warning_list = warning_list.child(
                div()
                    .text_color(theme::text_muted())
                    .child(format!("and {} more", warnings.len() - 4)),
            );
        }
        let right = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .flex_1()
            .min_w(px(0.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(theme::text::MD))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.state.slot().label()),
                    )
                    .child(swatch(self.state.color(), 20.))
                    .child(div().w(px(110.)).child(self.hex.clone())),
            )
            .child(picker)
            .child(self.render_sample())
            .child(warning_list);
        div()
            .id("theme-editor")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().text_size(px(theme::text::MD)).child("Name"))
                    .child(div().flex_1().min_w(px(0.)).child(self.name.clone())),
            )
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .child(self.render_slots(cx))
                    .child(right),
            )
            .when_some(self.error.clone(), |d, e| d.child(error_text(e)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.))
                    .child(button(
                        "editor-cancel",
                        "Cancel",
                        ButtonKind::Normal,
                        true,
                        cx.listener(|_, _: &ClickEvent, _, cx| {
                            cx.emit(ThemeEditorEvent::Cancelled)
                        }),
                    ))
                    .child(button(
                        "editor-save",
                        "Save theme",
                        ButtonKind::Primary,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx)),
                    )),
            )
    }
}

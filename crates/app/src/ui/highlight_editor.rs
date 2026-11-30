//! Settings → Highlighting (spec F12): highlighting on or off, which sets are on for every
//! session, the user's own sets and rules with a live try-out line, and the built-in sets
//! (read-only; duplicate one to change a copy). Also the per-folder / per-session set
//! chooser used by the session form and the folder dialog.
//!
//! Rule text and set names are machine data: shown on screen only, never logged.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, Context, Div, Entity, FontWeight, SharedString, Subscription, Window, div,
    prelude::*,
};

use super::theme::px;
use shellf_core::{HighlightChoice, HighlightColor, HighlightRule, HighlightStyle, RgbColor};

use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{ButtonKind, button, checkbox, chip, error_text, paragraph, subheading};
use crate::logic::highlight_editor::{EditorState, describe};
use crate::services::Services;

const SAMPLE: &str = "Nov 28 10:20:32 web-01 sshd[999]: error: connect to 192.168.1.10 port 22 failed: Connection refused (took 12ms)";

pub struct HighlightEditor {
    services: Rc<Services>,
    state: EditorState,
    pattern: Entity<TextField>,
    set_name: Entity<TextField>,
    sample: Entity<TextField>,
    message: Option<(bool, SharedString)>,
    /// The working copy was taken after the user's sets were read from the vault.
    ready: bool,
    _subscriptions: Vec<Subscription>,
}

impl HighlightEditor {
    pub fn new(services: Rc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pattern = cx.new(|cx| TextField::new(cx, "Word or regular expression", false, 1));
        let set_name = cx.new(|cx| TextField::new(cx, "Set name", false, 2));
        let sample = cx.new(|cx| TextField::new(cx, "Paste sample output here", false, 3));
        sample.update(cx, |f, cx| f.set_text(SAMPLE, cx));
        let subscriptions = vec![
            cx.subscribe_in(
                &pattern,
                window,
                |this, field, event: &TextFieldEvent, _, cx| match event {
                    TextFieldEvent::Changed => {
                        this.state.draft.pattern = field.read(cx).text().to_string();
                        let bad = this.state.draft_error().is_some()
                            && !this.state.draft.pattern.is_empty();
                        field.update(cx, |f, cx| f.set_invalid(bad, cx));
                        cx.notify();
                    }
                    TextFieldEvent::Submitted => this.save_rule(cx),
                },
            ),
            cx.subscribe_in(
                &set_name,
                window,
                |this, field, event: &TextFieldEvent, _, cx| {
                    if matches!(event, TextFieldEvent::Submitted) {
                        let name = field.read(cx).text().to_string();
                        if this.state.rename(&name) {
                            this.persist(cx);
                        }
                    }
                },
            ),
            cx.observe(&sample, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            ready: services.highlight_ready(),
            state: EditorState::new(services.user_highlight_sets()),
            services,
            pattern,
            set_name,
            sample,
            message: None,
            _subscriptions: subscriptions,
        };
        this.sync_fields(cx);
        this
    }

    /// Clears the fields (on lock or when Settings closes): they can hold machine data.
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.pattern.update(cx, |f, cx| f.clear(cx));
        self.set_name.update(cx, |f, cx| f.clear(cx));
        self.sample.update(cx, |f, cx| f.clear(cx));
        self.state = EditorState::new(Vec::new());
    }

    fn sync_fields(&mut self, cx: &mut Context<Self>) {
        let pattern = self.state.draft.pattern.clone();
        self.pattern.update(cx, |f, cx| {
            f.set_text(&pattern, cx);
            f.set_invalid(false, cx);
        });
        let name = self
            .state
            .current()
            .map(|s| s.name.clone())
            .unwrap_or_default();
        self.set_name.update(cx, |f, cx| f.set_text(&name, cx));
        cx.notify();
    }

    /// Saves the user's sets to the vault (background) and uses them in every tab.
    fn persist(&mut self, cx: &mut Context<Self>) {
        let task = self
            .services
            .save_highlight_sets(self.state.sets.clone(), cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.message = match result {
                    Ok(()) => Some((true, "Saved.".into())),
                    Err(err) => Some((false, err.into())),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn save_rule(&mut self, cx: &mut Context<Self>) {
        match self.state.apply_draft() {
            Ok(()) => self.persist(cx),
            Err(err) => self.message = Some((false, err.into())),
        }
        cx.notify();
    }

    fn change(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut EditorState) -> bool) {
        if edit(&mut self.state) {
            self.persist(cx);
        }
        self.sync_fields(cx);
    }

    fn toggle_draft(&mut self, cx: &mut Context<Self>, flip: fn(&mut HighlightRule)) {
        flip(&mut self.state.draft);
        let bad = self.state.draft_error().is_some() && !self.state.draft.pattern.is_empty();
        self.pattern.update(cx, |f, cx| f.set_invalid(bad, cx));
        cx.notify();
    }

    /// Whether set `id` is on for every session (Settings), and its default.
    fn globally_on(&self, id: &str, default: bool) -> bool {
        self.services
            .settings
            .borrow()
            .highlight
            .sets
            .get(id)
            .unwrap_or(default)
    }

    fn set_globally(&mut self, id: String, default: bool, cx: &mut Context<Self>) {
        let on = !self.globally_on(&id, default);
        {
            let mut settings = self.services.settings.borrow_mut();
            let value = (on != default).then_some(on);
            settings.highlight.sets.set(&id, value);
        }
        self.services.save_settings(cx).detach();
        self.services.notify_sessions(cx);
        cx.notify();
    }

    fn ansi(&self) -> [RgbColor; 16] {
        theme::palette(&self.services.tab_theme(None)).ansi.map(rgb)
    }

    fn render_sets(&self, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col().gap(px(2.));
        let entries: Vec<(String, String, bool, bool)> = self
            .state
            .sets
            .iter()
            .map(|s| (s.id.clone(), s.name.clone(), s.on_by_default, false))
            .chain(
                self.state
                    .builtins()
                    .iter()
                    .map(|s| (s.id.clone(), s.name.clone(), s.on_by_default, true)),
            )
            .collect();
        for (i, (id, name, default, builtin)) in entries.into_iter().enumerate() {
            let selected = self.state.selected.as_deref() == Some(id.as_str());
            let on = self.globally_on(&id, default);
            let toggle_id = id.clone();
            let select_id = id.clone();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(checkbox(
                        ("hl-set-on", i),
                        on,
                        name,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.set_globally(toggle_id.clone(), default, cx);
                        }),
                    ))
                    .child(chip(
                        ("hl-set-select", i),
                        if builtin { "Built-in: view" } else { "Edit" },
                        selected,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.state.select(&select_id);
                            this.message = None;
                            this.sync_fields(cx);
                        }),
                    )),
            );
        }
        list
    }

    fn render_rules(&self, cx: &mut Context<Self>) -> Div {
        let Some(set) = self.state.current() else {
            return div();
        };
        let editable = self.state.current_is_editable();
        let ansi = self.ansi();
        let mut rules = div().flex().flex_col().gap(px(2.));
        if set.rules.is_empty() {
            rules = rules.child(paragraph(
                "No rules yet. Write one below and press Add rule.",
            ));
        }
        for (i, rule) in set.rules.iter().enumerate() {
            let selected = self.state.rule == Some(i);
            let mut text: String = rule.pattern.chars().take(60).collect();
            if rule.pattern.chars().count() > 60 {
                text.push('\u{2026}');
            }
            rules = rules.child(
                div()
                    .id(("hl-rule", i))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(theme::radius::MD))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(theme::accent_soft()))
                    .hover(|s| s.bg(theme::hover()))
                    .child(
                        div()
                            .w(px(20.))
                            .text_color(theme::text_muted())
                            .child(format!("{}", i + 1)),
                    )
                    .child(styled_text(text, &rule.style, &ansi).font_family(theme::MONO_FONT))
                    .child(
                        div()
                            .text_size(px(theme::text::SM))
                            .text_color(theme::text_muted())
                            .child(describe(rule)),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.state.select_rule(i);
                        this.message = None;
                        this.sync_fields(cx);
                    })),
            );
        }
        let mut panel = div().flex().flex_col().gap(px(8.));
        if editable {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w(px(0.)).child(self.set_name.clone()))
                    .child(button(
                        "hl-rename",
                        "Rename",
                        ButtonKind::Normal,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            let name = this.set_name.read(cx).text().to_string();
                            this.change(cx, |s| s.rename(&name));
                        }),
                    )),
            );
        } else {
            panel = panel.child(subheading(set.name.clone())).child(paragraph(
                "Built-in sets cannot be changed. Duplicate the set to change a copy.",
            ));
        }
        panel.child(rules)
    }

    fn colour_row(
        &self,
        id: &'static str,
        current: Option<HighlightColor>,
        set: fn(&mut HighlightStyle, Option<HighlightColor>),
        cx: &mut Context<Self>,
    ) -> Div {
        let ansi = self.ansi();
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .child(chip(
                (id, 99usize),
                "None",
                current.is_none(),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    set(&mut this.state.draft.style, None);
                    cx.notify();
                }),
            ));
        for (i, colour) in ansi.iter().enumerate() {
            let value = HighlightColor::Ansi(i as u8);
            let selected = current == Some(value);
            row = row.child(
                div()
                    .id((id, i))
                    .size(px(20.))
                    .rounded(px(theme::radius::MD))
                    .border_2()
                    .border_color(if selected {
                        theme::accent()
                    } else {
                        theme::border()
                    })
                    .bg(theme::rgba(*colour))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        set(&mut this.state.draft.style, Some(value));
                        cx.notify();
                    })),
            );
        }
        if let Some(HighlightColor::Rgb(c)) = current {
            row = row.child(
                div()
                    .size(px(20.))
                    .rounded(px(theme::radius::MD))
                    .border_2()
                    .border_color(theme::accent())
                    .bg(theme::rgba(c)),
            );
        }
        row
    }

    fn render_rule_form(&self, cx: &mut Context<Self>) -> Div {
        let d = &self.state.draft;
        let toggle =
            |id: &'static str, checked: bool, label: &'static str, flip: fn(&mut HighlightRule)| {
                checkbox(
                    id,
                    checked,
                    label,
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_draft(cx, flip)),
                )
            };
        let flags = div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(toggle("hl-regex", d.regex, "Regular expression", |r| {
                r.regex = !r.regex
            }))
            .child(toggle("hl-case", d.case_sensitive, "Case-sensitive", |r| {
                r.case_sensitive = !r.case_sensitive
            }))
            .child(toggle("hl-word", d.whole_word, "Whole word", |r| {
                r.whole_word = !r.whole_word
            }))
            .child(toggle("hl-bold", d.style.bold, "Bold", |r| {
                r.style.bold = !r.style.bold
            }))
            .child(toggle(
                "hl-underline",
                d.style.underline,
                "Underline",
                |r| r.style.underline = !r.style.underline,
            ))
            .child(toggle(
                "hl-over",
                d.style.over_program_colours,
                "Also over text the program coloured",
                |r| r.style.over_program_colours = !r.style.over_program_colours,
            ))
            .child(toggle("hl-enabled", d.enabled, "Rule on", |r| {
                r.enabled = !r.enabled
            }));
        let editing = self.state.rule.is_some();
        let error = self
            .state
            .draft_error()
            .filter(|_| !self.state.draft.pattern.is_empty());
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(button(
                "hl-save-rule",
                if editing { "Save rule" } else { "Add rule" },
                ButtonKind::Primary,
                error.is_none() && !self.state.draft.pattern.is_empty(),
                cx.listener(|this, _: &ClickEvent, _, cx| this.save_rule(cx)),
            ))
            .child(button(
                "hl-new-rule",
                "New rule",
                ButtonKind::Normal,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.state.new_rule();
                    this.sync_fields(cx);
                }),
            ))
            .child(button(
                "hl-up",
                "Move up",
                ButtonKind::Normal,
                editing,
                cx.listener(|this, _: &ClickEvent, _, cx| this.change(cx, |s| s.move_rule(true))),
            ))
            .child(button(
                "hl-down",
                "Move down",
                ButtonKind::Normal,
                editing,
                cx.listener(|this, _: &ClickEvent, _, cx| this.change(cx, |s| s.move_rule(false))),
            ))
            .child(button(
                "hl-delete-rule",
                "Delete rule",
                ButtonKind::Normal,
                editing,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.change(cx, EditorState::delete_rule)
                }),
            ));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(subheading(if editing { "Edit rule" } else { "New rule" }))
            .child(self.pattern.clone())
            .when_some(error, |d, e| d.child(error_text(e)))
            .child(flags)
            .child(
                div()
                    .text_size(px(theme::text::MD))
                    .text_color(theme::text_muted())
                    .child("Text colour"),
            )
            .child(self.colour_row("hl-fg", self.state.draft.style.fg, |s, c| s.fg = c, cx))
            .child(
                div()
                    .text_size(px(theme::text::MD))
                    .text_color(theme::text_muted())
                    .child("Background"),
            )
            .child(self.colour_row("hl-bg", self.state.draft.style.bg, |s, c| s.bg = c, cx))
            .child(buttons)
    }

    fn render_try(&self, cx: &App) -> Div {
        let text = self.sample.read(cx).text().to_string();
        let ansi = self.ansi();
        let palette = theme::palette(&self.services.tab_theme(None));
        let mut line = div()
            .flex()
            .flex_wrap()
            .p(px(8.))
            .rounded(px(theme::radius::MD))
            .bg(theme::rgba(rgb(palette.background)))
            .text_color(theme::rgba(rgb(palette.foreground)))
            .font_family(theme::MONO_FONT)
            .text_size(px(theme::text::MD));
        for piece in self.state.preview(&text) {
            line = line.child(match piece.style {
                Some(style) => styled_text(piece.text, &style, &ansi),
                None => div().child(piece.text),
            });
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(subheading("Try it"))
            .child(paragraph(
                "Paste sample output: the selected set's matches show below as you type.",
            ))
            .child(self.sample.clone())
            .child(line)
    }
}

fn rgb(c: shellf_term::Rgb) -> RgbColor {
    RgbColor::new(c.r, c.g, c.b)
}

/// Text painted the way a rule paints it (on the theme's colours).
fn styled_text(
    text: impl Into<SharedString>,
    style: &HighlightStyle,
    ansi: &[RgbColor; 16],
) -> Div {
    let colour = |c: HighlightColor| match c {
        HighlightColor::Ansi(i) => ansi[usize::from(i & 15)],
        HighlightColor::Rgb(c) => c,
    };
    div()
        .when_some(style.fg, |d, c| d.text_color(theme::rgba(colour(c))))
        .when_some(style.bg, |d, c| d.bg(theme::rgba(colour(c))))
        .when(style.bold, |d| d.font_weight(FontWeight::BOLD))
        .when(style.underline, |d| d.underline())
        .child(text.into())
}

impl Render for HighlightEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.ready && self.services.highlight_ready() {
            self.state = EditorState::new(self.services.user_highlight_sets());
            self.ready = true;
            self.sync_fields(cx);
        }
        let enabled = self.services.settings.borrow().highlight.enabled;
        let editable = self.state.current_is_editable();
        let problems = self.state.problems();
        let set_buttons = div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(button(
                "hl-new-set",
                "New set",
                ButtonKind::Normal,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.change(cx, |s| {
                        s.add_set("My rules");
                        true
                    })
                }),
            ))
            .child(button(
                "hl-duplicate",
                "Duplicate",
                ButtonKind::Normal,
                self.state.current().is_some(),
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.change(cx, |s| s.duplicate().is_some())
                }),
            ))
            .child(button(
                "hl-set-up",
                "Move up",
                ButtonKind::Normal,
                editable,
                cx.listener(|this, _: &ClickEvent, _, cx| this.change(cx, |s| s.move_set(true))),
            ))
            .child(button(
                "hl-set-down",
                "Move down",
                ButtonKind::Normal,
                editable,
                cx.listener(|this, _: &ClickEvent, _, cx| this.change(cx, |s| s.move_set(false))),
            ))
            .child(button(
                "hl-delete-set",
                "Delete set",
                ButtonKind::Normal,
                editable,
                cx.listener(|this, _: &ClickEvent, _, cx| this.change(cx, EditorState::delete_set)),
            ));
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(checkbox(
                "hl-enabled-all",
                enabled,
                "Keyword highlighting on",
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    {
                        let mut s = this.services.settings.borrow_mut();
                        s.highlight.enabled = !s.highlight.enabled;
                    }
                    this.services.save_settings(cx).detach();
                    this.services.notify_sessions(cx);
                    cx.notify();
                }),
            ))
            .child(paragraph(
                "Ctrl+Shift+H pauses it in one tab. It switches off by itself in full-screen \
                 programs such as vim, htop and less. Your own sets come first; within a set \
                 the first rule that matches wins.",
            ))
            .child(subheading("Rule sets (tick: on for every session)"))
            .child(paragraph(
                "Folders and sessions can switch sets on or off for themselves (folder menu \
                 → Theme and tab colour; session form → Advanced → Look).",
            ))
            .child(self.render_sets(cx))
            .child(set_buttons)
            .child(self.render_rules(cx))
            .when(!problems.is_empty(), |d| {
                d.children(problems.into_iter().map(error_text))
            })
            .when(editable, |d| d.child(self.render_rule_form(cx)))
            .when_some(self.message.clone(), |d, (ok, text)| {
                d.child(if ok {
                    div().text_color(theme::success()).child(text)
                } else {
                    error_text(text)
                })
            })
            .child(self.render_try(cx))
    }
}

/// One row per set with Inherit / On / Off, for a folder's or a session's own choice.
/// `set` receives the set id and the new value (`None` = inherit).
pub fn highlight_choice<V: 'static>(
    id: &'static str,
    sets: &[(String, String, bool)],
    choice: &HighlightChoice,
    set: fn(&mut V, &str, Option<bool>),
    cx: &mut Context<V>,
) -> Div {
    let mut list = div().flex().flex_col().gap(px(4.));
    for (i, (set_id, name, _)) in sets.iter().enumerate() {
        let current = choice.get(set_id);
        let mut row = div().flex().items_center().gap(px(6.)).child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(theme::text::MD))
                .child(name.clone()),
        );
        for (k, (value, label)) in [(None, "Inherit"), (Some(true), "On"), (Some(false), "Off")]
            .into_iter()
            .enumerate()
        {
            let set_id = set_id.clone();
            row = row.child(chip(
                SharedString::from(format!("{id}-{i}-{k}")),
                label,
                current == value,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    set(this, &set_id, value);
                    cx.notify();
                }),
            ));
        }
        list = list.child(row);
    }
    list
}

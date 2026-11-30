//! The theme picker (Ctrl+Shift+T, spec F11): moving through the list previews each theme
//! live on the active terminal and the window; Enter applies it and saves the settings,
//! Esc goes back. Import (button or drag and drop), export, duplicate and edit, delete.
//!
//! It floats at the top right without dimming the window, so the preview stays visible.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, ExternalPaths, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, PathPromptOptions, ScrollHandle, SharedString, Subscription, Window, div,
    prelude::*,
};

use super::theme::px;
use shellf_themes::format::{ExportFormat, export_file_name};
use shellf_themes::{Origin, Theme};

use super::color_picker::swatch;
use super::theme;
use super::theme_editor::{ThemeEditor, ThemeEditorEvent};
use super::widgets::{ButtonKind, button, error_text, tooltip};
use crate::logic::theme_picker::{PickerAction, ThemePickerState};
use crate::services::Services;

/// The picker tells the workspace to close it.
pub struct ThemePickerClosed;

/// File extensions the picker imports (also used for drag and drop onto the window).
pub const THEME_EXTENSIONS: [&str; 6] = ["json", "itermcolors", "yaml", "yml", "toml", "plist"];

/// True if any of the paths looks like a theme file.
pub fn has_theme_files(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| THEME_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
    })
}

pub struct ThemePicker {
    services: Rc<Services>,
    focus_handle: FocusHandle,
    state: ThemePickerState,
    scroll: ScrollHandle,
    /// The last import, export or delete result: (ok, text).
    status: Option<(bool, SharedString)>,
    export_open: bool,
    editor: Option<Entity<ThemeEditor>>,
    _editor_subscription: Option<Subscription>,
}

impl EventEmitter<ThemePickerClosed> for ThemePicker {}

impl Focusable for ThemePicker {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ThemePicker {
    pub fn new(services: Rc<Services>, cx: &mut Context<Self>) -> Self {
        let names = services.themes.borrow().names().map(String::from).collect();
        let current = services.settings.borrow().appearance.terminal_theme.clone();
        let state = ThemePickerState::new(names, &current);
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(state.selected());
        Self {
            services,
            focus_handle: cx.focus_handle(),
            state,
            scroll,
            status: None,
            export_open: false,
            editor: None,
            _editor_subscription: None,
        }
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus_handle);
    }

    fn run(&mut self, action: PickerAction, cx: &mut Context<Self>) {
        match action {
            PickerAction::None => {}
            PickerAction::Preview(name) => {
                self.services.preview_theme(&name, cx);
                self.scroll.scroll_to_item(self.state.selected());
                self.export_open = false;
                cx.notify();
            }
            PickerAction::Apply(name) => {
                self.services
                    .settings
                    .borrow_mut()
                    .appearance
                    .terminal_theme = name;
                self.services.save_settings(cx).detach();
                self.services.apply_appearance(cx);
                cx.emit(ThemePickerClosed);
            }
            PickerAction::Revert(_) => {
                self.services.apply_appearance(cx);
                cx.emit(ThemePickerClosed);
            }
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_some() {
            return;
        }
        let action = match event.keystroke.key.as_str() {
            "up" => self.state.move_by(-1),
            "down" => self.state.move_by(1),
            "pageup" => self.state.move_by(-8),
            "pagedown" => self.state.move_by(8),
            "home" => self.state.jump(false),
            "end" => self.state.jump(true),
            "enter" => self.state.apply(),
            "escape" => self.state.cancel(),
            _ => return,
        };
        cx.stop_propagation();
        self.run(action, cx);
    }

    /// Re-reads the names after the list changed and selects `select`.
    fn reload(&mut self, select: Option<&str>, cx: &mut Context<Self>) {
        let names = self
            .services
            .themes
            .borrow()
            .names()
            .map(String::from)
            .collect();
        let action = self.state.set_names(names, select);
        self.run(action, cx);
        cx.notify();
    }

    fn selected_theme(&self) -> Option<(Theme, Origin)> {
        let name = self.state.selected_name()?;
        let themes = self.services.themes.borrow();
        Some((themes.get(name)?.clone(), themes.origin(name)?))
    }

    // ----- Import and export -----

    fn prompt_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| this.import(paths, cx));
            }
        })
        .detach();
    }

    /// Imports files (from the Import button or dropped on the window).
    pub fn import(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.editor.is_some() {
            return;
        }
        self.status = Some((true, "Importing\u{2026}".into()));
        cx.notify();
        let task = self.services.import_theme_files(paths, cx);
        cx.spawn(async move |this, cx| {
            let report = task.await;
            let _ = this.update(cx, |this, cx| {
                let mut lines = Vec::new();
                match report.added.len() {
                    0 => {}
                    1 => lines.push(format!("Imported \u{201c}{}\u{201d}.", report.added[0])),
                    n => lines.push(format!("Imported {n} themes.")),
                }
                lines.extend(report.problems.iter().cloned());
                let ok = report.problems.is_empty();
                this.status = Some((ok, lines.join("\n").into()));
                this.reload(report.added.first().map(String::as_str), cx);
            });
        })
        .detach();
    }

    fn export(&mut self, format: ExportFormat, window: &mut Window, cx: &mut Context<Self>) {
        self.export_open = false;
        let Some((theme, _)) = self.selected_theme() else {
            return;
        };
        let suggested = export_file_name(&theme, format);
        // The user's profile folder; the save dialog lets them go anywhere from there.
        let start = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.services.data_dir.path().to_path_buf());
        let picked = cx.prompt_for_new_path(&start, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let Ok(task) = this.update(cx, |this, cx| {
                this.services.export_theme(&theme, format, path, cx)
            }) else {
                return;
            };
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.status = Some(match result {
                    Ok(()) => (
                        true,
                        format!("Exported \u{201c}{}\u{201d}.", theme.name).into(),
                    ),
                    Err(err) => (false, err.into()),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ----- Edit and delete -----

    fn open_editor(&mut self, copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((mut theme, origin)) = self.selected_theme() else {
            return;
        };
        let replaces = if copy || origin == Origin::Builtin {
            theme.name = self.services.themes.borrow().unique_name(&theme.name);
            None
        } else {
            Some(theme.name.clone())
        };
        let services = self.services.clone();
        let editor = cx.new(|cx| ThemeEditor::new(services, theme, replaces, window, cx));
        self._editor_subscription = Some(cx.subscribe_in(
            &editor,
            window,
            |this, _, event: &ThemeEditorEvent, window, cx| {
                this.editor = None;
                this._editor_subscription = None;
                match event {
                    ThemeEditorEvent::Saved(name) => {
                        this.status = Some((true, format!("Saved \u{201c}{name}\u{201d}.").into()));
                        let name = name.clone();
                        this.reload(Some(&name), cx);
                    }
                    ThemeEditorEvent::Cancelled => {
                        // Show the selected theme again instead of the edited one.
                        if let Some(name) = this.state.selected_name().map(String::from) {
                            this.services.preview_theme(&name, cx);
                        }
                    }
                }
                this.focus(window);
                cx.notify();
            },
        ));
        editor.read(cx).focus(window);
        self.editor = Some(editor);
        self.status = None;
        cx.notify();
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some((theme, Origin::User)) = self.selected_theme() else {
            return;
        };
        let task = self.services.delete_user_theme(&theme.name, cx);
        self.status = Some((
            true,
            format!("Deleted \u{201c}{}\u{201d}.", theme.name).into(),
        ));
        self.reload(None, cx);
        cx.spawn(async move |this, cx| {
            if let Err(err) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.status = Some((false, err.into()));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    // ----- Rendering -----

    fn render_list(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let themes = self.services.themes.borrow();
        let mut list = div()
            .id("theme-list")
            .flex()
            .flex_col()
            .h(px(300.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .border_1()
            .border_color(theme::border())
            .rounded(px(theme::radius::LG))
            .bg(theme::field_bg());
        for (i, name) in self.state.names().iter().enumerate() {
            let selected = i == self.state.selected();
            let (colours, own) = match themes.get(name) {
                Some(t) => (
                    Some((t.background, t.foreground, t.ansi)),
                    themes.origin(name) == Some(Origin::User),
                ),
                None => (None, false),
            };
            let mut row = div()
                .id(("theme", i))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .py(px(4.))
                .cursor_pointer()
                .text_size(px(theme::text::MD))
                .map(|d| {
                    if selected {
                        d.bg(theme::accent_soft())
                    } else {
                        d.hover(|s| s.bg(theme::hover()))
                    }
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    let action = this.state.select(i);
                    this.run(action, cx);
                    this.focus(window);
                }));
            if let Some((bg, fg, ansi)) = colours {
                let mut strip = div()
                    .flex()
                    .flex_none()
                    .gap(px(1.))
                    .p(px(2.))
                    .rounded(px(theme::radius::SM))
                    .bg(theme::rgba(bg));
                strip = strip.child(swatch(fg, 9.));
                for c in &ansi[1..7] {
                    strip = strip.child(swatch(*c, 9.));
                }
                row = row.child(strip);
            }
            row = row
                .child(div().flex_1().min_w(px(0.)).child(name.clone()))
                .when(own, |d| {
                    d.child(
                        div()
                            .text_size(px(theme::text::XS))
                            .text_color(theme::text_muted())
                            .child("yours"),
                    )
                });
            list = list.child(row);
        }
        list
    }

    fn render_buttons(&self, cx: &mut Context<Self>) -> gpui::Div {
        let own = matches!(self.selected_theme(), Some((_, Origin::User)));
        let mut row = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .child(
                button(
                    "theme-import",
                    "Import\u{2026}",
                    ButtonKind::Normal,
                    true,
                    cx.listener(|this, _: &ClickEvent, window, cx| this.prompt_import(window, cx)),
                )
                .tooltip(tooltip(
                    "Windows Terminal (.json), iTerm2 (.itermcolors), base16 (.yaml) or \
                     shellf (.toml). You can also drop files on the window.",
                )),
            )
            .child(button(
                "theme-export",
                "Export\u{2026}",
                ButtonKind::Normal,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.export_open = !this.export_open;
                    cx.notify();
                }),
            ))
            .child(button(
                "theme-duplicate",
                "Duplicate and edit",
                ButtonKind::Normal,
                true,
                cx.listener(|this, _: &ClickEvent, window, cx| this.open_editor(true, window, cx)),
            ));
        if own {
            row = row
                .child(button(
                    "theme-edit",
                    "Edit",
                    ButtonKind::Normal,
                    true,
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_editor(false, window, cx)
                    }),
                ))
                .child(button(
                    "theme-delete",
                    "Delete",
                    ButtonKind::Normal,
                    true,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.delete(cx)),
                ));
        }
        row
    }

    fn render_export_choices(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(div().text_size(px(theme::text::MD)).child("Save as:"));
        for (i, format) in ExportFormat::ALL.into_iter().enumerate() {
            row = row.child(button(
                ("export-format", i),
                format.label(),
                ButtonKind::Link,
                true,
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.export(format, window, cx)
                }),
            ));
        }
        row
    }
}

impl Render for ThemePicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = div()
            .id("theme-picker")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.import(paths.paths().to_vec(), cx);
            }))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.border_color(theme::border_focus()))
            .occlude()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(16.))
            .rounded(px(theme::radius::LG))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text())
            .shadow_lg();
        if let Some(editor) = self.editor.clone() {
            return card
                .w(px(720.))
                .child(
                    div()
                        .text_size(px(theme::text::LG))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Edit theme"),
                )
                .child(editor);
        }
        let own_theme = self.services.active_tab_has_own_theme();
        let warnings = self
            .selected_theme()
            .map(|(t, _)| shellf_themes::contrast::warnings(&t))
            .unwrap_or_default();
        let card = card
            .w(px(420.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(theme::text::LG))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Themes"),
                    )
                    .child(
                        div()
                            .text_size(px(theme::text::SM))
                            .text_color(theme::text_muted())
                            .child("\u{2191} \u{2193} preview \u{b7} Enter apply \u{b7} Esc back"),
                    ),
            )
            .when_some(own_theme, |d, own| {
                d.child(
                    div()
                        .text_size(px(theme::text::SM))
                        .text_color(theme::text_muted())
                        .child(format!(
                            "This tab uses its own theme (\u{201c}{own}\u{201d}, from the session \
                             or its folder). The picker sets the theme for all other tabs."
                        )),
                )
            })
            .child(self.render_list(cx))
            .when(!warnings.is_empty(), |d| {
                let mut lines = div()
                    .flex()
                    .flex_col()
                    .text_size(px(theme::text::SM))
                    .text_color(theme::warning());
                for w in warnings.iter().take(2) {
                    lines = lines.child(w.message.clone());
                }
                if warnings.len() > 2 {
                    lines = lines.child(
                        div()
                            .text_color(theme::text_muted())
                            .child(format!("and {} more", warnings.len() - 2)),
                    );
                }
                d.child(lines)
            })
            .child(self.render_buttons(cx))
            .when(self.export_open, |d| {
                d.child(self.render_export_choices(cx))
            })
            .when_some(self.status.clone(), |d, (ok, text)| {
                if ok {
                    d.child(
                        div()
                            .text_size(px(theme::text::MD))
                            .text_color(theme::success())
                            .child(text),
                    )
                } else {
                    d.child(error_text(text))
                }
            });
        card.child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(8.))
                .child(button(
                    "theme-cancel",
                    "Cancel",
                    ButtonKind::Normal,
                    true,
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        let action = this.state.cancel();
                        this.run(action, cx);
                    }),
                ))
                .child(button(
                    "theme-apply",
                    "Apply",
                    ButtonKind::Primary,
                    true,
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        let action = this.state.apply();
                        this.run(action, cx);
                    }),
                )),
        )
    }
}

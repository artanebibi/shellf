//! "Import sessions" (spec F10): pick a source (MobaXterm export, OpenSSH config, PuTTY),
//! read it on a background thread, preview the sessions, choose their country (one for
//! all, changes per row) and save them into a new folder through `Services::edit_vault`.
//!
//! Everything shown here is machine data: it lives only in this dialog, is wiped when it
//! closes and is never logged (counts only).

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, PathPromptOptions,
    SharedString, Subscription, Window, div, prelude::*,
};
use shellf_import::{Import, Paths};
use zeroize::Zeroize;

use super::place_picker::{PlaceChanged, PlaceKind, PlacePicker};
use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::theme::px;
use super::widgets::{ButtonKind, button, dialog_title, error_text, paragraph, truncated};
use crate::actions::CloseOverlay;
use crate::logic::import_plan::{self, RowChoice, Source};
use crate::services::Services;

/// The dialog closed (or the import was saved).
pub struct ImportClosed;

enum Step {
    Choose,
    Reading(Source),
    Preview {
        source: Source,
        import: Import,
        rows: Vec<RowChoice>,
    },
    Saving,
    Done(SharedString),
}

pub struct ImportView {
    services: Rc<Services>,
    focus: FocusHandle,
    step: Step,
    error: Option<SharedString>,
    /// "Country for all".
    all: Entity<PlacePicker>,
    /// The row whose own country is being changed, and its picker.
    row_picker: Option<(usize, Entity<PlacePicker>, Subscription)>,
    /// The user for sessions whose source names none.
    user: Entity<TextField>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ImportClosed> for ImportView {}

impl Focusable for ImportView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for ImportView {
    fn drop(&mut self) {
        self.wipe();
    }
}

/// The user's home folder (`%USERPROFILE%`), to find `.ssh\config` and expand `~`.
fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

/// Reads and parses a text source. Runs on a background thread. Errors are plain words
/// without the path or the OS text (both could name the user's machine).
fn read_text(source: Source, path: PathBuf) -> Result<Import, &'static str> {
    let mut bytes = std::fs::read(&path).map_err(|_| match source {
        Source::SshConfig => "There is no OpenSSH config file in your .ssh folder.",
        _ => "The file could not be read.",
    })?;

    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    bytes.zeroize();
    let home = home();
    let paths = Paths {
        home: home.as_deref(),
    };
    let import = {
        let body = text.trim_start_matches('\u{feff}');
        match source {
            Source::MobaXterm => shellf_import::mobaxterm::parse(body, paths),
            _ => shellf_import::ssh_config::parse(body, paths),
        }
    };
    text.zeroize();
    Ok(import)
}

/// Reads PuTTY's saved sessions from the registry. Runs on a background thread.
fn read_putty() -> Result<Import, &'static str> {
    use shellf_import::putty::{PuttySession, PuttyValue};
    use shellf_win::registry::RegValue;
    let keys = shellf_win::registry::putty_sessions()
        .map_err(|_| "PuTTY's saved sessions could not be read.")?;
    let sessions: Vec<PuttySession> = keys
        .iter()
        .map(|key| PuttySession {
            key_name: key.name.clone(),
            values: key
                .values
                .iter()
                .map(|(name, value)| {
                    let value = match value {
                        RegValue::Text(t) => PuttyValue::Text(t.clone()),
                        RegValue::Number(n) => PuttyValue::Number(*n),
                    };
                    (name.clone(), value)
                })
                .collect(),
        })
        .collect();
    let import = shellf_import::putty::parse(&sessions);
    for mut session in sessions {
        session.key_name.zeroize();
        for (name, value) in &mut session.values {
            name.zeroize();
            if let PuttyValue::Text(t) = value {
                t.zeroize();
            }
        }
    }
    Ok(import)
}

impl ImportView {
    pub fn new(services: Rc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let all =
            cx.new(|cx| PlacePicker::new(PlaceKind::Country, "Country for all", 1, window, cx));
        let user = cx.new(|cx| TextField::new(cx, "User, for example root", false, 2));
        let subscriptions = vec![
            cx.subscribe(&all, |this, all, _: &PlaceChanged, cx| {
                let country = all.read(cx).selected().map(|p| p.country);
                if let Step::Preview { rows, .. } = &mut this.step {
                    import_plan::set_country_for_all(rows, country);
                }
                cx.notify();
            }),
            // The Import button follows the user field.
            cx.subscribe(&user, |_, _, _: &TextFieldEvent, cx| cx.notify()),
        ];
        Self {
            services,
            focus: cx.focus_handle(),
            step: Step::Choose,
            error: None,
            all,
            row_picker: None,
            user,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    /// Drops the read sessions (machine data).
    fn wipe(&mut self) {
        if let Step::Preview { import, .. } = &mut self.step {
            for s in &mut import.sessions {
                s.session.zeroize();
            }
            for f in &mut import.folders {
                f.zeroize();
            }
            for s in &mut import.skipped {
                s.name.zeroize();
            }
        }
        self.step = Step::Choose;
        self.row_picker = None;
    }

    fn close(&mut self, _: &CloseOverlay, _: &mut Window, cx: &mut Context<Self>) {
        self.close_now(cx);
    }

    fn close_now(&mut self, cx: &mut Context<Self>) {
        self.wipe();
        self.user.update(cx, |f, cx| f.clear(cx));
        cx.emit(ImportClosed);
    }

    fn start(&mut self, source: Source, cx: &mut Context<Self>) {
        self.error = None;
        match source {
            Source::MobaXterm => {
                let picked = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Import".into()),
                });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(Some(mut paths))) = picked.await
                        && let Some(path) = paths.pop()
                    {
                        let _ = this.update(cx, |this, cx| this.read(source, Some(path), cx));
                    }
                })
                .detach();
            }
            Source::SshConfig => {
                let path = home().map(|h| h.join(".ssh").join("config"));
                self.read(source, path, cx);
            }
            Source::Putty => self.read(source, None, cx),
        }
    }

    fn read(&mut self, source: Source, path: Option<PathBuf>, cx: &mut Context<Self>) {
        self.step = Step::Reading(source);
        cx.notify();
        let task = cx.background_spawn(async move {
            match (source, path) {
                (Source::Putty, _) => read_putty(),
                (_, Some(path)) => read_text(source, path),
                (_, None) => Err("Your user folder could not be found."),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(import) => {
                        log::info!(
                            "import read: {} sessions, {} folders, {} skipped",
                            import.sessions.len(),
                            import.folders.len(),
                            import.skipped.len()
                        );
                        let mut rows = vec![RowChoice::default(); import.sessions.len()];
                        let all = this.all.read(cx).selected().map(|p| p.country);
                        import_plan::set_country_for_all(&mut rows, all);
                        this.step = Step::Preview {
                            source,
                            import,
                            rows,
                        };
                    }
                    Err(message) => {
                        this.step = Step::Choose;
                        this.error = Some(message.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn change_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.new(|cx| PlacePicker::new(PlaceKind::Country, "Country", 3, window, cx));
        let subscription = cx.subscribe(&picker, move |this, picker, _: &PlaceChanged, cx| {
            let country = picker.read(cx).selected().map(|p| p.country);
            if let Step::Preview { rows, .. } = &mut this.step
                && let Some(r) = rows.get_mut(row)
                && country.is_some()
            {
                *r = RowChoice { country, own: true };
                this.row_picker = None;
            }
            cx.notify();
        });
        self.row_picker = Some((row, picker, subscription));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let user = self.user.read(cx).text().to_string();
        let Step::Preview {
            source,
            import,
            rows,
        } = std::mem::replace(&mut self.step, Step::Saving)
        else {
            return;
        };
        let Some((folders, sessions)) =
            import_plan::build(import, &rows, &user, source.folder_name())
        else {
            self.step = Step::Choose;
            return;
        };
        let count = sessions.len();
        let edit = self.services.edit_vault(
            move |data| {
                data.folders.extend(folders);
                data.sessions.extend(sessions);
            },
            cx,
        );
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = edit.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        log::info!("import saved: {count} sessions");
                        this.step = Step::Done(
                            format!(
                                "{count} session{} imported into the folder \u{201c}{}\u{201d}.",
                                if count == 1 { "" } else { "s" },
                                source.folder_name()
                            )
                            .into(),
                        );
                    }
                    Err(message) => {
                        this.step = Step::Choose;
                        this.error = Some(message.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_choose(&self, cx: &mut Context<Self>) -> gpui::Div {
        let source = |id: &'static str, title: &'static str, about: &'static str, s: Source| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(theme::space::LG))
                .p(px(theme::space::LG))
                .rounded(px(theme::radius::MD))
                .border_1()
                .border_color(theme::border_subtle())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w(px(0.))
                        .gap(px(theme::space::XXS))
                        .child(div().text_size(px(theme::text::MD)).child(title))
                        .child(
                            div()
                                .text_size(px(theme::text::SM))
                                .text_color(theme::text_muted())
                                .child(about),
                        ),
                )
                .child(button(
                    id,
                    "Read\u{2026}",
                    ButtonKind::Normal,
                    true,
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.start(s, cx)),
                ))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(theme::space::MD))
            .child(paragraph(
                "Nothing is saved until you check the list and choose a country for the \
                 sessions.",
            ))
            .child(source(
                "import-moba",
                "MobaXterm",
                "A .mxtsessions file (MobaXterm: Settings \u{2192} Export sessions)",
                Source::MobaXterm,
            ))
            .child(source(
                "import-ssh",
                "OpenSSH config",
                "The hosts in .ssh\\config in your user folder",
                Source::SshConfig,
            ))
            .child(source(
                "import-putty",
                "PuTTY",
                "PuTTY's saved sessions on this Windows account",
                Source::Putty,
            ))
    }

    fn render_preview(
        &self,
        import: &Import,
        rows: &[RowChoice],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let user = self.user.read(cx).text().to_string();
        let blocker = import_plan::blocker(import, rows, &user);
        let needs_user = import_plan::needs_user(import);
        let mut list = div()
            .id("import-rows")
            .flex()
            .flex_col()
            .max_h(px(300.))
            .overflow_y_scroll()
            .border_1()
            .border_color(theme::border_subtle())
            .rounded(px(theme::radius::MD));
        for (i, (s, row)) in import.sessions.iter().zip(rows).enumerate() {
            let country = row
                .country
                .and_then(shellf_geo::country)
                .map_or_else(|| "No country yet".to_string(), |c| c.name.clone());
            let editing = self
                .row_picker
                .as_ref()
                .filter(|(r, _, _)| *r == i)
                .map(|(_, p, _)| p.clone());
            // Per-frame copies for drawing (machine data).
            let name = SharedString::from(s.session.name.clone());
            let host = SharedString::from(s.session.host.clone());
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .px(px(theme::space::MD))
                    .py(px(theme::space::XS))
                    .border_b_1()
                    .border_color(theme::border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(theme::space::MD))
                            .min_h(px(theme::height::ROW))
                            .text_size(px(theme::text::MD))
                            .child(truncated(name).flex_1())
                            .child(
                                truncated(host)
                                    .max_w(px(160.))
                                    .text_color(theme::text_muted()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(130.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_color(if row.country.is_some() {
                                        theme::text()
                                    } else {
                                        theme::warning()
                                    })
                                    .child(country),
                            )
                            .child(button(
                                ("import-row-country", i),
                                "Change",
                                ButtonKind::Link,
                                true,
                                cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.change_row(i, window, cx)
                                }),
                            )),
                    )
                    .when_some(editing, |d, picker| {
                        d.child(div().pb(px(theme::space::XS)).child(picker))
                    }),
            );
        }
        let skipped = import.skipped.len();
        div()
            .flex()
            .flex_col()
            .gap(px(theme::space::MD))
            .child(paragraph(format!(
                "{} session{} found{}. Choose their country (shown on the map; required), then \
                 save them into a new folder.",
                import.sessions.len(),
                if import.sessions.len() == 1 { "" } else { "s" },
                if skipped > 0 {
                    format!(" ({skipped} entries skipped: not SSH, no host or not readable)")
                } else {
                    String::new()
                }
            )))
            .child(self.all.clone())
            .child(list)
            .when(needs_user > 0, |d| {
                d.child(paragraph(format!(
                    "{needs_user} session{} name no user. They log in as:",
                    if needs_user == 1 { "" } else { "s" }
                )))
                .child(self.user.clone())
            })
            .when_some(blocker, |d, b| {
                d.child(
                    div()
                        .text_size(px(theme::text::SM))
                        .text_color(theme::text_muted())
                        .child(b),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(theme::space::MD))
                    .child(button(
                        "import-back",
                        "Back",
                        ButtonKind::Normal,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.wipe();
                            cx.notify();
                        }),
                    ))
                    .child(button(
                        "import-save",
                        "Import",
                        ButtonKind::Primary,
                        blocker.is_none(),
                        cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx)),
                    )),
            )
    }
}

impl Render for ImportView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.step {
            Step::Choose => self.render_choose(cx),
            Step::Reading(Source::Putty) => {
                div().child(paragraph("Reading PuTTY's saved sessions\u{2026}"))
            }
            Step::Reading(_) => div().child(paragraph("Reading the file\u{2026}")),
            Step::Saving => div().child(paragraph("Saving\u{2026}")),
            Step::Done(message) => div()
                .flex()
                .flex_col()
                .gap(px(theme::space::LG))
                .child(paragraph(message.clone()))
                .child(div().flex().justify_end().child(button(
                    "import-done",
                    "Done",
                    ButtonKind::Primary,
                    true,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.close_now(cx)),
                ))),
            Step::Preview { import, rows, .. } => self.render_preview(import, rows, cx),
        };
        div()
            .id("import-dialog")
            .key_context("Overlay")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .flex()
            .flex_col()
            .gap(px(theme::space::LG))
            .w(px(620.))
            .max_w(gpui::relative(0.94))
            .max_h(gpui::relative(0.92))
            .overflow_y_scroll()
            .p(px(theme::space::XL))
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
                    .child(dialog_title("Import sessions"))
                    .child(button(
                        "import-close",
                        "Close",
                        ButtonKind::Ghost,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.close_now(cx)),
                    )),
            )
            .when_some(self.error.clone(), |d, e| d.child(error_text(e)))
            .child(body)
    }
}

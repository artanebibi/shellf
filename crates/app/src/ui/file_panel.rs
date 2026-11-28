//! The file panel (spec F6), on the right of the terminal area: the SFTP listing of the
//! focused tab's current folder, its file operations and the transfer queue.
//!
//! Threading: every SFTP call and file transfer runs on the tokio runtime; this view only
//! starts them and draws results. Transfer progress is sampled four times a second while a
//! transfer runs, so a fast transfer never floods the UI thread.

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    ClickEvent, Context, Entity, FontWeight, IntoElement, ParentElement, PathPromptOptions, Render,
    SharedString, Styled, Subscription, Window, div, prelude::*, px, uniform_list,
};
use shellf_sftp::{
    CwdReport, Direction, EntryKind, Remote, SftpError, TransferState, human_size, mode, path,
};

use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{ButtonKind, button, error_text};
use crate::logic::tabs::TabState;
use crate::services::Services;
use crate::sessions::SessionId;

/// Width of the panel (spec "UI layout": about 180 px; a little wider for file names).
const WIDTH: f32 = 220.;

/// An inline edit at the bottom of the panel.
#[derive(Clone)]
enum Edit {
    NewFolder,
    Rename(String),
    Chmod(String),
}

pub struct FilePanel {
    services: Rc<Services>,
    field: Entity<TextField>,
    edit: Option<Edit>,
    edit_error: Option<SharedString>,
    confirm_delete: Option<String>,
    /// The progress sampler runs.
    polling: bool,
    /// Finished uploads already followed by a refresh.
    refreshed: HashSet<u64>,
    _subscriptions: Vec<Subscription>,
}

impl FilePanel {
    pub fn new(services: Rc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new(cx, "", false, 0));
        let subscriptions = vec![
            cx.observe(&services.sessions_changed, |_, _, cx| cx.notify()),
            cx.subscribe_in(&field, window, |this, _, event: &TextFieldEvent, _, cx| {
                if *event == TextFieldEvent::Submitted {
                    this.submit_edit(cx);
                }
            }),
        ];
        Self {
            services,
            field,
            edit: None,
            edit_error: None,
            confirm_delete: None,
            polling: false,
            refreshed: HashSet::new(),
            _subscriptions: subscriptions,
        }
    }

    /// Wipes what the panel shows (on lock the view goes away; this clears its field).
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| f.clear(cx));
        self.edit = None;
        self.confirm_delete = None;
    }

    fn active(&self) -> Option<SessionId> {
        self.services.sessions.borrow().active_id()
    }

    /// Runs `fut` on the tokio runtime and hands its result to `done` on the UI thread.
    fn run<T, F>(
        &self,
        fut: F,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: std::future::Future<Output = T> + Send + 'static,
    {
        let task = self.services.sessions.borrow().runtime().spawn(fut);
        cx.spawn(async move |this, cx| {
            let Ok(result) = task.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                done(this, result, cx);
                this.services.notify_sessions(cx);
            });
        })
        .detach();
    }

    /// Starts what the focused tab needs: opening SFTP, the first listing, following `cd`.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active() else {
            return;
        };
        enum Need {
            Open(shellf_ssh::SessionHandle, String),
            List(Remote, String),
            Follow(Remote, String),
        }
        let need = {
            let mut sessions = self.services.sessions.borrow_mut();
            let handle = sessions.handle_of(id);
            let Some(s) = sessions.get_mut(id) else {
                return;
            };
            let Some(target) = &s.target else {
                return;
            };
            let follow = target.files.follow_cwd;
            if target.files.panel == shellf_core::FilePanel::Off || s.state != TabState::Connected {
                return;
            }
            let files = &mut s.files;
            if files.error.is_some() || files.opening {
                return;
            }
            match (&files.remote, handle) {
                (None, Some(handle)) => {
                    files.opening = true;
                    Some(Need::Open(handle, s.label.clone()))
                }
                (None, None) => None,
                (Some(remote), _) => {
                    let reported = files.reported.take().filter(|_| follow);
                    let home = files.home.clone().unwrap_or_else(|| "/".to_owned());
                    let wanted = reported.and_then(|r| match r {
                        CwdReport::Path(p) => Some(p),
                        CwdReport::Title(t) => path::resolve_reported(&t, &home),
                    });
                    match (wanted, &files.dir) {
                        (Some(w), Some(dir)) if &w == dir => None,
                        (Some(w), _) => Some(Need::Follow(remote.clone(), w)),
                        (None, None) if !files.loading => Some(Need::List(remote.clone(), home)),
                        _ => None,
                    }
                }
            }
        };
        match need {
            Some(Need::Open(handle, label)) => self.open(id, handle, label, cx),
            Some(Need::List(remote, dir)) | Some(Need::Follow(remote, dir)) => {
                self.list(id, remote, dir, cx)
            }
            None => {}
        }
    }

    fn open(
        &mut self,
        id: SessionId,
        handle: shellf_ssh::SessionHandle,
        label: String,
        cx: &mut Context<Self>,
    ) {
        self.run(
            async move {
                let remote = Remote::open(&handle, &label).await?;
                let home = remote.home().await?;
                Ok::<_, SftpError>((remote, home))
            },
            cx,
            move |this, result, cx| {
                let mut sessions = this.services.sessions.borrow_mut();
                let Some(s) = sessions.get_mut(id) else {
                    return;
                };
                s.files.opening = false;
                match result {
                    Ok((remote, home)) => {
                        s.files.remote = Some(remote);
                        s.files.home = Some(home);
                    }
                    Err(e) => s.files.error = Some(e.0),
                }
                drop(sessions);
                cx.notify();
            },
        );
    }

    fn list(&mut self, id: SessionId, remote: Remote, dir: String, cx: &mut Context<Self>) {
        let request = {
            let mut sessions = self.services.sessions.borrow_mut();
            let Some(s) = sessions.get_mut(id) else {
                return;
            };
            s.files.loading = true;
            s.files.request += 1;
            s.files.request
        };
        self.run(
            async move {
                let entries = remote.list(&dir).await;
                (dir, entries)
            },
            cx,
            move |this, (dir, entries), cx| {
                let mut sessions = this.services.sessions.borrow_mut();
                let Some(s) = sessions.get_mut(id) else {
                    return;
                };
                if s.files.request != request {
                    return;
                }
                s.files.loading = false;
                match entries {
                    Ok(entries) => {
                        if s.files.dir.as_deref() != Some(dir.as_str()) {
                            s.files.selected = None;
                        }
                        s.files.dir = Some(dir);
                        s.files.entries = entries;
                        s.files.note = None;
                    }
                    // The first folder cannot be read: stop (no retry loop) until reconnect.
                    Err(e) if s.files.dir.is_none() => s.files.error = Some(e.0),
                    Err(e) => s.files.note = Some(e.0),
                }
                drop(sessions);
                cx.notify();
            },
        );
    }

    /// The focused tab's SFTP session and folder.
    fn here(&self) -> Option<(SessionId, Remote, String)> {
        let id = self.active()?;
        let sessions = self.services.sessions.borrow();
        let files = &sessions.get(id)?.files;
        Some((id, files.remote.clone()?, files.dir.clone()?))
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some((id, remote, dir)) = self.here() {
            self.list(id, remote, dir, cx);
        }
    }

    fn go(&mut self, dir: String, cx: &mut Context<Self>) {
        if let Some((id, remote, _)) = self.here() {
            self.list(id, remote, dir, cx);
        }
    }

    /// Runs one file operation, then shows `note` (or the error) and refreshes.
    fn operate<F>(&mut self, op: F, note: &'static str, cx: &mut Context<Self>)
    where
        F: std::future::Future<Output = Result<(), SftpError>> + Send + 'static,
    {
        let Some((id, _, _)) = self.here() else {
            return;
        };
        self.run(op, cx, move |this, result, cx| {
            if let Some(s) = this.services.sessions.borrow_mut().get_mut(id) {
                s.files.note = Some(match result {
                    Ok(()) => note.to_owned(),
                    Err(e) => e.0,
                });
            }
            this.refresh(cx);
        });
    }

    fn open_entry(&mut self, name: String, kind: EntryKind, cx: &mut Context<Self>) {
        let Some((id, remote, dir)) = self.here() else {
            return;
        };
        let full = path::join(&dir, &name);
        match kind {
            EntryKind::Dir => self.list(id, remote, full, cx),
            EntryKind::Link => {
                let probe = remote.clone();
                let target = full.clone();
                self.run(
                    async move { probe.is_dir(&target).await },
                    cx,
                    move |this, is_dir, cx| match is_dir {
                        Ok(true) => this.list(id, remote, full, cx),
                        Ok(false) => this.download(name, cx),
                        Err(e) => {
                            if let Some(s) = this.services.sessions.borrow_mut().get_mut(id) {
                                s.files.note = Some(e.0);
                            }
                            cx.notify();
                        }
                    },
                );
            }
            _ => self.download(name, cx),
        }
    }

    /// TODO(P-090): "open in a local editor, upload on save".
    /// Asks where to save, then queues the download (downloads go only where the user
    /// chooses).
    fn download(&mut self, name: String, cx: &mut Context<Self>) {
        let Some((_, remote, dir)) = self.here() else {
            return;
        };
        let remote_path = path::join(&dir, &name);
        let suggested = path::local_name(&name);
        let services = self.services.clone();
        cx.spawn(async move |this, cx| {
            let folder = cx
                .background_spawn(async {
                    shellf_win::folders::downloads().unwrap_or_else(|_| PathBuf::from("."))
                })
                .await;
            let Ok(prompt) = cx.update(|cx| cx.prompt_for_new_path(&folder, Some(&suggested)))
            else {
                return;
            };
            let Ok(Ok(Some(local))) = prompt.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                services.transfers.download(&remote, &remote_path, local);
                this.start_polling(cx);
            });
        })
        .detach();
    }

    /// Uploads local files into the folder shown (button, or files dropped from Explorer).
    pub fn upload(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some((id, remote, dir)) = self.here() else {
            if let Some(id) = self.active()
                && let Some(s) = self.services.sessions.borrow_mut().get_mut(id)
            {
                s.files.note = Some("Wait until the file panel shows a folder.".to_owned());
            }
            cx.notify();
            return;
        };
        for local in paths {
            self.services.transfers.upload(&remote, local, &dir);
        }
        if let Some(s) = self.services.sessions.borrow_mut().get_mut(id) {
            s.files.note = None;
        }
        self.start_polling(cx);
    }

    fn pick_upload(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Upload".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.upload(paths, cx));
        })
        .detach();
    }

    /// Samples transfer progress four times a second while something runs; refreshes the
    /// listing when an upload into the folder shown finishes.
    fn start_polling(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.polling {
            return;
        }
        self.polling = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let keep = this.update(cx, |this, cx| {
                    let snapshot = this.services.transfers.snapshot();
                    let dir = this.here().map(|(_, _, dir)| dir);
                    let mut refresh = false;
                    for t in &snapshot {
                        if t.direction == Direction::Upload
                            && t.state.is_finished()
                            && this.refreshed.insert(t.id)
                            && dir.as_deref() == Some(t.remote_dir.as_str())
                        {
                            refresh = true;
                        }
                    }
                    if refresh {
                        this.refresh(cx);
                    }
                    cx.notify();
                    let busy = snapshot.iter().any(|t| !t.state.is_finished());
                    if !busy {
                        this.polling = false;
                    }
                    busy
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn begin_edit(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        let text = match &edit {
            Edit::NewFolder => String::new(),
            Edit::Rename(name) => name.clone(),
            Edit::Chmod(name) => {
                let sessions = self.services.sessions.borrow();
                self.active()
                    .and_then(|id| sessions.get(id))
                    .and_then(|s| s.files.entries.iter().find(|e| &e.name == name))
                    .and_then(|e| e.mode)
                    .map(mode::octal)
                    .unwrap_or_default()
            }
        };
        self.field.update(cx, |f, cx| f.set_text(&text, cx));
        self.field.read(cx).focus(window);
        self.edit = Some(edit);
        self.edit_error = None;
        self.confirm_delete = None;
        cx.notify();
    }

    fn submit_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.clone() else {
            return;
        };
        let Some((_, remote, dir)) = self.here() else {
            return;
        };
        let text = self.field.read(cx).text().to_owned();
        match edit {
            Edit::NewFolder | Edit::Rename(_) => {
                let name = match path::check_name(&text) {
                    Ok(name) => name.to_owned(),
                    Err(e) => {
                        self.edit_error = Some(e.into());
                        cx.notify();
                        return;
                    }
                };
                let to = path::join(&dir, &name);
                match edit {
                    Edit::Rename(old) => {
                        let from = path::join(&dir, &old);
                        self.operate(
                            async move { remote.rename(&from, &to).await },
                            "Renamed.",
                            cx,
                        );
                    }
                    _ => self.operate(
                        async move { remote.mkdir(&to).await },
                        "Folder created.",
                        cx,
                    ),
                }
            }
            Edit::Chmod(name) => {
                let Some(bits) = mode::parse_octal(&text) else {
                    self.edit_error =
                        Some("Type the permissions as octal, for example 644 or 755.".into());
                    cx.notify();
                    return;
                };
                let full = path::join(&dir, &name);
                self.operate(
                    async move { remote.chmod(&full, bits).await },
                    "Permissions changed.",
                    cx,
                );
            }
        }
        self.edit = None;
        self.field.update(cx, |f, cx| f.clear(cx));
        cx.notify();
    }

    fn delete(&mut self, name: String, cx: &mut Context<Self>) {
        let Some((id, remote, dir)) = self.here() else {
            return;
        };
        let kind = {
            let sessions = self.services.sessions.borrow();
            sessions
                .get(id)
                .and_then(|s| s.files.entries.iter().find(|e| e.name == name))
                .map(|e| e.kind)
        };
        let Some(kind) = kind else {
            return;
        };
        let full = path::join(&dir, &name);
        self.confirm_delete = None;
        self.operate(
            async move { remote.remove(&full, kind).await },
            "Deleted.",
            cx,
        );
    }

    fn select(&mut self, name: String, kind: EntryKind, double: bool, cx: &mut Context<Self>) {
        if let Some(id) = self.active()
            && let Some(s) = self.services.sessions.borrow_mut().get_mut(id)
        {
            s.files.selected = Some(name.clone());
        }
        self.confirm_delete = None;
        if double {
            self.open_entry(name, kind, cx);
        }
        cx.notify();
    }

    fn render_rows(
        &self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let sessions = self.services.sessions.borrow();
        let Some(files) = self
            .active()
            .and_then(|id| sessions.get(id))
            .map(|s| &s.files)
        else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for i in range {
            let Some(entry) = files.entries.get(i) else {
                break;
            };
            let selected = files.selected.as_deref() == Some(entry.name.as_str());
            let (name, kind) = (entry.name.clone(), entry.kind);
            let label = match kind {
                EntryKind::Dir => format!("{}/", entry.name),
                EntryKind::Link => format!("{}@", entry.name),
                _ => entry.name.clone(),
            };
            let size = match kind {
                EntryKind::File => human_size(entry.size),
                _ => String::new(),
            };
            rows.push(
                div()
                    .id(("file-row", i))
                    .flex()
                    .justify_between()
                    .gap(px(6.))
                    .h(px(22.))
                    .px(px(6.))
                    .items_center()
                    .rounded(px(3.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(theme::selection()))
                    .hover(|s| s.bg(theme::button_hover()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .when(kind == EntryKind::Dir, |d| {
                                d.font_weight(FontWeight::SEMIBOLD)
                            })
                            .child(SharedString::from(label)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::text_muted())
                            .child(SharedString::from(size)),
                    )
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        this.select(name.clone(), kind, e.click_count() >= 2, cx);
                    }))
                    .into_any_element(),
            );
        }
        rows
    }

    fn render_transfers(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let transfers = self.services.transfers.snapshot();
        if transfers.is_empty() {
            return None;
        }
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .pt(px(6.))
            .border_t_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Transfers")
                    .child(button(
                        "transfers-clear",
                        "Clear finished",
                        ButtonKind::Link,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.services.transfers.clear_finished();
                            cx.notify();
                        }),
                    )),
            );
        for t in transfers.iter().rev().take(8) {
            let arrow = match t.direction {
                Direction::Upload => "\u{2191}",
                Direction::Download => "\u{2193}",
            };
            let status = match &t.state {
                TransferState::Queued => "waiting".to_owned(),
                TransferState::Running => {
                    let percent = (t.done * 100).checked_div(t.total).unwrap_or(0);
                    format!("{percent}% \u{b7} {}/s", human_size(t.bytes_per_sec))
                }
                TransferState::Done => format!("done \u{b7} {}", human_size(t.total)),
                TransferState::Cancelled => "cancelled".to_owned(),
                TransferState::Failed(e) => e.clone(),
            };
            let id = t.id;
            let running = !t.state.is_finished();
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .text_size(px(11.))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(SharedString::from(format!("{arrow} {}", t.name))),
                            )
                            .when(running, |d| {
                                d.child(button(
                                    ("transfer-cancel", id as usize),
                                    "Cancel",
                                    ButtonKind::Link,
                                    true,
                                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.services.transfers.cancel(id);
                                        cx.notify();
                                    }),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .text_color(if matches!(t.state, TransferState::Failed(_)) {
                                theme::error()
                            } else {
                                theme::text_muted()
                            })
                            .child(SharedString::from(status)),
                    ),
            );
        }
        Some(col)
    }
}

impl Render for FilePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(cx);
        let panel = div()
            .id("file-panel")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(WIDTH))
            .h_full()
            .gap(px(6.))
            .p(px(8.))
            .bg(theme::panel())
            .border_l_1()
            .border_color(theme::border())
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Files"),
            );
        let message = |text: &str| {
            div()
                .text_size(px(12.))
                .text_color(theme::text_muted())
                .child(SharedString::from(text.to_owned()))
        };
        let (state, dir, count, selected, note, error, loading) = {
            let sessions = self.services.sessions.borrow();
            let Some(s) = self.active().and_then(|id| sessions.get(id)) else {
                return panel
                    .child(message("Open a session to browse its files."))
                    .children(self.render_transfers(cx));
            };
            let off = s
                .target
                .as_ref()
                .is_none_or(|t| t.files.panel == shellf_core::FilePanel::Off);
            if off {
                return panel
                    .child(message(
                        "The file panel is off for this session (session form, Files).",
                    ))
                    .children(self.render_transfers(cx));
            }
            (
                s.state.clone(),
                s.files.dir.clone(),
                s.files.entries.len(),
                s.files.selected_entry().map(|e| (e.name.clone(), e.kind)),
                s.files.note.clone(),
                s.files.error.clone(),
                s.files.loading || s.files.opening,
            )
        };
        if let Some(error) = error {
            return panel
                .child(error_text(error))
                .children(self.render_transfers(cx));
        }
        let Some(dir) = dir else {
            let text = if state == TabState::Connected || loading {
                "Opening the file list\u{2026}"
            } else {
                "The file list opens once the session is connected."
            };
            return panel
                .child(message(text))
                .children(self.render_transfers(cx));
        };
        let tool = |id: &'static str, label: &'static str| {
            button(id, label, ButtonKind::Normal, true, |_, _, _| {})
                .px(px(6.))
                .text_size(px(11.))
        };
        let up = path::parent(&dir);
        let mut body = panel
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::text_muted())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(SharedString::from(dir.clone())),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .child(tool("files-up", "Up").on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.go(up.clone(), cx)),
                    ))
                    .child(
                        tool("files-refresh", "Refresh")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx))),
                    )
                    .child(tool("files-mkdir", "New folder").on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            this.begin_edit(Edit::NewFolder, window, cx)
                        },
                    )))
                    .child(
                        tool("files-upload", "Upload").on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.pick_upload(cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .child(if count == 0 {
                        message(if loading {
                            "Loading\u{2026}"
                        } else {
                            "Empty folder."
                        })
                        .into_any_element()
                    } else {
                        uniform_list(
                            "file-list",
                            count,
                            cx.processor(|this, range, _window, cx| this.render_rows(range, cx)),
                        )
                        .flex_1()
                        .into_any_element()
                    }),
            );
        if let Some((name, kind)) = selected {
            let (n1, n2, n3, n4) = (name.clone(), name.clone(), name.clone(), name.clone());
            body = body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .when(kind != EntryKind::Dir, |d| {
                        d.child(tool("files-download", "Download").on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| this.download(n1.clone(), cx),
                        )))
                    })
                    .child(tool("files-rename", "Rename").on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.begin_edit(Edit::Rename(n2.clone()), window, cx)
                        },
                    )))
                    .child(tool("files-chmod", "Permissions").on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.begin_edit(Edit::Chmod(n3.clone()), window, cx)
                        },
                    )))
                    .child(tool("files-delete", "Delete").on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.confirm_delete = Some(n4.clone());
                            this.edit = None;
                            cx.notify();
                        },
                    ))),
            );
        }
        if let Some(name) = self.confirm_delete.clone() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .child(SharedString::from(format!(
                        "Delete \u{201c}{name}\u{201d}? This cannot be undone. Folders must be empty."
                    )))
                    .child(
                        div()
                            .flex()
                            .gap(px(4.))
                            .child(
                                button("files-delete-yes", "Delete", ButtonKind::Primary, true, {
                                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.delete(name.clone(), cx)
                                    })
                                }),
                            )
                            .child(button(
                                "files-delete-no",
                                "Cancel",
                                ButtonKind::Normal,
                                true,
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.confirm_delete = None;
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }
        if let Some(edit) = &self.edit {
            let label = match edit {
                Edit::NewFolder => "New folder name",
                Edit::Rename(_) => "New name",
                Edit::Chmod(_) => "Permissions (octal, e.g. 644)",
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .child(label)
                    .child(self.field.clone())
                    .when_some(self.edit_error.clone(), |d, e| d.child(error_text(e)))
                    .child(
                        div()
                            .flex()
                            .gap(px(4.))
                            .child(button(
                                "files-edit-ok",
                                "OK",
                                ButtonKind::Primary,
                                true,
                                cx.listener(|this, _: &ClickEvent, _, cx| this.submit_edit(cx)),
                            ))
                            .child(button(
                                "files-edit-cancel",
                                "Cancel",
                                ButtonKind::Normal,
                                true,
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.edit = None;
                                    this.field.update(cx, |f, cx| f.clear(cx));
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }
        body.when_some(note, |d, note| d.child(message(&note)))
            .child(message("Drop files here to upload."))
            .children(self.render_transfers(cx))
    }
}

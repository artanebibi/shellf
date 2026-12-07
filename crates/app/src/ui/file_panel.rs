//! The SSH browser (spec F6, decision 140), in the left panel: the SFTP listing of the
//! focused tab's current folder, its file operations, the transfer queue and the remote
//! monitoring switch.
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
    Rgba, SharedString, Styled, Subscription, Window, div, prelude::*, uniform_list,
};

use super::theme::px;
use shellf_sftp::{
    CwdReport, Direction, EntryKind, Remote, SftpError, TransferState, human_size, mode, path,
};

use super::icon::{Icon, icon};
use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::theme::{Hue, hue};
use super::widgets::{ButtonKind, button, error_text, tooltip};
use crate::logic::file_kinds::{self, Kind, Recent};
use crate::logic::tabs::TabState;
use crate::services::Services;
use crate::sessions::SessionId;

/// An inline edit at the bottom of the panel.
#[derive(Clone)]
enum Edit {
    NewFolder,
    NewFile,
    Rename(String),
    Chmod(String),
}

pub struct FilePanel {
    services: Rc<Services>,
    field: Entity<TextField>,
    /// The folder path field at the top; Enter goes there.
    path_field: Entity<TextField>,
    /// The folder the path field and recent list last saw.
    shown_dir: Option<String>,
    /// Recently shown folders (memory only, gone with the view on lock).
    recent: Recent,
    recent_open: bool,
    /// Names sorted Z to A.
    descending: bool,
    edit: Option<Edit>,
    edit_error: Option<SharedString>,
    confirm_delete: Option<String>,
    /// The progress sampler runs.
    polling: bool,
    /// Finished uploads already followed by a refresh.
    refreshed: HashSet<u64>,
    /// When the panel was last drawn: the poll only runs while it is on screen.
    last_render: std::cell::Cell<std::time::Instant>,
    _poll: gpui::Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// While the panel is on screen, its folder is read again this often, so files made or
/// deleted on the server (from the terminal or elsewhere) show up (decision 196).
const POLL_EVERY: Duration = Duration::from_secs(4);

/// What dragging a file or folder in the panel carries: dropped on a folder row (or `..`),
/// it moves there.
#[derive(Clone)]
struct DraggedEntry {
    session: SessionId,
    dir: String,
    name: String,
}

impl Render for DraggedEntry {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(theme::space::MD))
            .py(px(2.))
            .rounded(px(theme::radius::MD))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::accent())
            .text_size(px(theme::text::SM))
            .child(SharedString::from(self.name.clone()))
    }
}

impl FilePanel {
    pub fn new(services: Rc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new(cx, "", false, 0));
        let path_field = cx.new(|cx| TextField::new(cx, "", false, 0));
        let subscriptions = vec![
            cx.subscribe_in(
                &path_field,
                window,
                |this, field, event: &TextFieldEvent, _, cx| {
                    if *event == TextFieldEvent::Submitted {
                        let dir = field.read(cx).text().trim().to_owned();
                        if dir.starts_with('/') {
                            this.recent_open = false;
                            this.go(dir, cx);
                        }
                    }
                },
            ),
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
            path_field,
            shown_dir: None,
            recent: Recent::default(),
            recent_open: false,
            descending: false,
            edit: None,
            edit_error: None,
            confirm_delete: None,
            polling: false,
            refreshed: HashSet::new(),
            last_render: std::cell::Cell::new(std::time::Instant::now()),
            _poll: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(POLL_EVERY).await;
                    let alive = this.update(cx, |this, cx| {
                        if this.last_render.get().elapsed() < POLL_EVERY
                            && let Some(id) = this.active()
                            && let Some(s) = this.services.sessions.borrow_mut().get_mut(id)
                            && s.files.dir.is_some()
                        {
                            s.files.stale = true;
                            cx.notify();
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            }),
            _subscriptions: subscriptions,
        }
    }

    /// Wipes what the panel shows (on lock the view goes away; this clears its field).
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| f.clear(cx));
        self.path_field.update(cx, |f, cx| f.clear(cx));
        self.shown_dir = None;
        self.recent = Recent::default();
        self.edit = None;
        self.confirm_delete = None;
    }

    fn active(&self) -> Option<SessionId> {
        self.services.browser_session()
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
            Relist(Remote, String),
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
                        (Some(w), Some(dir)) if &w != dir => Some(Need::Follow(remote.clone(), w)),
                        (Some(w), None) => Some(Need::Follow(remote.clone(), w)),
                        (None, None) if !files.loading => Some(Need::List(remote.clone(), home)),
                        (_, Some(dir)) if files.stale && !files.loading => {
                            files.stale = false;
                            Some(Need::Relist(remote.clone(), dir.clone()))
                        }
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
            Some(Need::Relist(remote, dir)) => self.relist(id, remote, dir, cx),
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

    /// Reads the shown folder again without a loading state: the listing only changes (and
    /// the selection stays) when the server's folder changed.
    fn relist(&mut self, id: SessionId, remote: Remote, dir: String, cx: &mut Context<Self>) {
        let request = {
            let mut sessions = self.services.sessions.borrow_mut();
            let Some(s) = sessions.get_mut(id) else {
                return;
            };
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
                if s.files.request != request || s.files.dir.as_deref() != Some(dir.as_str()) {
                    return;
                }
                let Ok(entries) = entries else {
                    return;
                };
                if entries != s.files.entries {
                    if let Some(sel) = &s.files.selected
                        && !entries.iter().any(|e| &e.name == sel)
                    {
                        s.files.selected = None;
                    }
                    s.files.entries = entries;
                    drop(sessions);
                    cx.notify();
                }
            },
        );
    }

    /// Drag and drop in the panel: moves `entry` into folder `to` (decision 196).
    fn move_into(&mut self, entry: &DraggedEntry, to: String, cx: &mut Context<Self>) {
        let Some((id, remote, _)) = self.here() else {
            return;
        };
        if id != entry.session {
            return;
        }
        let from = path::join(&entry.dir, &entry.name);
        // Not onto itself, not into its own subfolder, not where it already is.
        if to == entry.dir || to == from || to.starts_with(&format!("{from}/")) {
            return;
        }
        let dest = path::join(&to, &entry.name);
        let name = entry.name.clone();
        self.run(
            async move { remote.rename(&from, &dest).await },
            cx,
            move |this, result, cx| {
                if let Some(s) = this.services.sessions.borrow_mut().get_mut(id) {
                    s.files.note = Some(match result {
                        Ok(()) => format!("Moved {name} to {to}."),
                        Err(e) => e.0,
                    });
                    s.files.stale = true;
                }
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
                        Ok(false) => this.services.open_in_editor(id, &full, cx),
                        Err(e) => {
                            if let Some(s) = this.services.sessions.borrow_mut().get_mut(id) {
                                s.files.note = Some(e.0);
                            }
                            cx.notify();
                        }
                    },
                );
            }
            // Decision 196: a file opens in vim on the server, in a window of its own.
            _ => {
                let _ = name;
                self.services.open_in_editor(id, &full, cx)
            }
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
            Edit::NewFolder | Edit::NewFile => String::new(),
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
            Edit::NewFolder | Edit::NewFile | Edit::Rename(_) => {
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
                    Edit::NewFile => self.operate(
                        async move { remote.create_file(&to).await },
                        "File created.",
                        cx,
                    ),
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
        let Some(dir) = files.dir.as_deref() else {
            return Vec::new();
        };
        let has_parent = dir != "/";
        let session_id = self.active();
        let offset = usize::from(has_parent);
        let count = files.entries.len();
        let dirs = files
            .entries
            .iter()
            .take_while(|e| e.kind == EntryKind::Dir)
            .count();
        let row = |id: usize| {
            div()
                .id(("file-row", id))
                .flex()
                .gap(px(6.))
                .h(px(22.))
                .px(px(6.))
                .items_center()
                .rounded(px(theme::radius::SM))
                .text_size(px(theme::text::SM))
                .cursor_pointer()
                .hover(|s| s.bg(theme::hover()))
        };
        let mut rows = Vec::new();
        for i in range {
            if has_parent && i == 0 {
                let up = path::parent(dir);
                let drop_to = up.clone();
                rows.push(
                    row(0)
                        .drag_over::<DraggedEntry>(|s, _, _, _| s.bg(theme::accent_soft()))
                        .on_drop(cx.listener(move |this, d: &DraggedEntry, _, cx| {
                            this.move_into(d, drop_to.clone(), cx)
                        }))
                        .child(icon(Icon::FolderUp, px(15.), hue(Hue::Green)))
                        .child("..")
                        .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                            if e.click_count() >= 2 {
                                this.go(up.clone(), cx);
                            }
                        }))
                        .into_any_element(),
                );
                continue;
            }
            let index = file_kinds::display_index(i - offset, dirs, count, self.descending);
            let Some(entry) = files.entries.get(index) else {
                break;
            };
            let selected = files.selected.as_deref() == Some(entry.name.as_str());
            let (name, kind) = (entry.name.clone(), entry.kind);
            let size = match kind {
                EntryKind::File => human_size(entry.size),
                _ => String::new(),
            };
            let class =
                file_kinds::classify(&entry.name, kind == EntryKind::Dir, kind == EntryKind::Link);
            let (which, color) = match class {
                Kind::Folder => (Icon::FolderFilled, hue(Hue::Yellow)),
                Kind::HiddenFolder => (Icon::FolderFilled, dim(hue(Hue::Yellow))),
                Kind::Link => (Icon::FileLink, hue(Hue::Cyan)),
                Kind::Archive => (Icon::FileArchive, hue(Hue::Magenta)),
                Kind::Image => (Icon::FileImage, hue(Hue::Green)),
                Kind::Code => (Icon::FileCode, hue(Hue::Blue)),
                Kind::Text => (Icon::FileText, theme::text()),
                Kind::Plain => (Icon::File, theme::text_muted()),
            };
            let drag = session_id.map(|session| DraggedEntry {
                session,
                dir: dir.to_owned(),
                name: entry.name.clone(),
            });
            let drop_to = (kind == EntryKind::Dir).then(|| path::join(dir, &entry.name));
            rows.push(
                row(i)
                    .when(selected, |d| d.bg(theme::accent_soft()))
                    .when_some(drag, |d, drag| {
                        d.on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    })
                    .when_some(drop_to, |d, to| {
                        d.drag_over::<DraggedEntry>(|s, _, _, _| s.bg(theme::accent_soft()))
                            .on_drop(cx.listener(move |this, dragged: &DraggedEntry, _, cx| {
                                this.move_into(dragged, to.clone(), cx)
                            }))
                    })
                    .child(icon(which, px(15.), color))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .when(class == Kind::HiddenFolder, |d| {
                                d.text_color(theme::text_muted())
                            })
                            .child(SharedString::from(entry.name.clone())),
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
                    .text_size(px(theme::text::SM))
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
                    .text_size(px(theme::text::XS))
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

/// A colour at reduced strength (hidden folders).
fn dim(c: Rgba) -> Rgba {
    Rgba { a: c.a * 0.55, ..c }
}

/// A small coloured toolbar button with a tooltip; greyed out and inert when not `enabled`.
fn tool(
    id: &'static str,
    which: Icon,
    color: Rgba,
    tip: &'static str,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(theme::radius::MD))
        .child(icon(
            which,
            px(16.),
            if enabled {
                color
            } else {
                theme::text_disabled()
            },
        ))
        .tooltip(tooltip(tip))
        .when(enabled, |d| {
            d.cursor_pointer().hover(|s| s.bg(theme::hover()))
        })
}

impl FilePanel {
    /// Keeps the path field and the recent folders in step with the folder shown.
    fn sync_path(&mut self, dir: Option<&str>, cx: &mut Context<Self>) {
        if self.shown_dir.as_deref() == dir {
            return;
        }
        self.shown_dir = dir.map(str::to_owned);
        let text = dir.unwrap_or_default().to_owned();
        if let Some(dir) = dir {
            self.recent.visit(dir);
        }
        self.path_field.update(cx, |f, cx| f.set_text(&text, cx));
    }

    fn toggle_monitoring(&mut self, cx: &mut Context<Self>) {
        {
            let mut settings = self.services.settings.borrow_mut();
            settings.remote_monitoring = !settings.remote_monitoring;
        }
        self.services.save_settings(cx).detach();
        self.services.notify_sessions(cx);
    }

    fn render_monitoring_toggle(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let on = self.services.settings.borrow().remote_monitoring;
        div()
            .id("browser-monitoring")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .h(px(30.))
            .rounded(px(theme::radius::MD))
            .cursor_pointer()
            .text_size(px(theme::text::MD))
            .border_1()
            .border_color(if on { theme::accent() } else { theme::border() })
            .text_color(if on {
                theme::text()
            } else {
                theme::text_muted()
            })
            .hover(|s| s.bg(theme::hover()))
            .child(icon(
                Icon::Monitor,
                px(16.),
                if on {
                    hue(Hue::Green)
                } else {
                    theme::text_muted()
                },
            ))
            .child("Remote monitoring")
            .tooltip(tooltip(if on {
                "On: CPU, memory, network and disks under each terminal. Click to switch off."
            } else {
                "Off. Click to show CPU, memory, network and disks under each terminal."
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_monitoring(cx)))
    }

    fn render_recent(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if !self.recent_open {
            return None;
        }
        let mut list = div()
            .flex()
            .flex_col()
            .p(px(4.))
            .rounded(px(theme::radius::MD))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_size(px(theme::text::SM))
            .child(
                div()
                    .px(px(4.))
                    .pb(px(2.))
                    .text_color(theme::text_muted())
                    .child("Recent folders"),
            );
        for (i, dir) in self.recent.list().iter().enumerate() {
            let target = dir.clone();
            list = list.child(
                div()
                    .id(("recent-dir", i))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(4.))
                    .h(px(22.))
                    .rounded(px(theme::radius::SM))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::hover()))
                    .child(icon(Icon::History, px(13.), theme::text_muted()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(SharedString::from(dir.clone())),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.recent_open = false;
                        this.go(target.clone(), cx);
                    })),
            );
        }
        Some(list)
    }
}

impl Render for FilePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.last_render.set(std::time::Instant::now());
        self.sync(cx);
        let message = |text: &str| {
            div()
                .px(px(4.))
                .text_size(px(theme::text::SM))
                .text_color(theme::text_muted())
                .child(SharedString::from(text.to_owned()))
        };
        // What to show, read in one borrow.
        let (dir, count, selected, note, problem) = {
            let sessions = self.services.sessions.borrow();
            match self.active().and_then(|id| sessions.get(id)) {
                None => (
                    None,
                    0,
                    None,
                    None,
                    Some("Open a session to browse its files."),
                ),
                Some(s) => {
                    let off = s
                        .target
                        .as_ref()
                        .is_none_or(|t| t.files.panel == shellf_core::FilePanel::Off);
                    let loading = s.files.loading || s.files.opening;
                    let problem = if off {
                        Some("The SSH browser is off for this session (session form, Files).")
                    } else if s.files.dir.is_none() && s.files.error.is_none() {
                        Some(if s.state == TabState::Connected || loading {
                            "Opening the file list\u{2026}"
                        } else {
                            "The file list opens once the session is connected."
                        })
                    } else {
                        None
                    };
                    let note = s
                        .files
                        .error
                        .clone()
                        .map(|e| (e, true))
                        .or_else(|| s.files.note.clone().map(|n| (n, false)));
                    let dir = if off { None } else { s.files.dir.clone() };
                    let count = s.files.entries.len();
                    let empty = if count == 0 && loading {
                        Some("Loading\u{2026}")
                    } else {
                        None
                    };
                    (
                        dir,
                        count,
                        s.files.selected_entry().map(|e| (e.name.clone(), e.kind)),
                        note,
                        problem.or(empty),
                    )
                }
            }
        };
        self.sync_path(dir.as_deref(), cx);
        let ready = dir.is_some();
        let has_parent = dir.as_deref().is_some_and(|d| d != "/");
        let up = dir.as_deref().map(path::parent).unwrap_or_default();
        let picked = selected.is_some();
        let file_picked = selected.as_ref().is_some_and(|(_, k)| *k != EntryKind::Dir);
        let name = selected.map(|(n, _)| n).unwrap_or_default();
        let (n1, n2, n3, n4) = (name.clone(), name.clone(), name.clone(), name);

        let toolbar =
            div()
                .flex()
                .flex_wrap()
                .gap(px(1.))
                .child(
                    tool(
                        "files-up",
                        Icon::FolderUp,
                        hue(Hue::Blue),
                        "Parent folder",
                        has_parent,
                    )
                    .when(has_parent, |d| {
                        d.on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| this.go(up.clone(), cx)),
                        )
                    }),
                )
                .child(
                    tool(
                        "files-download",
                        Icon::Download,
                        hue(Hue::Blue),
                        "Download the selected file",
                        file_picked,
                    )
                    .when(file_picked, |d| {
                        d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.download(n1.clone(), cx)
                        }))
                    }),
                )
                .child(
                    tool(
                        "files-upload",
                        Icon::Upload,
                        hue(Hue::Green),
                        "Upload files here (or drop them on the window)",
                        ready,
                    )
                    .when(ready, |d| {
                        d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_upload(cx)))
                    }),
                )
                .child(
                    tool(
                        "files-refresh",
                        Icon::Refresh,
                        hue(Hue::Green),
                        "Refresh",
                        ready,
                    )
                    .when(ready, |d| {
                        d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx)))
                    }),
                )
                .child(
                    tool(
                        "files-mkdir",
                        Icon::FolderPlus,
                        hue(Hue::Yellow),
                        "New folder",
                        ready,
                    )
                    .when(ready, |d| {
                        d.on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.begin_edit(Edit::NewFolder, window, cx)
                        }))
                    }),
                )
                .child(
                    tool(
                        "files-touch",
                        Icon::FilePlus,
                        hue(Hue::Cyan),
                        "New empty file",
                        ready,
                    )
                    .when(ready, |d| {
                        d.on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.begin_edit(Edit::NewFile, window, cx)
                        }))
                    }),
                )
                .child(
                    tool(
                        "files-rename",
                        Icon::FilePen,
                        hue(Hue::Magenta),
                        "Rename the selected item",
                        picked,
                    )
                    .when(picked, |d| {
                        d.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.begin_edit(Edit::Rename(n2.clone()), window, cx)
                        }))
                    }),
                )
                .child(
                    tool(
                        "files-chmod",
                        Icon::Key,
                        hue(Hue::Yellow),
                        "Permissions of the selected item",
                        picked,
                    )
                    .when(picked, |d| {
                        d.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.begin_edit(Edit::Chmod(n3.clone()), window, cx)
                        }))
                    }),
                )
                .child(
                    tool(
                        "files-delete",
                        Icon::Trash,
                        hue(Hue::Red),
                        "Delete the selected item",
                        picked,
                    )
                    .when(picked, |d| {
                        d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.confirm_delete = Some(n4.clone());
                            this.edit = None;
                            cx.notify();
                        }))
                    }),
                );

        let path_row = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(div().flex_1().min_w(px(0.)).child(self.path_field.clone()))
            .child(
                tool(
                    "files-recent",
                    if self.recent_open {
                        Icon::ChevronUp
                    } else {
                        Icon::ChevronDown
                    },
                    theme::text(),
                    "Recent folders",
                    !self.recent.list().is_empty(),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.recent_open = !this.recent_open && !this.recent.list().is_empty();
                    cx.notify();
                })),
            );

        let header = div()
            .id("files-sort")
            .flex()
            .items_center()
            .gap(px(4.))
            .h(px(22.))
            .px(px(6.))
            .border_b_1()
            .border_color(theme::border())
            .text_size(px(theme::text::SM))
            .text_color(theme::text_muted())
            .cursor_pointer()
            .hover(|s| s.text_color(theme::text()))
            .child(icon(
                if self.descending {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronUp
                },
                px(12.),
                hue(Hue::Blue),
            ))
            .child("Name")
            .tooltip(tooltip("Sort by name"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.descending = !this.descending;
                cx.notify();
            }));

        let rows = count + usize::from(has_parent);
        let list = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .map(|d| match problem {
                Some(text) => d.child(message(text)),
                None if ready => d.child(header).child(
                    uniform_list(
                        "file-list",
                        rows,
                        cx.processor(|this, range, _window, cx| this.render_rows(range, cx)),
                    )
                    .flex_1(),
                ),
                None => d,
            });

        let mut body = div()
            .id("file-panel")
            .flex()
            .flex_col()
            .size_full()
            .gap(px(6.))
            .p(px(6.))
            .child(toolbar)
            .child(path_row)
            .children(self.render_recent(cx))
            .child(list);
        if let Some(name) = self.confirm_delete.clone() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_size(px(theme::text::SM))
                    .child(SharedString::from(format!(
                        "Delete \u{201c}{name}\u{201d}? This cannot be undone. Folders must be empty."
                    )))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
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
                Edit::NewFile => "New file name",
                Edit::Rename(_) => "New name",
                Edit::Chmod(_) => "Permissions (octal, e.g. 644)",
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_size(px(theme::text::SM))
                    .child(label)
                    .child(self.field.clone())
                    .when_some(self.edit_error.clone(), |d, e| d.child(error_text(e)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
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
        body.when_some(note, |d, (note, is_error)| {
            d.child(if is_error {
                error_text(note)
            } else {
                message(&note)
            })
        })
        .when(ready, |d| {
            d.child(message("Drop files on the window to upload them here."))
        })
        .children(self.render_transfers(cx))
        .child(self.render_monitoring_toggle(cx))
    }
}

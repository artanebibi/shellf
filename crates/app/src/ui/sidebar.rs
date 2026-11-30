//! The sessions sidebar (spec F1, "UI layout"): live search, a tree of nested folders and
//! saved sessions, selection with the mouse and Up/Down, Enter or a double-click opens
//! (decision 062), right-click menus, and drag and drop to reorder or move.
//!
//! The sidebar keeps only display fields ([`TreeData`]: names, hosts, users, tags, icons,
//! colours; never secrets). It re-reads them after every vault change and wipes them when
//! the app locks ([`Services::vault_changed`] fires on lock, unlock and every saved edit).
//! Every vault edit runs on a background thread; the UI never waits for it.

use std::rc::Rc;
use std::time::Instant;

use gpui::{
    ClickEvent, ClipboardItem, Context, DragMoveEvent, Entity, EventEmitter, FocusHandle,
    MouseButton, MouseDownEvent, Pixels, Point, SharedString, Subscription,
    UniformListScrollHandle, Window, div, prelude::*, uniform_list,
};

use super::theme::px;
use shellf_core::{Folder, FolderId, RgbColor, SessionId};

use super::context_menu::{MenuItem, context_menu, modal};
use super::icon::Icon;
use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{
    ButtonKind, button, chip, dialog_title, heading, icon_button, paragraph, tooltip,
};
use crate::actions::{
    ClearSearch, CollapseSelected, DeleteSelected, ExpandSelected, OpenSelected, SelectDown,
    SelectUp,
};
use crate::logic::icons::{COLORS, glyph};
use crate::logic::tree::{
    self, NodeId, OPEN_ALL_ASK_ABOVE, Placement, Row, TreeData, build_rows, step_selection,
};
use crate::services::Services;

const ROW_HEIGHT: f32 = 26.;

/// What the sidebar asks the workspace to do.
pub enum SidebarEvent {
    /// Open these saved sessions, each in a new tab.
    Open(Vec<SessionId>),
    /// Open this saved session in a new pane beside the focused one.
    OpenSplit(SessionId),
    /// Open these saved sessions as tiled panes, up to four per tab.
    OpenTiled(Vec<SessionId>),
    /// The session form for a new session in this folder.
    NewSession(Option<FolderId>),
    /// The session form for this session.
    Edit(SessionId),
}

fn open_many(ids: Vec<SessionId>, tiled: bool) -> SidebarEvent {
    if tiled {
        SidebarEvent::OpenTiled(ids)
    } else {
        SidebarEvent::Open(ids)
    }
}

/// What is being dragged: a session or folder, and its name for the drag preview.
#[derive(Clone)]
struct DragItem {
    node: NodeId,
    label: SharedString,
}

impl Render for DragItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(4.))
            .rounded(px(theme::radius::MD))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border_focus())
            .text_size(px(theme::text::MD))
            .text_color(theme::text())
            .child(self.label.clone())
    }
}

/// Where a drop would land on the hovered row.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Zone {
    Before,
    Into,
    After,
}

enum Menu {
    Session(SessionId, Point<Pixels>),
    Folder(FolderId, Point<Pixels>),
    Empty(Point<Pixels>),
}

enum Dialog {
    DeleteSession(SessionId, String),
    DeleteFolder(FolderId, String, (usize, usize)),
    /// Rename (`Some`) or create a folder in `parent`.
    FolderName {
        folder: Option<FolderId>,
        parent: Option<FolderId>,
        field: Entity<TextField>,
    },
    /// Open many sessions at once; `tiled`: as tiled panes, else one tab each.
    OpenMany {
        ids: Vec<SessionId>,
        tiled: bool,
    },
    FolderLook {
        folder: FolderId,
        theme: Option<String>,
        tab_color: Option<RgbColor>,
        /// Highlight sets this folder switches on or off (spec F12).
        highlight: shellf_core::HighlightChoice,
    },
}

pub struct SidebarView {
    services: Rc<Services>,
    focus_handle: FocusHandle,
    search: Entity<TextField>,
    tree: TreeData,
    rows: Vec<Row>,
    loaded: bool,
    selected: Option<NodeId>,
    scroll: UniformListScrollHandle,
    menu: Option<Menu>,
    dialog: Option<Dialog>,
    drop_hint: Option<(NodeId, Zone)>,
    error: Option<SharedString>,
    /// When the last vault read started, for the load-time log line.
    load_started: Option<Instant>,
    /// Log the first render after the first load once.
    render_logged: bool,
    /// Reads finish in order; an older one never replaces a newer one.
    load_generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SidebarEvent> for SidebarView {}

impl SidebarView {
    pub fn new(services: Rc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new(cx, "Search sessions", false, 1));
        let subscriptions =
            vec![
                cx.observe(&services.status.changed, |_, _, cx| cx.notify()),
                cx.observe(&services.vault_changed, |this, _, cx| {
                    if this.services.is_unlocked() {
                        this.load(cx);
                    } else {
                        this.wipe(cx);
                    }
                }),
                cx.subscribe_in(&search, window, |this, _, event: &TextFieldEvent, _, cx| {
                    match event {
                        TextFieldEvent::Changed => this.rebuild(cx),
                        TextFieldEvent::Submitted => this.open_selected_or_first(cx),
                    }
                }),
            ];
        let mut this = Self {
            services,
            focus_handle: cx.focus_handle(),
            search,
            tree: TreeData::default(),
            rows: Vec::new(),
            loaded: false,
            selected: None,
            scroll: UniformListScrollHandle::new(),
            menu: None,
            dialog: None,
            drop_hint: None,
            error: None,
            load_started: None,
            render_logged: false,
            load_generation: 0,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    /// Wipes every copied display field (on lock).
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        // A read that finishes after this (started before the lock) must not refill it.
        self.load_generation += 1;
        self.tree = TreeData::default();
        self.rows.clear();
        self.menu = None;
        if let Some(Dialog::FolderName { field, .. }) = self.dialog.take() {
            field.update(cx, |f, cx| f.clear(cx));
        }
        self.search.update(cx, |f, cx| f.clear(cx));
        self.loaded = false;
        cx.notify();
    }

    /// Reads the display fields from the vault on a background thread.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.load_generation += 1;
        let generation = self.load_generation;
        let started = Instant::now();
        if self.load_started.is_none() {
            self.load_started = Some(started);
        }
        let read = self.services.read_vault(TreeData::from_vault, cx);
        cx.spawn(async move |this, cx| {
            let Some(tree) = read.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if generation != this.load_generation {
                    return;
                }
                if !this.loaded {
                    log::info!(
                        "sidebar: {} sessions in {} folders read in {} ms",
                        tree.sessions.len(),
                        tree.folders.len(),
                        started.elapsed().as_millis()
                    );
                }
                this.tree = tree;
                this.loaded = true;
                this.rebuild(cx);
            });
        })
        .detach();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().to_string();
        self.rows = build_rows(&self.tree, &query, false);
        if let Some(selected) = self.selected
            && !self.rows.iter().any(|r| r.node == selected)
        {
            self.selected = None;
        }
        cx.notify();
    }

    fn query_empty(&self, cx: &gpui::App) -> bool {
        self.search.read(cx).text().trim().is_empty()
    }

    // ----- Keyboard -----

    fn select(&mut self, node: Option<NodeId>, cx: &mut Context<Self>) {
        self.selected = node;
        if let Some(i) = node.and_then(|n| self.rows.iter().position(|r| r.node == n)) {
            self.scroll.scroll_to_item(i, gpui::ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let next = step_selection(&self.rows, self.selected, -1);
        self.select(next, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let next = step_selection(&self.rows, self.selected, 1);
        self.select(next, cx);
    }

    fn open_selected(&mut self, _: &OpenSelected, _: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            // Enter in a dialog presses its main button.
            self.confirm_dialog(cx);
            return;
        }
        self.menu = None;
        match self.selected {
            Some(NodeId::Session(id)) => cx.emit(SidebarEvent::Open(vec![id])),
            Some(NodeId::Folder(id)) => self.toggle_folder(id, cx),
            None => {}
        }
    }

    fn open_selected_or_first(&mut self, cx: &mut Context<Self>) {
        let target = self.selected.or_else(|| {
            self.rows
                .iter()
                .find(|r| matches!(r.node, NodeId::Session(_)))
                .map(|r| r.node)
        });
        if let Some(NodeId::Session(id)) = target {
            cx.emit(SidebarEvent::Open(vec![id]));
        }
    }

    fn collapse_selected(&mut self, _: &CollapseSelected, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(NodeId::Folder(id)) = self.selected
            && self.tree.folder(id).is_some_and(|f| !f.collapsed)
        {
            self.toggle_folder(id, cx);
        }
    }

    fn expand_selected(&mut self, _: &ExpandSelected, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(NodeId::Folder(id)) = self.selected
            && self.tree.folder(id).is_some_and(|f| f.collapsed)
        {
            self.toggle_folder(id, cx);
        }
    }

    fn clear_search(&mut self, _: &ClearSearch, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
            return;
        }
        if self.dialog.is_some() {
            self.close_dialog(cx);
            return;
        }
        self.search.update(cx, |f, cx| f.clear(cx));
        self.rebuild(cx);
        window.focus(&self.focus_handle);
    }

    fn delete_selected(&mut self, _: &DeleteSelected, _: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        match self.selected {
            Some(NodeId::Session(id)) => self.ask_delete_session(id, cx),
            Some(NodeId::Folder(id)) => self.ask_delete_folder(id, cx),
            None => {}
        }
    }

    // ----- Vault edits -----

    /// Runs an edit on a background thread; a failure shows under the search box. The
    /// sidebar reloads by itself after the save (`vault_changed`).
    fn edit<R: Send + 'static>(
        &mut self,
        edit: impl FnOnce(&mut shellf_core::VaultData) -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let task = self.services.edit_vault(edit, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(out) => {
                        this.error = None;
                        done(this, out, cx);
                    }
                    Err(message) => this.error = Some(message.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_folder(&mut self, id: FolderId, cx: &mut Context<Self>) {
        let Some(collapsed) = self.tree.folder(id).map(|f| !f.collapsed) else {
            return;
        };
        // Show the change at once; the save follows in the background.
        self.tree.set_collapsed(id, collapsed);
        self.rebuild(cx);
        self.edit(
            move |data| {
                if let Some(f) = data.folders.iter_mut().find(|f| f.id == id) {
                    f.collapsed = collapsed;
                }
            },
            |_, _, _| {},
            cx,
        );
    }

    /// Collapses every folder, or opens them all when they are all collapsed already.
    fn toggle_all_folders(&mut self, cx: &mut Context<Self>) {
        let collapse = self.tree.folders.iter().any(|f| !f.collapsed);
        let ids: Vec<FolderId> = self.tree.folders.iter().map(|f| f.id).collect();
        if ids.is_empty() {
            return;
        }
        for &id in &ids {
            self.tree.set_collapsed(id, collapse);
        }
        self.rebuild(cx);
        self.edit(
            move |data| {
                for f in &mut data.folders {
                    f.collapsed = collapse;
                }
            },
            |_, _, _| {},
            cx,
        );
    }

    fn drop_on(&mut self, dragged: NodeId, target: NodeId, cx: &mut Context<Self>) {
        let zone = match self.drop_hint.take() {
            Some((hinted, zone)) if hinted == target => zone,
            _ => Zone::After,
        };
        if dragged == target {
            return;
        }
        let placement = match (target, zone) {
            (NodeId::Folder(f), Zone::Into) => Placement::Into(Some(f)),
            (t, Zone::Before) => Placement::Before(t),
            (t, _) => Placement::After(t),
        };
        self.move_to(dragged, placement, cx);
    }

    fn move_to(&mut self, dragged: NodeId, placement: Placement, cx: &mut Context<Self>) {
        self.edit(
            move |data| tree::move_node(data, dragged, placement),
            |this, result, _| {
                if let Err(e) = result {
                    this.error = Some(e.to_string().into());
                }
            },
            cx,
        );
    }

    fn ask_delete_session(&mut self, id: SessionId, cx: &mut Context<Self>) {
        if let Some(s) = self.tree.session(id) {
            self.dialog = Some(Dialog::DeleteSession(id, s.name.clone()));
            self.menu = None;
            cx.notify();
        }
    }

    fn ask_delete_folder(&mut self, id: FolderId, cx: &mut Context<Self>) {
        if let Some(f) = self.tree.folder(id) {
            let contents = tree::folder_contents(&self.tree, id);
            self.dialog = Some(Dialog::DeleteFolder(id, f.name.clone(), contents));
            self.menu = None;
            cx.notify();
        }
    }

    fn ask_folder_name(
        &mut self,
        folder: Option<FolderId>,
        parent: Option<FolderId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = cx.new(|cx| TextField::new(cx, "Folder name", false, 1));
        if let Some(name) = folder
            .and_then(|id| self.tree.folder(id))
            .map(|f| f.name.clone())
        {
            field.update(cx, |f, cx| f.set_text(&name, cx));
        }
        field.read(cx).focus(window);
        let subscription = cx.subscribe(&field, |this, _, event: &TextFieldEvent, cx| {
            if *event == TextFieldEvent::Submitted {
                this.confirm_dialog(cx);
            }
        });
        self._subscriptions.push(subscription);
        self.dialog = Some(Dialog::FolderName {
            folder,
            parent,
            field,
        });
        self.menu = None;
        cx.notify();
    }

    fn open_folder(&mut self, id: FolderId, tiled: bool, cx: &mut Context<Self>) {
        let ids = tree::sessions_in_folder(&self.tree, id);
        self.menu = None;
        if ids.len() > OPEN_ALL_ASK_ABOVE {
            self.dialog = Some(Dialog::OpenMany { ids, tiled });
            cx.notify();
        } else if !ids.is_empty() {
            cx.emit(open_many(ids, tiled));
        }
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(Dialog::FolderName { field, .. }) = self.dialog.take() {
            field.update(cx, |f, cx| f.clear(cx));
            // Its subscription goes with the next dialog or the view.
        }
        cx.notify();
    }

    /// "Delete everything in it": the folder, its subfolders and their sessions at any
    /// depth (decision 085). Keys stored in the vault stay.
    fn delete_folder_with_contents(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::DeleteFolder(id, _, _)) = self.dialog.take() else {
            return;
        };
        self.edit(
            move |data| tree::delete_folder_with_contents(data, id),
            |_, deleted, _| {
                if let Some(deleted) = deleted {
                    log::info!(
                        "a folder was deleted with its contents: {} folder(s), {} session(s)",
                        deleted.folders,
                        deleted.sessions
                    );
                }
            },
            cx,
        );
    }

    /// The dialog's main button.
    fn confirm_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        match dialog {
            Dialog::DeleteSession(id, _) => self.edit(
                move |data| {
                    data.sessions.retain(|s| s.id != id);
                    data.command_history.retain(|h| h.session != id);
                },
                |_, _, _| log::info!("a saved session was deleted"),
                cx,
            ),
            // The main button (and Enter) keeps the contents: the safe choice.
            Dialog::DeleteFolder(id, _, _) => self.edit(
                move |data| tree::delete_folder(data, id),
                |_, _, _| log::info!("a folder was deleted; its contents moved up"),
                cx,
            ),
            Dialog::FolderName {
                folder,
                parent,
                field,
            } => {
                let name = field.read(cx).text().trim().to_string();
                field.update(cx, |f, cx| f.clear(cx));
                if name.is_empty() {
                    cx.notify();
                    return;
                }
                match folder {
                    Some(id) => self.edit(
                        move |data| {
                            if let Some(f) = data.folders.iter_mut().find(|f| f.id == id) {
                                f.name = name;
                            }
                        },
                        |_, _, _| {},
                        cx,
                    ),
                    None => {
                        let folder = Folder::new(name, parent);
                        let id = folder.id;
                        self.edit(
                            move |data| {
                                // Open the parent so the new folder shows.
                                if let Some(p) = parent
                                    && let Some(f) = data.folders.iter_mut().find(|f| f.id == p)
                                {
                                    f.collapsed = false;
                                }
                                data.folders.push(folder);
                            },
                            move |this, _, _| this.selected = Some(NodeId::Folder(id)),
                            cx,
                        );
                    }
                }
            }
            Dialog::OpenMany { ids, tiled } => cx.emit(open_many(ids, tiled)),
            Dialog::FolderLook {
                folder,
                theme,
                tab_color,
                highlight,
            } => self.edit(
                move |data| {
                    if let Some(f) = data.folders.iter_mut().find(|f| f.id == folder) {
                        f.theme = theme;
                        f.tab_color = tab_color;
                        f.highlight = highlight;
                    }
                },
                |_, _, _| {},
                cx,
            ),
        }
        cx.notify();
    }

    // ----- Menus -----

    fn session_menu(&self, id: SessionId, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let host = self.tree.session(id).map(|s| s.host.clone());
        vec![
            MenuItem::new(
                "Open",
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.menu = None;
                    cx.emit(SidebarEvent::Open(vec![id]));
                }),
            ),
            MenuItem::new(
                "Open in split",
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.menu = None;
                    cx.emit(SidebarEvent::OpenSplit(id));
                }),
            ),
            MenuItem::new(
                "Check now",
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.menu = None;
                    crate::status::StatusService::check_now(&this.services, id, cx);
                    cx.notify();
                }),
            ),
            MenuItem::new(
                "Edit\u{2026}",
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.menu = None;
                    cx.emit(SidebarEvent::Edit(id));
                }),
            ),
            MenuItem::new(
                "Duplicate",
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.menu = None;
                    this.edit(
                        move |data| tree::duplicate_session(data, id),
                        |this, copy, _| this.selected = copy.map(NodeId::Session),
                        cx,
                    );
                }),
            ),
            MenuItem::new(
                "Copy host",
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.menu = None;
                    if let Some(host) = host.clone() {
                        cx.write_to_clipboard(ClipboardItem::new_string(host));
                    }
                    cx.notify();
                }),
            ),
            MenuItem::new(
                "Delete\u{2026}",
                cx.listener(move |this, _: &ClickEvent, _, cx| this.ask_delete_session(id, cx)),
            )
            .danger(),
        ]
    }

    fn folder_menu(&self, id: FolderId, cx: &mut Context<Self>) -> Vec<MenuItem> {
        vec![
            MenuItem::new(
                "New session here\u{2026}",
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.menu = None;
                    cx.emit(SidebarEvent::NewSession(Some(id)));
                }),
            ),
            MenuItem::new(
                "New folder\u{2026}",
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.ask_folder_name(None, Some(id), window, cx)
                }),
            ),
            MenuItem::new(
                "Rename\u{2026}",
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.ask_folder_name(Some(id), None, window, cx)
                }),
            ),
            MenuItem::new(
                "Open all as tabs",
                cx.listener(move |this, _: &ClickEvent, _, cx| this.open_folder(id, false, cx)),
            ),
            MenuItem::new(
                "Open as tiled panes",
                cx.listener(move |this, _: &ClickEvent, _, cx| this.open_folder(id, true, cx)),
            ),
            MenuItem::new(
                "Theme and tab colour\u{2026}",
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.menu = None;
                    this.open_folder_look(id, cx);
                }),
            ),
            MenuItem::new(
                "Delete\u{2026}",
                cx.listener(move |this, _: &ClickEvent, _, cx| this.ask_delete_folder(id, cx)),
            )
            .danger(),
        ]
    }

    /// Reads the folder's current theme and tab colour (no machine data), then shows them.
    fn open_folder_look(&mut self, id: FolderId, cx: &mut Context<Self>) {
        let read = self.services.read_vault(
            move |data| {
                data.folders
                    .iter()
                    .find(|f| f.id == id)
                    .map(|f| (f.theme.clone(), f.tab_color, f.highlight.clone()))
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Some(Some((theme, tab_color, highlight))) = read.await {
                let _ = this.update(cx, |this, cx| {
                    this.dialog = Some(Dialog::FolderLook {
                        folder: id,
                        theme,
                        tab_color,
                        highlight,
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn empty_menu(&self, cx: &mut Context<Self>) -> Vec<MenuItem> {
        vec![
            MenuItem::new(
                "New session\u{2026}",
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.menu = None;
                    cx.emit(SidebarEvent::NewSession(None));
                }),
            ),
            MenuItem::new(
                "New folder\u{2026}",
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.ask_folder_name(None, None, window, cx)
                }),
            ),
        ]
    }

    // ----- Rendering -----

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let single_click = self.services.settings.borrow().sidebar.open_on_single_click;
        // The saved session of the pane you are typing in (owner feedback: make it visible).
        let typing_in = self
            .services
            .sessions
            .borrow()
            .active()
            .and_then(|s| s.saved_id());
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(row) = self.rows.get(ix).copied() else {
                continue;
            };
            let selected = self.selected == Some(row.node);
            let hint = self
                .drop_hint
                .filter(|(n, _)| *n == row.node)
                .map(|(_, z)| z);
            let mut status = None;
            // Session folders get a folder icon, open or closed (decision 140).
            let folder_icon = matches!(row.node, NodeId::Folder(_)).then(|| {
                let which = if row.open {
                    super::icon::Icon::FolderOpenFilled
                } else {
                    super::icon::Icon::FolderFilled
                };
                super::icon::icon(which, px(15.), theme::hue(theme::Hue::Yellow))
            });
            let (arrow, icon, color, label, tip): (
                &str,
                &str,
                Option<RgbColor>,
                String,
                Option<String>,
            ) = match row.node {
                NodeId::Folder(_) => {
                    let f = &self.tree.folders[row.index];
                    let arrow = if row.open { "\u{25BE}" } else { "\u{25B8}" };
                    (arrow, "", None, f.name.clone(), None)
                }
                NodeId::Session(id) => {
                    let s = &self.tree.sessions[row.index];
                    let state = self.services.status.state(id);
                    let mut tip = format!("{}@{}", s.user, s.host);
                    if state != shellf_status::State::NotChecked {
                        tip.push_str(" \u{2013} ");
                        tip.push_str(&crate::status::describe(&state));
                        status = Some(state);
                    }
                    (
                        " ",
                        glyph(s.icon.as_deref()),
                        s.color,
                        s.name.clone(),
                        Some(tip),
                    )
                }
            };
            let current = matches!(row.node, NodeId::Session(id) if Some(id) == typing_in);
            let node = row.node;
            let drag = DragItem {
                node,
                label: label.clone().into(),
            };
            let element = div()
                .id(("tree-row", ix))
                .h(px(ROW_HEIGHT))
                .flex()
                .items_center()
                .gap(px(6.))
                .pl(px(6. + row.depth as f32 * 14.))
                .pr(px(6.))
                .rounded(px(theme::radius::MD))
                .text_size(px(theme::text::MD))
                .whitespace_nowrap()
                .overflow_hidden()
                .cursor_pointer()
                .border_1()
                .border_color(gpui::transparent_black())
                .map(|d| {
                    if selected || current {
                        d.bg(theme::accent_soft())
                    } else {
                        d.hover(|s| s.bg(theme::hover()))
                    }
                })
                .when(current, |d| {
                    d.border_color(theme::accent())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .map(|d| match hint {
                    Some(Zone::Into) => d.border_color(theme::border_focus()),
                    Some(Zone::Before) => d.border_t_2().border_color(theme::border_focus()),
                    Some(Zone::After) => d.border_b_2().border_color(theme::border_focus()),
                    None => d,
                })
                .child(
                    div()
                        .w(px(10.))
                        .flex_none()
                        .text_color(theme::text_muted())
                        .child(arrow),
                )
                .children(folder_icon)
                .when(!icon.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_color(
                                color.map_or(theme::text_muted(), |c| gpui::rgb(c.to_u32())),
                            )
                            .child(icon),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_color(theme::text())
                        .child(SharedString::from(label)),
                )
                .when_some(status, |d, state| {
                    d.child(
                        div()
                            .flex_none()
                            .size(px(8.))
                            .rounded_full()
                            .bg(theme::status(&state)),
                    )
                })
                .when_some(tip, |d, tip| d.tooltip(tooltip(tip)))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    window.focus(&this.focus_handle);
                    this.selected = Some(node);
                    // A double-click reports a first click too: act on one of them only.
                    let clicks = event.click_count();
                    match node {
                        NodeId::Folder(id) if clicks == 1 => this.toggle_folder(id, cx),
                        NodeId::Folder(_) => {}
                        NodeId::Session(id) => {
                            let open = if single_click {
                                clicks == 1
                            } else {
                                clicks == 2
                            };
                            if open {
                                cx.emit(SidebarEvent::Open(vec![id]));
                            }
                        }
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        window.focus(&this.focus_handle);
                        this.selected = Some(node);
                        this.menu = Some(match node {
                            NodeId::Folder(id) => Menu::Folder(id, event.position),
                            NodeId::Session(id) => Menu::Session(id, event.position),
                        });
                        cx.notify();
                    }),
                )
                .on_drag(drag, |item: &DragItem, _, _, cx| cx.new(|_| item.clone()))
                .on_drag_move(
                    cx.listener(move |this, event: &DragMoveEvent<DragItem>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let dragged = event.drag(cx).node;
                        let height = event.bounds.size.height;
                        let offset = event.event.position.y - event.bounds.origin.y;
                        let zone = match (dragged, node) {
                            (_, n) if n == dragged => None,
                            // Folders: top quarter before, bottom quarter after, else into.
                            (_, NodeId::Folder(_)) => Some(if offset < height * 0.25 {
                                Zone::Before
                            } else if offset > height * 0.75 {
                                Zone::After
                            } else {
                                Zone::Into
                            }),
                            (_, NodeId::Session(_)) => Some(if offset < height * 0.5 {
                                Zone::Before
                            } else {
                                Zone::After
                            }),
                        };
                        let hint = zone.map(|z| (node, z));
                        if this.drop_hint != hint {
                            this.drop_hint = hint;
                            cx.notify();
                        }
                    }),
                )
                .on_drop(cx.listener(move |this, item: &DragItem, _, cx| {
                    this.drop_on(item.node, node, cx);
                    cx.notify();
                }));
            out.push(element.into_any_element());
        }
        out
    }

    fn render_dialog(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let dialog = self.dialog.as_ref()?;
        let buttons = |main: &'static str, danger: bool, cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(10.))
                .child(button(
                    "dialog-cancel",
                    "Cancel",
                    ButtonKind::Normal,
                    true,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.close_dialog(cx)),
                ))
                .child(
                    button(
                        "dialog-main",
                        main,
                        ButtonKind::Primary,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.confirm_dialog(cx)),
                    )
                    .when(danger, |b| b.bg(theme::error())),
                )
        };
        let card = div();
        let card = match dialog {
            Dialog::DeleteSession(_, name) => card
                .child(dialog_title(format!("Delete \u{201c}{name}\u{201d}?")))
                .child(paragraph(
                    "The session and its saved login are removed from the vault. Open tabs \
                     stay open.",
                ))
                .child(buttons("Delete", true, cx)),
            Dialog::DeleteFolder(id, name, (sessions, folders)) => {
                let card = card.child(dialog_title(format!(
                    "Delete folder \u{201c}{name}\u{201d}?"
                )));
                if (*sessions, *folders) == (0, 0) {
                    card.child(paragraph("The folder is empty.")).child(buttons(
                        "Delete folder",
                        true,
                        cx,
                    ))
                } else {
                    let all = tree::sessions_in_folder(&self.tree, *id).len();
                    card.child(paragraph(format!(
                        "It holds {sessions} session(s) and {folders} folder(s). Choose what \
                         happens to them."
                    )))
                    .child(paragraph(
                        "Keep its contents: they move up into the folder above, so nothing is \
                         lost.",
                    ))
                    .child(paragraph(format!(
                        "Delete everything in it: the folder, its subfolders and all {all} \
                         session(s) in them, with their saved logins. Keys stored in the vault \
                         stay. This cannot be undone."
                    )))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(px(10.))
                            .child(button(
                                "dialog-cancel",
                                "Cancel",
                                ButtonKind::Normal,
                                true,
                                cx.listener(|this, _: &ClickEvent, _, cx| this.close_dialog(cx)),
                            ))
                            .child(
                                button(
                                    "dialog-delete-all",
                                    "Delete everything in it",
                                    ButtonKind::Normal,
                                    true,
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.delete_folder_with_contents(cx)
                                    }),
                                )
                                .text_color(theme::error()),
                            )
                            .child(button(
                                "dialog-main",
                                "Keep its contents",
                                ButtonKind::Primary,
                                true,
                                cx.listener(|this, _: &ClickEvent, _, cx| this.confirm_dialog(cx)),
                            )),
                    )
                }
            }
            Dialog::FolderName { folder, field, .. } => card
                .child(
                    heading(if folder.is_some() {
                        "Rename folder"
                    } else {
                        "New folder"
                    })
                    .text_size(px(theme::text::XL)),
                )
                .child(field.clone())
                .child(buttons(
                    if folder.is_some() { "Rename" } else { "Create" },
                    false,
                    cx,
                )),
            Dialog::OpenMany { ids, tiled: false } => card
                .child(dialog_title(format!("Open {} tabs?", ids.len())))
                .child(paragraph(
                    "Every session in this folder and its subfolders opens in its own tab and \
                     connects at once.",
                ))
                .child(buttons("Open all", false, cx)),
            Dialog::OpenMany { ids, tiled: true } => card
                .child(
                    heading(format!("Open {} sessions as tiled panes?", ids.len()))
                        .text_size(px(theme::text::XL)),
                )
                .child(paragraph(
                    "Every session in this folder and its subfolders opens as a pane, up to \
                     four per tab, and connects at once.",
                ))
                .child(buttons("Open all", false, cx)),
            Dialog::FolderLook {
                theme: current,
                tab_color,
                highlight,
                ..
            } => {
                let highlight = super::highlight_editor::highlight_choice(
                    "folder-highlight",
                    &self.services.highlight_set_names(),
                    highlight,
                    |t: &mut Self, id, v| {
                        if let Some(Dialog::FolderLook { highlight, .. }) = &mut t.dialog {
                            highlight.set(id, v);
                        }
                    },
                    cx,
                );
                let mut themes = div().flex().flex_wrap().gap(px(6.)).child(chip(
                    "folder-theme-inherit",
                    "Inherit",
                    current.is_none(),
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(Dialog::FolderLook { theme, .. }) = &mut this.dialog {
                            *theme = None;
                        }
                        cx.notify();
                    }),
                ));
                let names: Vec<String> = self
                    .services
                    .themes
                    .borrow()
                    .names()
                    .map(str::to_string)
                    .collect();
                for (i, name) in names.into_iter().enumerate() {
                    let selected = current.as_deref() == Some(name.as_str());
                    let value = name.clone();
                    themes = themes.child(chip(
                        ("folder-theme", i),
                        SharedString::from(name),
                        selected,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(Dialog::FolderLook { theme, .. }) = &mut this.dialog {
                                *theme = Some(value.clone());
                            }
                            cx.notify();
                        }),
                    ));
                }
                let mut colors = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(chip(
                        "folder-color-none",
                        "None",
                        tab_color.is_none(),
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            if let Some(Dialog::FolderLook { tab_color, .. }) = &mut this.dialog {
                                *tab_color = None;
                            }
                            cx.notify();
                        }),
                    ));
                for (name, color) in COLORS {
                    let selected = *tab_color == Some(color);
                    colors = colors.child(
                        div()
                            .id(SharedString::from(format!("folder-color-{name}")))
                            .size(px(22.))
                            .rounded(px(theme::radius::LG))
                            .border_2()
                            .border_color(if selected {
                                theme::text()
                            } else {
                                gpui::transparent_black().into()
                            })
                            .bg(gpui::rgb(color.to_u32()))
                            .cursor_pointer()
                            .tooltip(tooltip(name))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(Dialog::FolderLook { tab_color, .. }) = &mut this.dialog
                                {
                                    *tab_color = Some(color);
                                }
                                cx.notify();
                            })),
                    );
                }
                card.child(dialog_title("Theme and tab colour"))
                    .child(paragraph(
                        "Every session in this folder and its subfolders uses these, unless it \
                         or a nearer folder sets its own.",
                    ))
                    .child(
                        div()
                            .text_size(px(theme::text::MD))
                            .text_color(theme::text_muted())
                            .child("Theme"),
                    )
                    .child(themes)
                    .child(
                        div()
                            .text_size(px(theme::text::MD))
                            .text_color(theme::text_muted())
                            .child("Tab colour"),
                    )
                    .child(colors)
                    .child(
                        div()
                            .text_size(px(theme::text::MD))
                            .text_color(theme::text_muted())
                            .child("Highlight rule sets"),
                    )
                    .child(
                        div()
                            .id("folder-highlight-list")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .child(highlight),
                    )
                    .child(buttons("Save", false, cx))
            }
        };
        Some(modal(window, card))
    }

    fn render_menu(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (items, position) = match self.menu.as_ref()? {
            Menu::Session(id, p) => (self.session_menu(*id, cx), *p),
            Menu::Folder(id, p) => (self.folder_menu(*id, cx), *p),
            Menu::Empty(p) => (self.empty_menu(cx), *p),
        };
        let this = cx.entity().downgrade();
        Some(context_menu(position, items, move |_, cx| {
            let _ = this.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            });
        }))
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> gpui::Div {
        let searching = !self.query_empty(cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .text_size(px(theme::text::MD))
            .text_color(theme::text_muted())
            .map(|d| {
                if !self.loaded {
                    d.child("Loading\u{2026}")
                } else if searching {
                    d.child("No session matches.")
                } else {
                    d.child("No saved sessions yet").child(button(
                        "sidebar-new",
                        "New session",
                        ButtonKind::Normal,
                        true,
                        cx.listener(|_, _: &ClickEvent, _, cx| {
                            cx.emit(SidebarEvent::NewSession(None))
                        }),
                    ))
                }
            })
    }
}

impl Render for SidebarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.loaded && !self.render_logged {
            self.render_logged = true;
            if let Some(started) = self.load_started {
                log::info!(
                    "sidebar: first render of {} rows {} ms after the read started",
                    self.rows.len(),
                    started.elapsed().as_millis()
                );
            }
        }
        if self.drop_hint.is_some() && !cx.has_active_drag() {
            self.drop_hint = None;
        }
        let count = self.rows.len();
        let list = if count == 0 {
            self.render_empty(cx).into_any_element()
        } else {
            uniform_list(
                "session-tree",
                count,
                cx.processor(|this, range, _window, cx| this.render_rows(range, cx)),
            )
            .track_scroll(self.scroll.clone())
            .flex_1()
            .into_any_element()
        };
        div()
            .id("sidebar")
            .key_context("Sidebar")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::open_selected))
            .on_action(cx.listener(Self::collapse_selected))
            .on_action(cx.listener(Self::expand_selected))
            .on_action(cx.listener(Self::clear_search))
            .on_action(cx.listener(Self::delete_selected))
            .flex()
            .flex_col()
            .size_full()
            .gap(px(8.))
            .p(px(8.))
            .bg(theme::panel())
            .child({
                let all_collapsed = self.tree.folders.iter().all(|f| f.collapsed);
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(div().flex_1().min_w(px(0.)).child(self.search.clone()))
                    .when(!self.tree.folders.is_empty(), |d| {
                        d.child(
                            icon_button(
                                "sidebar-collapse-all",
                                if all_collapsed {
                                    Icon::ChevronsUpDown
                                } else {
                                    Icon::ChevronsDownUp
                                },
                                false,
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.toggle_all_folders(cx)
                                }),
                            )
                            .tooltip(tooltip(if all_collapsed {
                                "Expand all folders"
                            } else {
                                "Collapse all folders"
                            })),
                        )
                    })
            })
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .text_size(px(theme::text::SM))
                        .text_color(theme::error())
                        .child(e),
                )
            })
            .child(
                div()
                    .id("sidebar-tree")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .child(list)
                    // Right-click on empty space; drop on empty space = top level, at the end.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.menu = Some(Menu::Empty(event.position));
                            cx.notify();
                        }),
                    )
                    // Rows stop the drop from reaching here, so this is empty space.
                    .on_drop(cx.listener(|this, item: &DragItem, _, cx| {
                        this.drop_hint = None;
                        this.move_to(item.node, Placement::Into(None), cx);
                    })),
            )
            .children(self.render_menu(cx))
            .children(self.render_dialog(window, cx))
    }
}

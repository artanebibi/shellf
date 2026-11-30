//! The machine map (spec F13): replaces the terminal area and file panel while open. The
//! world map on the left two-thirds, the inventory list on the right, filters above both.
//!
//! Countries are pre-projected and pre-triangulated (`shellf_geo::map`); each frame only
//! scales and shifts the visible ones into three GPU paths (land, shaded land, borders).
//! Clusters are recomputed only when the zoom, the filters or a status change; pins are
//! plain elements over the map. Machine data stays in memory and is wiped on lock; the map
//! never touches the network (hard rule 4).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    Bounds, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Path, Pixels, Point, Render, ScrollWheelEvent,
    SharedString, Subscription, UniformListScrollHandle, Window, canvas, div, point, prelude::*,
    uniform_list,
};

use super::theme::px;
use shellf_core::{CountryCode, FolderId, SessionId};
use shellf_status::State;
use zeroize::Zeroize;

use super::context_menu::{MenuItem, context_menu};
use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{ButtonKind, button, chip, tooltip, truncated};
use crate::actions::{CloseMap, MapZoomIn, MapZoomOut};
use crate::logic::map::{
    Cluster, Filter, InventoryRow, MapMachine, StatusFilter, View, cluster, country_at, inventory,
    lod_for, machines_in, pin_bounds, shaded, visible,
};
use crate::services::Services;

/// What the map asks the workspace to do.
pub enum MapEvent {
    Open(SessionId),
    /// Connect and show the file panel.
    OpenFiles(SessionId),
    Edit(SessionId),
    Close,
}

/// Pins closer than this (pixels) share a bubble.
const CLUSTER_PX: f32 = 28.0;
const PIN_PX: f32 = 14.0;
const BUBBLE_PX: f32 = 24.0;
const INVENTORY_ROW: f32 = 26.0;
/// The widest a name label above a pin may get before it is cut with "…".
const LABEL_MAX_PX: f32 = 160.0;
/// The label's height and its gap above the pin.
const LABEL_H_PX: f32 = 16.0;
const LABEL_GAP_PX: f32 = 2.0;
/// Half the width of a border line, in pixels.
const BORDER_HALF_WIDTH: f32 = 0.35;
/// The closest "fit" shows about this much of the map (map units, ~3.6°).
const FIT_MIN_EXTENT: f32 = 0.01;

pub struct MapView {
    services: Rc<Services>,
    focus_handle: FocusHandle,
    search: Entity<TextField>,
    machines: Vec<MapMachine>,
    /// `(id, parent, name)` of every folder, for the folder filter.
    folders: Vec<(FolderId, Option<FolderId>, String)>,
    filter: Filter,
    visible: Vec<usize>,
    rows: Vec<InventoryRow>,
    shaded: Rc<HashSet<CountryCode>>,
    clusters: Vec<Cluster>,
    /// The zoom the clusters were made for; `None` = recompute.
    clusters_zoom: Option<f32>,
    states: HashMap<SessionId, State>,
    /// Shared with the paint closure: the map's window bounds and the view.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    view: Rc<Cell<Option<View>>>,
    /// Focus of the map itself, where + and − zoom.
    map_focus: FocusHandle,
    drag: Option<Point<Pixels>>,
    dragged: bool,
    /// The open card: members of the clicked bubble.
    card: Option<Vec<usize>>,
    /// The right-click menu of a country: where it opens (window coordinates) and which.
    country_menu: Option<(Point<Pixels>, CountryCode)>,
    selected: Option<SessionId>,
    scroll: UniformListScrollHandle,
    loaded: bool,
    load_generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<MapEvent> for MapView {}

impl Focusable for MapView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MapView {
    pub fn new(services: Rc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new(cx, "Search name, host, tag, place", false, 1));
        let subscriptions = vec![
            cx.observe(&services.vault_changed, |this, _, cx| {
                if this.services.is_unlocked() {
                    this.load(cx);
                } else {
                    this.wipe(cx);
                }
            }),
            cx.observe(&services.status.changed, |this, _, cx| {
                this.states = this.services.status.states();
                this.refilter(cx);
            }),
            cx.subscribe_in(&search, window, |this, _, event: &TextFieldEvent, _, cx| {
                if let TextFieldEvent::Changed = event {
                    this.filter.query = shellf_geo::fold(this.search.read(cx).text());
                    this.refilter(cx);
                }
            }),
        ];
        let mut this = Self {
            states: services.status.states(),
            services,
            focus_handle: cx.focus_handle(),
            search,
            machines: Vec::new(),
            folders: Vec::new(),
            filter: Filter::default(),
            visible: Vec::new(),
            rows: Vec::new(),
            shaded: Rc::default(),
            clusters: Vec::new(),
            clusters_zoom: None,
            bounds: Rc::new(Cell::new(Bounds::default())),
            view: Rc::new(Cell::new(None)),
            map_focus: cx.focus_handle(),
            drag: None,
            dragged: false,
            card: None,
            country_menu: None,
            selected: None,
            scroll: UniformListScrollHandle::new(),
            loaded: false,
            load_generation: 0,
            _subscriptions: subscriptions,
        };
        this.focus_handle.focus(window);
        this.load(cx);
        this
    }

    /// Reads the machines from the vault on a background thread.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.load_generation += 1;
        let generation = self.load_generation;
        let read = self.services.read_vault(
            |data| {
                // Warm the shapes off the UI thread too.
                let _ = shellf_geo::map::countries();
                let folders = data
                    .folders
                    .iter()
                    .map(|f| (f.id, f.parent, f.name.clone()))
                    .collect::<Vec<_>>();
                (crate::logic::map::machines(data), folders)
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let Some((machines, folders)) = read.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if generation != this.load_generation || !this.services.is_unlocked() {
                    return;
                }
                this.wipe_data();
                this.machines = machines;
                this.folders = folders;
                if this
                    .filter
                    .folder
                    .is_some_and(|f| !this.folders.iter().any(|(id, ..)| *id == f))
                {
                    this.filter.folder = None;
                }
                this.loaded = true;
                this.refilter(cx);
            });
        })
        .detach();
    }

    fn wipe_data(&mut self) {
        for m in &mut self.machines {
            m.zeroize();
        }
        self.machines.clear();
        for (_, _, name) in &mut self.folders {
            name.zeroize();
        }
        self.folders.clear();
        self.visible.clear();
        self.rows.clear();
        self.clusters.clear();
        self.card = None;
        self.country_menu = None;
        self.shaded = Rc::default();
    }

    /// Wipes every copied machine field (on lock and when the map closes).
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.load_generation += 1;
        self.wipe_data();
        self.states.clear();
        self.selected = None;
        self.search.update(cx, |f, cx| f.clear(cx));
        self.loaded = false;
        cx.notify();
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let parents: HashMap<FolderId, Option<FolderId>> =
            self.folders.iter().map(|(id, p, _)| (*id, *p)).collect();
        self.visible = visible(&self.machines, &self.filter, &self.states, |f| {
            parents.get(&f).copied().flatten()
        });
        self.rows = inventory(&self.machines, &self.visible);
        self.shaded = Rc::new(shaded(&self.machines, &self.visible).into_iter().collect());
        self.clusters_zoom = None;
        self.card = None;
        cx.notify();
    }

    fn size(&self) -> [f32; 2] {
        let b = self.bounds.get();
        [f32::from(b.size.width), f32::from(b.size.height)]
    }

    fn update_view(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut View, [f32; 2])) {
        let size = self.size();
        if let Some(mut view) = self.view.get() {
            change(&mut view, size);
            self.view.set(Some(view));
            cx.notify();
        }
    }

    fn local(&self, p: Point<Pixels>) -> [f32; 2] {
        let o = self.bounds.get().origin;
        [f32::from(p.x - o.x), f32::from(p.y - o.y)]
    }

    fn fit_all(&mut self, cx: &mut Context<Self>) {
        let size = self.size();
        let bounds = pin_bounds(&self.machines, &self.visible).unwrap_or([
            0.0,
            0.0,
            1.0,
            shellf_geo::map::MAP_HEIGHT,
        ]);
        self.view
            .set(Some(View::fit(bounds, size, FIT_MIN_EXTENT * 4.0)));
        cx.notify();
    }

    fn zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        let size = self.size();
        self.update_view(cx, |v, size_| {
            v.zoom_at([size[0] / 2.0, size[1] / 2.0], factor, size_)
        });
    }

    fn zoom_in(&mut self, _: &MapZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom_by(1.5, cx);
    }

    fn zoom_out(&mut self, _: &MapZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom_by(1.0 / 1.5, cx);
    }

    fn close(&mut self, _: &CloseMap, _: &mut Window, cx: &mut Context<Self>) {
        if self.card.take().is_some() {
            cx.notify();
            return;
        }
        cx.emit(MapEvent::Close);
    }

    /// Selects a machine and centres the map on it.
    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(m) = self.machines.get(index) else {
            return;
        };
        self.selected = Some(m.id);
        let [x, y] = m.pos;
        let size = self.size();
        let zoom = self.view.get().map_or(0.0, |v| v.zoom);
        let mut view = View::fit([x, y, x, y], size, FIT_MIN_EXTENT * 8.0);
        if zoom > view.zoom {
            view = View::fit([x, y, x, y], size, size[0].min(size[1]) / zoom);
        }
        self.view.set(Some(view));
        self.card = Some(vec![index]);
        cx.notify();
    }

    fn fit_country(&mut self, code: CountryCode, cx: &mut Context<Self>) {
        let Some(c) = shellf_geo::map::country(code) else {
            return;
        };
        let size = self.size();
        self.view.set(Some(View::fit(
            c.lods[shellf_geo::map::LODS - 1].bounds,
            size,
            FIT_MIN_EXTENT,
        )));
        cx.notify();
    }

    fn state_of(&self, index: usize) -> State {
        self.states
            .get(&self.machines[index].id)
            .copied()
            .unwrap_or(State::NotChecked)
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let folder_label = match self.filter.folder {
            None => "Folder: all".to_owned(),
            Some(id) => format!(
                "Folder: {}",
                self.folders
                    .iter()
                    .find(|(f, ..)| *f == id)
                    .map_or("?", |(_, _, n)| n.as_str())
            ),
        };
        let mut status_chips = div().flex().gap(px(4.));
        for (i, (value, label)) in StatusFilter::ALL.into_iter().enumerate() {
            status_chips = status_chips.child(chip(
                ("map-status", i),
                label,
                self.filter.status == value,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.filter.status = value;
                    this.refilter(cx);
                }),
            ));
        }
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .py(px(6.))
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .child(div().w(px(240.)).child(self.search.clone()))
            .child(status_chips)
            .child(
                button(
                    "map-folder",
                    SharedString::from(folder_label),
                    ButtonKind::Normal,
                    !self.folders.is_empty(),
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        // Cycles: all, then each folder in order.
                        let next = match this.filter.folder {
                            None => this.folders.first().map(|f| f.0),
                            Some(id) => {
                                let at = this.folders.iter().position(|f| f.0 == id);
                                at.and_then(|i| this.folders.get(i + 1)).map(|f| f.0)
                            }
                        };
                        this.filter.folder = next;
                        this.refilter(cx);
                    }),
                )
                .tooltip(tooltip("Click to step through the folders")),
            )
            .child(button(
                "map-fit",
                "Fit all pins",
                ButtonKind::Normal,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.fit_all(cx)),
            ))
            .child(button(
                "map-zoom-in",
                "+",
                ButtonKind::Normal,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.zoom_by(1.5, cx)),
            ))
            .child(button(
                "map-zoom-out",
                "\u{2212}",
                ButtonKind::Normal,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.zoom_by(1.0 / 1.5, cx)),
            ))
            .child(
                button(
                    "map-back",
                    "Back to terminals",
                    ButtonKind::Normal,
                    true,
                    cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(MapEvent::Close)),
                )
                .tooltip(tooltip("Esc or Ctrl+Shift+G")),
            )
    }

    /// The map canvas plus the pins over it.
    fn render_map(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let size = self.size();
        let view = self.view.get();
        if let Some(view) = view
            && self.clusters_zoom != Some(view.zoom)
        {
            self.clusters = cluster(
                &self.machines,
                &self.visible,
                &self.states,
                view.zoom,
                CLUSTER_PX,
            );
            self.clusters_zoom = Some(view.zoom);
        }
        let mut pins = Vec::new();
        if let Some(view) = view {
            for (ci, c) in self.clusters.iter().enumerate() {
                let [x, y] = view.to_screen(c.pos);
                if x < -BUBBLE_PX
                    || y < -BUBBLE_PX
                    || x > size[0] + BUBBLE_PX
                    || y > size[1] + BUBBLE_PX
                {
                    continue;
                }
                pins.push(self.render_label(c, x, y).into_any_element());
                pins.push(self.render_pin(ci, c, x, y, cx).into_any_element());
            }
        }
        let bounds_cell = self.bounds.clone();
        let view_cell = self.view.clone();
        let shaded_set = self.shaded.clone();
        let land = theme::surface();
        let shade = theme::accent();
        let border = theme::border();
        let fit_all = pin_bounds(&self.machines, &self.visible);
        let map = canvas(
            move |bounds, _, _| bounds,
            move |bounds, _, window, _| {
                bounds_cell.set(bounds);
                let size = [f32::from(bounds.size.width), f32::from(bounds.size.height)];
                // First frame: fit all pins (or the world); later frames keep the view
                // and only keep the world on screen after a resize.
                let mut view = view_cell.get().unwrap_or_else(|| {
                    View::fit(
                        fit_all.unwrap_or([0.0, 0.0, 1.0, shellf_geo::map::MAP_HEIGHT]),
                        size,
                        FIT_MIN_EXTENT * 4.0,
                    )
                });
                view.clamp(size);
                if view_cell.get() != Some(view) {
                    view_cell.set(Some(view));
                    // Pins are laid out from the view: draw once more with it.
                    window.request_animation_frame();
                }
                paint_countries(
                    window,
                    bounds,
                    view,
                    size,
                    &shaded_set,
                    [land, shade, border],
                );
            },
        )
        .size_full();
        div()
            .id("map-area")
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .overflow_hidden()
            .bg(theme::bg())
            .key_context("MapCanvas")
            .track_focus(&self.map_focus)
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .child(map)
            .children(pins)
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
                let dy = f32::from(e.delta.pixel_delta(px(40.)).y);
                let at = this.local(e.position);
                this.update_view(cx, |v, size| v.zoom_at(at, 1.0015_f32.powf(dy), size));
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    let Some(view) = this.view.get() else {
                        return;
                    };
                    let at = view.to_map(this.local(e.position));
                    this.country_menu = country_at(at).map(|code| (e.position, code));
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    this.map_focus.focus(window);
                    this.drag = Some(e.position);
                    this.dragged = false;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let Some(from) = this.drag else {
                    return;
                };
                if e.pressed_button != Some(MouseButton::Left) {
                    this.drag = None;
                    return;
                }
                let delta = [
                    f32::from(e.position.x - from.x),
                    f32::from(e.position.y - from.y),
                ];
                if delta[0].abs() + delta[1].abs() > 2.0 {
                    this.dragged = true;
                }
                this.drag = Some(e.position);
                this.update_view(cx, |v, size| v.pan(delta, size));
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.drag.take().is_some() && !this.dragged && this.card.is_some() {
                        this.card = None;
                    }
                    cx.notify();
                }),
            )
            .when_some(self.render_card(cx), |d, card| d.child(card))
            .children(self.render_country_menu(cx))
    }

    /// Right-click on a country (map or list): "Ping all" checks every machine shown there.
    fn render_country_menu(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (position, code) = self.country_menu?;
        let ids = machines_in(&self.machines, &self.visible, code);
        let name =
            shellf_geo::country(code).map_or_else(|| code.as_str().to_owned(), |c| c.name.clone());
        let count = ids.len();
        let ping = if count == 0 {
            MenuItem::disabled(
                format!("Ping all in {name}"),
                "No machines shown in this country",
            )
        } else {
            MenuItem::new(
                format!(
                    "Ping all in {name} ({count} machine{})",
                    if count == 1 { "" } else { "s" }
                ),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.country_menu = None;
                    crate::status::StatusService::check_all(&this.services, ids.clone(), cx);
                    cx.notify();
                }),
            )
        };
        let zoom = MenuItem::new(
            format!("Zoom to {name}"),
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.country_menu = None;
                this.fit_country(code, cx);
            }),
        );
        let entity = cx.entity().downgrade();
        Some(context_menu(position, vec![ping, zoom], move |_, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.country_menu = None;
                cx.notify();
            });
        }))
    }

    /// The machine's name above its pin (owner feedback); a bubble shows its first name
    /// and how many more. Not clickable: clicks and drags pass through to the map.
    fn render_label(&self, c: &Cluster, x: f32, y: f32) -> impl IntoElement {
        let count = c.members.len();
        let d = if count > 1 { BUBBLE_PX } else { PIN_PX };
        let first = c
            .members
            .first()
            .and_then(|&i| self.machines.get(i))
            .map_or("", |m| m.name.as_str());
        let text = if count > 1 {
            format!("{first} +{}", count - 1)
        } else {
            first.to_owned()
        };
        let mut bg = theme::surface();
        bg.a = 0.85;
        div()
            .absolute()
            .left(gpui::px(x) - px(LABEL_MAX_PX / 2.0))
            .top(gpui::px(y) - px(d / 2.0 + LABEL_GAP_PX + LABEL_H_PX))
            .w(px(LABEL_MAX_PX))
            .h(px(LABEL_H_PX))
            .flex()
            .justify_center()
            .child(
                div()
                    .max_w(px(LABEL_MAX_PX))
                    .h(px(LABEL_H_PX))
                    .flex()
                    .items_center()
                    .px(px(4.))
                    .rounded(px(theme::radius::SM))
                    .bg(bg)
                    .text_size(px(theme::text::XS))
                    .text_color(theme::text())
                    .child(truncated(SharedString::from(text))),
            )
    }

    fn render_pin(
        &self,
        ci: usize,
        c: &Cluster,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let count = c.members.len();
        let d = if count > 1 { BUBBLE_PX } else { PIN_PX };
        let selected = self
            .selected
            .is_some_and(|s| c.members.iter().any(|&i| self.machines[i].id == s));
        let tip = if count == 1 {
            let m = &self.machines[c.members[0]];
            format!(
                "{}\n{}@{}\n{}",
                m.name,
                m.user,
                m.host,
                crate::status::describe(&self.state_of(c.members[0]))
            )
        } else {
            format!("{count} machines here. Click to list them.")
        };
        let members = c.members.clone();
        div()
            .id(("map-pin", ci))
            .absolute()
            .left(gpui::px(x) - px(d / 2.0))
            .top(gpui::px(y) - px(d / 2.0))
            .size(px(d))
            .rounded_full()
            .border_2()
            .border_color(if selected {
                theme::border_focus()
            } else {
                theme::bg()
            })
            .bg(theme::status(&c.state))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(theme::text::XS))
            .text_color(theme::bg())
            .cursor_pointer()
            .when(count > 1, |p| {
                p.child(SharedString::from(count.to_string()))
            })
            .tooltip(tooltip(tip))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if members.len() == 1 {
                    this.selected = Some(this.machines[members[0]].id);
                }
                this.card = Some(members.clone());
                cx.notify();
            }))
    }

    /// The card for the clicked pin or bubble: its machines with Connect, Open files, Edit
    /// and Check now.
    fn render_card(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let members = self.card.as_ref()?;
        let mut list = div().flex().flex_col().gap(px(8.));
        for (n, &i) in members.iter().take(30).enumerate() {
            let m = self.machines.get(i)?;
            let id = m.id;
            let state = self.state_of(i);
            let place = match &m.city {
                Some(city) => format!("{city}, {}", m.country_name),
                None => m.country_name.clone(),
            };
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(8.))
                                    .rounded_full()
                                    .bg(theme::status(&state)),
                            )
                            .child(
                                truncated(SharedString::from(m.name.clone()))
                                    .flex_1()
                                    .text_size(px(theme::text::MD)),
                            ),
                    )
                    .child(
                        div()
                            .min_w(px(0.))
                            .text_size(px(theme::text::SM))
                            .text_color(theme::text_muted())
                            .child(SharedString::from(format!(
                                "{}@{} \u{b7} {} \u{b7} {}",
                                m.user,
                                m.host,
                                crate::status::describe(&state),
                                place
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(button(
                                ("card-connect", n),
                                "Connect",
                                ButtonKind::Primary,
                                true,
                                cx.listener(move |_, _: &ClickEvent, _, cx| {
                                    cx.emit(MapEvent::Open(id))
                                }),
                            ))
                            .child(button(
                                ("card-files", n),
                                "Open files",
                                ButtonKind::Normal,
                                true,
                                cx.listener(move |_, _: &ClickEvent, _, cx| {
                                    cx.emit(MapEvent::OpenFiles(id))
                                }),
                            ))
                            .child(button(
                                ("card-edit", n),
                                "Edit",
                                ButtonKind::Normal,
                                true,
                                cx.listener(move |_, _: &ClickEvent, _, cx| {
                                    cx.emit(MapEvent::Edit(id))
                                }),
                            ))
                            .child(button(
                                ("card-check", n),
                                "Check now",
                                ButtonKind::Normal,
                                true,
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    crate::status::StatusService::check_now(&this.services, id, cx);
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }
        if members.len() > 30 {
            list = list.child(
                div()
                    .text_size(px(theme::text::SM))
                    .text_color(theme::text_muted())
                    .child(SharedString::from(format!(
                        "and {} more: see the list on the right",
                        members.len() - 30
                    ))),
            );
        }
        Some(
            div()
                .id("map-card")
                .absolute()
                .top(px(10.))
                .left(px(10.))
                .w(px(380.))
                .max_h(px(420.))
                .overflow_y_scroll()
                .p(px(12.))
                .rounded(px(theme::radius::LG))
                .bg(theme::surface())
                .border_1()
                .border_color(theme::border())
                .cursor_default()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(list),
        )
    }

    fn render_inventory_rows(
        &mut self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(row) = self.rows.get(ix).cloned() else {
                continue;
            };
            let base = div()
                .id(("inv-row", ix))
                .h(px(INVENTORY_ROW))
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .rounded(px(theme::radius::MD))
                .text_size(px(theme::text::MD))
                .whitespace_nowrap()
                .overflow_hidden()
                .cursor_pointer()
                .hover(|s| s.bg(theme::hover()));
            let element = match row {
                InventoryRow::Country { code, count } => {
                    let name = shellf_geo::country(code)
                        .map_or_else(|| code.as_str().to_owned(), |c| c.name.clone());
                    base.child(
                        truncated(SharedString::from(name))
                            .flex_1()
                            .text_color(theme::text()),
                    )
                    .child(
                        div()
                            .text_color(theme::text_muted())
                            .child(SharedString::from(count.to_string())),
                    )
                    .on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.fit_country(code, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            this.country_menu = Some((e.position, code));
                            cx.notify();
                        }),
                    )
                }
                InventoryRow::City { name, count } => base
                    .pl(px(22.))
                    .child(
                        truncated(SharedString::from(
                            name.unwrap_or_else(|| "Somewhere in the country".to_owned()),
                        ))
                        .flex_1()
                        .text_color(theme::text_muted()),
                    )
                    .child(
                        div()
                            .text_color(theme::text_muted())
                            .child(SharedString::from(count.to_string())),
                    ),
                InventoryRow::Machine(i) => {
                    let Some(m) = self.machines.get(i) else {
                        continue;
                    };
                    let id = m.id;
                    let selected = self.selected == Some(id);
                    base.pl(px(36.))
                        .when(selected, |d| d.bg(theme::accent_soft()))
                        .child(
                            div()
                                .flex_none()
                                .size(px(8.))
                                .rounded_full()
                                .bg(theme::status(&self.state_of(i))),
                        )
                        .child(
                            truncated(SharedString::from(m.name.clone()))
                                .flex_1()
                                .text_color(theme::text()),
                        )
                        .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                            if e.click_count() >= 2 {
                                cx.emit(MapEvent::Open(id));
                            } else {
                                this.select(i, cx);
                            }
                        }))
                }
            };
            out.push(element.into_any_element());
        }
        out
    }
}

/// Paints the visible countries: one path for plain land, one for shaded countries (those
/// with a machine placed on the country itself) and one for the borders.
fn paint_countries(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    view: View,
    size: [f32; 2],
    shaded: &HashSet<CountryCode>,
    [land, shade, border]: [gpui::Rgba; 3],
) {
    let lod = lod_for(view.zoom);
    let seen = view.visible_bounds(size);
    let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let to_px = |p: [f32; 2]| {
        let [x, y] = view.to_screen(p);
        point(gpui::px(ox + x), gpui::px(oy + y))
    };
    let mut plain: Option<Path<Pixels>> = None;
    let mut marked: Option<Path<Pixels>> = None;
    let mut lines: Option<Path<Pixels>> = None;
    let solid = (point(0., 1.), point(0., 1.), point(0., 1.));
    for country in shellf_geo::map::countries() {
        let shape = &country.lods[lod];
        let b = shape.bounds;
        if b[2] < seen[0] || b[0] > seen[2] || b[3] < seen[1] || b[1] > seen[3] {
            continue;
        }
        let is_shaded = country.code.is_some_and(|c| shaded.contains(&c));
        let screen: Vec<Point<Pixels>> = shape.points.iter().map(|p| to_px(*p)).collect();
        let Some(first) = screen.first().copied() else {
            continue;
        };
        let fill = if is_shaded { &mut marked } else { &mut plain };
        let fill = fill.get_or_insert_with(|| Path::new(first));
        for t in &shape.triangles {
            fill.push_triangle(
                (
                    screen[t[0] as usize],
                    screen[t[1] as usize],
                    screen[t[2] as usize],
                ),
                solid,
            );
        }
        let lines = lines.get_or_insert_with(|| Path::new(first));
        for ring in &shape.rings {
            let ring = &screen[ring.start as usize..ring.end as usize];
            for (i, a) in ring.iter().enumerate() {
                let b = ring[(i + 1) % ring.len()];
                let (dx, dy) = (f32::from(b.x - a.x), f32::from(b.y - a.y));
                let len = (dx * dx + dy * dy).sqrt();
                if len < 0.01 {
                    continue;
                }
                let n = point(
                    gpui::px(-dy / len * BORDER_HALF_WIDTH),
                    gpui::px(dx / len * BORDER_HALF_WIDTH),
                );
                let (a1, a2, b1, b2) = (*a + n, *a - n, b + n, b - n);
                lines.push_triangle((a1, a2, b1), solid);
                lines.push_triangle((a2, b2, b1), solid);
            }
        }
    }
    if let Some(path) = plain {
        window.paint_path(path, land);
    }
    if let Some(path) = marked {
        let mut shade = shade;
        shade.a = 0.45;
        window.paint_path(path, shade);
    }
    if let Some(path) = lines {
        window.paint_path(path, border);
    }
}

impl Render for MapView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.rows.len();
        let summary = format!("{} of {} machines", self.visible.len(), self.machines.len());
        let inventory = div()
            .flex()
            .flex_col()
            .w(gpui::relative(1. / 3.))
            .min_w(px(220.))
            .h_full()
            .bg(theme::panel())
            .border_l_1()
            .border_color(theme::border())
            .child(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .text_size(px(theme::text::SM))
                    .text_color(theme::text_muted())
                    .child(SharedString::from(summary)),
            )
            .child(
                uniform_list(
                    "map-inventory",
                    count,
                    cx.processor(|this, range, _window, cx| this.render_inventory_rows(range, cx)),
                )
                .track_scroll(self.scroll.clone())
                .flex_1()
                .px(px(4.)),
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .key_context("MapView")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::close))
            .child(self.render_filters(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .child(self.render_map(cx))
                    .child(inventory),
            )
    }
}

//! The home screen (decision 142): what the terminal area shows while no session is open.
//! The app mark, quick actions, the online/offline summary, recent saved sessions as cards
//! with their status dots, and the key shortcuts. Cards are machine data copied from the
//! vault for display; [`HomeView::wipe`] clears them on lock.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, ClickEvent, Context, EventEmitter, FontWeight, Rgba, SharedString,
    Subscription, Window, div, prelude::*,
};

use super::theme::px;

use super::icon::{Icon, icon};
use super::theme::{self, Hue, hue};
use super::widgets::{kbd, section_label};
use crate::logic::home::{Card, cards};
use crate::logic::icons::glyph;
use crate::services::Services;

/// How many session cards the home screen shows.
const CARDS: usize = 6;

/// A quick action the workspace carries out.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HomeAction {
    NewSession,
    QuickConnect,
    OpenMap,
    Themes,
    /// Import sessions from MobaXterm, OpenSSH or PuTTY (spec F10).
    Import,
}

pub struct HomeView {
    services: Rc<Services>,
    cards: Vec<Card>,
    saved: usize,
    load_generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<HomeAction> for HomeView {}

impl HomeView {
    pub fn new(services: Rc<Services>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&services.status.changed, |_, _, cx| cx.notify()),
            cx.observe(&services.vault_changed, |this, _, cx| {
                if this.services.is_unlocked() {
                    this.load(cx);
                } else {
                    this.wipe(cx);
                }
            }),
        ];
        let mut this = Self {
            services,
            cards: Vec::new(),
            saved: 0,
            load_generation: 0,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    /// Forgets the cards (on lock).
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.load_generation += 1;
        self.cards.clear();
        self.saved = 0;
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.load_generation += 1;
        let generation = self.load_generation;
        let read = self.services.read_vault(|data| cards(data, CARDS), cx);
        cx.spawn(async move |this, cx| {
            let Some((cards, saved)) = read.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if generation == this.load_generation {
                    this.cards = cards;
                    this.saved = saved;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn render_action(
        id: &'static str,
        which: Icon,
        color: Rgba,
        title: &'static str,
        keys: &'static str,
        action: HomeAction,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .flex_col()
            .gap(px(theme::space::MD))
            .w(px(160.))
            .p(px(theme::space::LG))
            .rounded(px(theme::radius::LG))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border_subtle())
            .cursor_pointer()
            .hover(|s| s.border_color(theme::border()).bg(theme::hover()))
            .active(|s| s.bg(theme::active()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.))
                    .rounded(px(theme::radius::LG))
                    .bg(Rgba { a: 0.14, ..color })
                    .child(icon(which, px(theme::height::ICON), color)),
            )
            .child(
                div()
                    .min_w(px(0.))
                    .text_size(px(theme::text::MD))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(if keys.starts_with("Ctrl") {
                div().flex().child(kbd(keys))
            } else {
                // Plain words wrap inside the card instead of running past its edge.
                div()
                    .min_w(px(0.))
                    .text_size(px(theme::text::SM))
                    .text_color(theme::text_muted())
                    .child(keys)
            })
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(action)))
    }

    fn render_card(
        &self,
        i: usize,
        card: &Card,
        now: u64,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let state = self.services.status.state(card.id);
        let dot = if state == shellf_status::State::NotChecked {
            theme::text_disabled()
        } else {
            theme::status(&state)
        };
        let color = card
            .color
            .map_or(theme::accent(), |c| gpui::rgb(c.to_u32()));
        let when = card.opened.map_or_else(
            || "saved session".to_owned(),
            |at| format!("opened {}", crate::logic::time::ago(now, at)),
        );
        let id = card.id;
        div()
            .id(("home-card", i))
            .flex()
            .gap(px(theme::space::LG))
            .items_center()
            .w(px(240.))
            .p(px(theme::space::LG))
            .rounded(px(theme::radius::LG))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border_subtle())
            .cursor_pointer()
            .hover(|s| s.border_color(color).bg(theme::hover()))
            .active(|s| s.bg(theme::active()))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(theme::radius::LG))
                    .bg(Rgba { a: 0.16, ..color })
                    .text_color(color)
                    .text_size(px(theme::text::LG))
                    .child(glyph(card.icon.as_deref())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(8.))
                                    .rounded(px(theme::radius::MD))
                                    .bg(dot),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(theme::text::MD))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(SharedString::from(card.name.clone())),
                            ),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(theme::text::XS))
                            .text_color(theme::text_muted())
                            .child(SharedString::from(card.detail.clone())),
                    )
                    .child(
                        div()
                            .text_size(px(theme::text::XS))
                            .text_color(theme::text_disabled())
                            .child(SharedString::from(when)),
                    ),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.services.open_saved(id, cx);
            }))
            .into_any_element()
    }
}

/// A key chip such as `Ctrl+Shift+K` with what it does.
fn shortcut(keys: &'static str, what: &'static str) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(theme::text::SM))
        .text_color(theme::text_muted())
        .child(kbd(keys))
        .child(what)
}

/// A count with a coloured dot ("3 online").
fn count(n: usize, label: &'static str, color: Rgba) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(div().size(px(8.)).rounded(px(theme::radius::MD)).bg(color))
        .child(SharedString::from(format!("{n} {label}")))
}

impl Render for HomeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let counts = self.services.status.counts();
        let mark = super::icon::app_mark(px(56.));
        let hero = div().flex().items_center().gap(px(18.)).child(mark).child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(28.))
                        .font_weight(FontWeight::BOLD)
                        .child(shellf_core::APP_NAME),
                )
                .child(
                    div()
                        .text_size(px(theme::text::MD))
                        .text_color(theme::text_muted())
                        .child("Your machines, one calm place. Everything stays encrypted."),
                ),
        );
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(12.))
            .child(Self::render_action(
                "home-new",
                Icon::Plus,
                hue(Hue::Green),
                "New session",
                "Ctrl+Shift+N",
                HomeAction::NewSession,
                cx,
            ))
            .child(Self::render_action(
                "home-quick",
                Icon::Zap,
                hue(Hue::Yellow),
                "Quick connect",
                "Ctrl+Shift+K",
                HomeAction::QuickConnect,
                cx,
            ))
            .child(Self::render_action(
                "home-map",
                Icon::Map,
                hue(Hue::Blue),
                "Machine map",
                "Ctrl+Shift+G",
                HomeAction::OpenMap,
                cx,
            ))
            .child(Self::render_action(
                "home-themes",
                Icon::Palette,
                hue(Hue::Magenta),
                "Themes",
                "Ctrl+Shift+T",
                HomeAction::Themes,
                cx,
            ))
            .child(Self::render_action(
                "home-import",
                Icon::Download,
                hue(Hue::Cyan),
                "Import sessions",
                "MobaXterm, OpenSSH, PuTTY",
                HomeAction::Import,
                cx,
            ));
        let checked = counts.online + counts.ping_only + counts.offline + counts.unknown;
        let summary = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(18.))
            .text_size(px(theme::text::MD))
            .text_color(theme::text())
            .child(
                div()
                    .text_color(theme::text_muted())
                    .child(SharedString::from(match self.saved {
                        1 => "1 saved session".to_owned(),
                        n => format!("{n} saved sessions"),
                    })),
            )
            .when(checked > 0, |d| {
                d.child(count(counts.online, "online", theme::success()))
                    .when(counts.ping_only > 0, |d| {
                        d.child(count(counts.ping_only, "ping only", theme::warning()))
                    })
                    .child(count(counts.offline, "offline", theme::error()))
            })
            .when(checked == 0 && self.saved > 0, |d| {
                d.child(
                    div()
                        .text_color(theme::text_disabled())
                        .child("Status checks are off (session form, Status)."),
                )
            });
        let cards: Vec<gpui::AnyElement> = self
            .cards
            .iter()
            .enumerate()
            .map(|(i, card)| self.render_card(i, card, now, cx))
            .collect();
        let recent = if cards.is_empty() {
            div()
                .text_size(px(theme::text::MD))
                .text_color(theme::text_muted())
                .child("No saved sessions yet. Press Ctrl+Shift+N to add your first machine.")
        } else {
            div().flex().flex_wrap().gap(px(12.)).children(cards)
        };
        let section = |title: &'static str| section_label(title);
        let shortcuts = div()
            .flex()
            .flex_wrap()
            .gap_x(px(18.))
            .gap_y(px(8.))
            .child(shortcut("Ctrl+Shift+S", "Sessions"))
            .child(shortcut("Ctrl+Shift+B", "SSH browser"))
            .child(shortcut("Ctrl+Shift+D", "Split right"))
            .child(shortcut("Ctrl+Shift+M", "MultiExec"))
            .child(shortcut("Ctrl+Shift+L", "Lock"));
        let column = div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .w_full()
            .max_w(px(780.))
            .child(hero)
            .child(actions)
            .child(summary)
            .child(section("RECENT SESSIONS"))
            .child(recent)
            .child(section("KEYS"))
            .child(shortcuts)
            // A one-time fade-in when the home screen appears: subtle and cheap (no loop).
            .with_animation(
                "home-fade",
                Animation::new(Duration::from_millis(350)),
                |el, delta| el.opacity(delta),
            );
        div()
            .id("home")
            .size_full()
            .flex()
            .justify_center()
            .overflow_y_scroll()
            .px(px(32.))
            .py(px(40.))
            .child(column)
    }
}

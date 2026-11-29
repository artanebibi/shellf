//! Searchable country and city choosers for the session form (spec F2: country required,
//! city optional, searched within the country). The lists ship inside the app
//! (`shellf_geo`); nothing is looked up online (hard rule 4).

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, SharedString, Subscription, Window, div, prelude::*,
};

use super::theme::px;
use shellf_core::CountryCode;

use super::text_field::{TextField, TextFieldEvent};
use super::theme;

/// How many matches the list shows.
const LIMIT: usize = 8;

/// What the picker chooses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    Country,
    /// Cities of this country.
    City(Option<CountryCode>),
}

/// One choice.
#[derive(Clone, PartialEq)]
pub struct Place {
    pub country: CountryCode,
    /// The country's or the city's name.
    pub name: String,
    /// Cities only.
    pub geonames_id: Option<u32>,
    /// Shown in the list: a city with its region.
    label: String,
}

/// The choice changed.
pub struct PlaceChanged;

pub struct PlacePicker {
    kind: PlaceKind,
    field: Entity<TextField>,
    selected: Option<Place>,
    results: Vec<Place>,
    _subscription: Subscription,
}

impl EventEmitter<PlaceChanged> for PlacePicker {}

impl PlacePicker {
    pub fn new(
        kind: PlaceKind,
        placeholder: &'static str,
        tab_index: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| TextField::new(cx, placeholder, false, tab_index));
        let subscription = cx.subscribe_in(
            &field,
            window,
            |this, _, event: &TextFieldEvent, _, cx| match event {
                TextFieldEvent::Changed => this.search(cx),
                TextFieldEvent::Submitted => {
                    // Enter takes the first match.
                    if let Some(first) = this.results.first().cloned() {
                        this.choose(first, cx);
                    }
                }
            },
        );
        Self {
            kind,
            field,
            selected: None,
            results: Vec::new(),
            _subscription: subscription,
        }
    }

    pub fn selected(&self) -> Option<&Place> {
        self.selected.as_ref()
    }

    /// Sets the country (edit mode), showing its name.
    pub fn set_country(&mut self, code: CountryCode, cx: &mut Context<Self>) {
        let name =
            shellf_geo::country(code).map_or_else(|| code.as_str().to_string(), |c| c.name.clone());
        let place = Place {
            country: code,
            label: name.clone(),
            name,
            geonames_id: None,
        };
        self.show_choice(place, cx);
    }

    /// Sets a city (edit mode).
    pub fn set_city(
        &mut self,
        country: CountryCode,
        name: String,
        geonames_id: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let place = Place {
            country,
            label: name.clone(),
            name,
            geonames_id,
        };
        self.show_choice(place, cx);
    }

    /// The city picker searches in this country; changing it clears the city.
    pub fn set_city_country(&mut self, country: Option<CountryCode>, cx: &mut Context<Self>) {
        let kind = PlaceKind::City(country);
        if self.kind != kind {
            self.kind = kind;
            if self.selected.as_ref().map(|p| Some(p.country)) != Some(country) {
                self.clear(cx);
            }
        }
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.results.clear();
        self.field.update(cx, |f, cx| f.clear(cx));
        cx.notify();
    }

    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| f.set_invalid(invalid, cx));
    }

    fn show_choice(&mut self, place: Place, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| f.set_text(&place.name, cx));
        self.selected = Some(place);
        self.results.clear();
        cx.notify();
    }

    fn choose(&mut self, place: Place, cx: &mut Context<Self>) {
        self.show_choice(place, cx);
        cx.emit(PlaceChanged);
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.field.read(cx).text().trim().to_string();
        let was_selected = self.selected.take().is_some();
        // Never build the lists on the UI thread: the form loads them in the background.
        self.results = if query.is_empty() || !shellf_geo::is_loaded() {
            Vec::new()
        } else {
            match self.kind {
                PlaceKind::Country => shellf_geo::search_countries(&query, LIMIT)
                    .into_iter()
                    .map(|c| Place {
                        country: c.code,
                        name: c.name.clone(),
                        geonames_id: None,
                        label: format!("{} ({})", c.name, c.code.as_str()),
                    })
                    .collect(),
                PlaceKind::City(None) => Vec::new(),
                PlaceKind::City(Some(country)) => {
                    let mut found: Vec<Place> = shellf_geo::search_cities(country, &query, LIMIT)
                        .into_iter()
                        .map(|c| Place {
                            country,
                            name: c.name.clone(),
                            geonames_id: Some(c.geonames_id),
                            label: if c.admin1.is_empty() {
                                c.name.clone()
                            } else {
                                format!("{}, {}", c.name, c.admin1)
                            },
                        })
                        .collect();
                    // A city that is not in the list can still be typed in.
                    if !found.iter().any(|p| p.name.eq_ignore_ascii_case(&query)) {
                        found.push(Place {
                            country,
                            name: query.clone(),
                            geonames_id: None,
                            label: format!("Use \u{201c}{query}\u{201d}"),
                        });
                    }
                    found
                }
            }
        };
        if was_selected {
            cx.emit(PlaceChanged);
        }
        cx.notify();
    }
}

impl Render for PlacePicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col();
        let typed = !self.field.read(cx).is_empty();
        if self.selected.is_none() && typed && self.results.is_empty() {
            let text = match self.kind {
                PlaceKind::City(None) => "Choose the country first.",
                _ => "Nothing found. Try fewer letters.",
            };
            list = list.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(px(theme::text::MD))
                    .text_color(theme::text_muted())
                    .child(text),
            );
        }
        for (i, place) in self.results.iter().enumerate() {
            let chosen = place.clone();
            list = list.child(
                div()
                    .id(("place", i))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(theme::radius::MD))
                    .text_size(px(theme::text::MD))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::hover()))
                    .child(SharedString::from(place.label.clone()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.choose(chosen.clone(), cx)
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(self.field.clone())
            .when(
                !self.results.is_empty() || (self.selected.is_none() && typed),
                |d| {
                    d.child(
                        list.p(px(4.))
                            .rounded(px(theme::radius::MD))
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::field_bg()),
                    )
                },
            )
    }
}

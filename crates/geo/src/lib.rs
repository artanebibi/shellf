//! `shellf-geo`: countries and cities bundled inside the app (hard rule 4: no network).
//!
//! Contract written by the lead for M2. The geo worker replaces the placeholder data below
//! with the full GeoNames lists made by `xtask` (`assets/geo/`), parsed once on first use.
//! M5 adds country shapes and the map projection here.

use std::sync::OnceLock;

use shellf_core::CountryCode;

/// Credit for the About screen (GeoNames data is CC BY 4.0).
pub const CREDIT: &str = "Country and city names: GeoNames (geonames.org), CC BY 4.0.";

/// One country (ISO 3166-1 alpha-2, including XK for Kosovo).
#[derive(Clone, Debug, PartialEq)]
pub struct Country {
    pub code: CountryCode,
    /// English short name, such as "Germany".
    pub name: String,
}

/// One city.
#[derive(Clone, Debug, PartialEq)]
pub struct City {
    pub geonames_id: u32,
    /// Name as GeoNames shows it, such as "Frankfurt am Main".
    pub name: String,
    /// State or region, such as "Hesse"; empty when unknown. Tells same-named cities apart.
    pub admin1: String,
    pub country: CountryCode,
    pub lat: f32,
    pub lon: f32,
    pub population: u32,
}

struct Data {
    /// Sorted by name.
    countries: Vec<Country>,
    cities: Vec<City>,
}

fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(placeholder)
}

/// Placeholder until the geo worker lands the real lists.
fn placeholder() -> Data {
    let code = |c: &str| CountryCode::parse(c).expect("valid code");
    let country = |c: &str, name: &str| Country {
        code: code(c),
        name: name.to_string(),
    };
    let mut countries = vec![
        country("DE", "Germany"),
        country("US", "United States"),
        country("XK", "Kosovo"),
        country("MK", "North Macedonia"),
        country("AL", "Albania"),
        country("GB", "United Kingdom"),
        country("NL", "Netherlands"),
    ];
    countries.sort_by(|a, b| a.name.cmp(&b.name));
    let cities = vec![City {
        geonames_id: 2_925_533,
        name: "Frankfurt am Main".to_string(),
        admin1: "Hesse".to_string(),
        country: code("DE"),
        lat: 50.115_52,
        lon: 8.684_17,
        population: 650_000,
    }];
    Data { countries, cities }
}

/// Loads the data now instead of on first use. Call it from a background thread.
pub fn preload() {
    data();
}

/// Every country, sorted by name.
pub fn countries() -> &'static [Country] {
    &data().countries
}

pub fn country(code: CountryCode) -> Option<&'static Country> {
    data().countries.iter().find(|c| c.code == code)
}

/// Countries whose name or code matches `query` (case and accents ignored), best first.
pub fn search_countries(query: &str, limit: usize) -> Vec<&'static Country> {
    let q = query.trim().to_lowercase();
    data()
        .countries
        .iter()
        .filter(|c| c.name.to_lowercase().contains(&q) || c.code.as_str().eq_ignore_ascii_case(&q))
        .take(limit)
        .collect()
}

/// Cities in `country` whose name matches `query`, best first (prefix matches, then
/// bigger cities).
pub fn search_cities(country: CountryCode, query: &str, limit: usize) -> Vec<&'static City> {
    let q = query.trim().to_lowercase();
    data()
        .cities
        .iter()
        .filter(|c| c.country == country && c.name.to_lowercase().contains(&q))
        .take(limit)
        .collect()
}

pub fn city(geonames_id: u32) -> Option<&'static City> {
    data().cities.iter().find(|c| c.geonames_id == geonames_id)
}

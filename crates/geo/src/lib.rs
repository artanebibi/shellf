//! `shellf-geo`: countries and cities bundled inside the app (hard rule 4: no network).
//!
//! The lists come from GeoNames (see `assets/geo/SOURCES.md`), turned into compact files by
//! `cargo run -p xtask -- geo`, compiled into the binary and parsed once on first use.
//! Country shapes and the map projection (M5) are in [`map`].

pub mod map;

use std::ops::Range;
use std::sync::OnceLock;

use shellf_core::CountryCode;

/// Credit for the About screen (GeoNames data is CC BY 4.0).
pub const CREDIT: &str = "Country and city names: GeoNames (geonames.org), CC BY 4.0.";

const COUNTRIES_TSV: &str = include_str!("../../../assets/geo/countries.tsv");
const ADMIN1_TSV: &str = include_str!("../../../assets/geo/admin1.tsv");
const CITIES_TSV: &str = include_str!("../../../assets/geo/cities.tsv");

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
    /// Sorted by folded name.
    countries: Vec<Country>,
    /// `fold(name)` for each country, same order.
    country_keys: Vec<String>,
    /// Grouped by country (code order), biggest first within a country.
    cities: Vec<City>,
    /// `fold(name)` and `fold(asciiname)` (empty when the same) for each city, same order.
    city_keys: Vec<(String, String)>,
    /// Each country's slice of `cities`, sorted by code.
    by_country: Vec<(CountryCode, Range<usize>)>,
    /// `(geonames_id, index into cities)`, sorted by id.
    by_id: Vec<(u32, usize)>,
}

static DATA: OnceLock<Data> = OnceLock::new();

fn data() -> &'static Data {
    DATA.get_or_init(parse)
}

/// True once the data is loaded, so a lookup cannot wait (for example on the UI thread).
pub fn is_loaded() -> bool {
    DATA.get().is_some()
}

/// Folds text for search: lower case, and common Latin letters with diacritics become their
/// plain letters ("Zürich" becomes "zurich", "Prishtinë" becomes "prishtine", "ß" becomes "ss").
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        match fold_char(c) {
            Some(plain) => out.push_str(plain),
            None => out.push(c),
        }
    }
    out
}

fn fold_char(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'ǎ' | 'ạ' | 'ả' | 'ấ' | 'ầ' | 'ẩ'
        | 'ẫ' | 'ậ' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'ə' | 'ẹ' | 'ẻ' | 'ẽ' | 'ế' | 'ề'
        | 'ể' | 'ễ' | 'ệ' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' | 'ḥ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' | 'ǐ' | 'ỉ' | 'ị' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ơ' | 'ǒ' | 'ọ' | 'ỏ' | 'ố' | 'ồ'
        | 'ổ' | 'ỗ' | 'ộ' | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' | 'ṣ' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ŧ' | 'ț' | 'ṭ' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ư' | 'ǔ' | 'ụ' | 'ủ' | 'ứ'
        | 'ừ' | 'ử' | 'ữ' | 'ự' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' | 'ỳ' | 'ỵ' | 'ỷ' | 'ỹ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'þ' => "th",
        _ => return None,
    })
}

/// Parses the bundled files. Lines that do not parse are skipped (tests check there are none).
fn parse() -> Data {
    let mut countries: Vec<Country> = COUNTRIES_TSV
        .lines()
        .filter_map(|line| {
            let (code, name) = line.split_once('\t')?;
            Some(Country {
                code: CountryCode::parse(code).ok()?,
                name: name.to_string(),
            })
        })
        .collect();
    countries.sort_by_cached_key(|c| (fold(&c.name), c.name.clone()));
    let country_keys = countries.iter().map(|c| fold(&c.name)).collect();

    // Region keys look like "DE.05"; the file is sorted by key.
    let mut regions: Vec<((&str, &str), &str)> = ADMIN1_TSV
        .lines()
        .filter_map(|line| {
            let (key, name) = line.split_once('\t')?;
            Some((key.split_once('.')?, name))
        })
        .collect();
    regions.sort_unstable();
    let region = |country: &str, code: &str| -> &str {
        if code.is_empty() {
            return "";
        }
        regions
            .binary_search_by(|(k, _)| (*k).cmp(&(country, code)))
            .map_or("", |i| regions[i].1)
    };

    let mut cities = Vec::with_capacity(CITIES_TSV.len() / 50);
    let mut city_keys = Vec::with_capacity(CITIES_TSV.len() / 50);
    for line in CITIES_TSV.lines() {
        let Some((city, ascii)) = parse_city(line, &region) else {
            continue;
        };
        let name_key = fold(&city.name);
        let ascii_key = if ascii.is_empty() {
            String::new()
        } else {
            let key = fold(ascii);
            if key == name_key { String::new() } else { key }
        };
        city_keys.push((name_key, ascii_key));
        cities.push(city);
    }

    let mut by_country: Vec<(CountryCode, Range<usize>)> = Vec::new();
    for (i, city) in cities.iter().enumerate() {
        match by_country.last_mut() {
            Some((code, range)) if *code == city.country => range.end = i + 1,
            _ => by_country.push((city.country, i..i + 1)),
        }
    }
    by_country.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));

    let mut by_id: Vec<(u32, usize)> = cities
        .iter()
        .enumerate()
        .map(|(i, c)| (c.geonames_id, i))
        .collect();
    by_id.sort_unstable();

    Data {
        countries,
        country_keys,
        cities,
        city_keys,
        by_country,
        by_id,
    }
}

/// One `cities.tsv` line: id, country, admin1 code, name, asciiname, lat, lon, population.
fn parse_city<'a>(
    line: &'a str,
    region: &dyn Fn(&str, &str) -> &'a str,
) -> Option<(City, &'a str)> {
    let mut f = line.split('\t');
    let geonames_id = f.next()?.parse().ok()?;
    let country_text = f.next()?;
    let country = CountryCode::parse(country_text).ok()?;
    let admin1 = region(country_text, f.next()?).to_string();
    let name = f.next()?.to_string();
    let ascii = f.next()?;
    let lat = f.next()?.parse().ok()?;
    let lon = f.next()?.parse().ok()?;
    let population = f.next()?.parse().ok()?;
    if f.next().is_some() {
        return None;
    }
    let city = City {
        geonames_id,
        name,
        admin1,
        country,
        lat,
        lon,
        population,
    };
    Some((city, ascii))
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

/// Countries whose name or code matches `query` (case and accents ignored), best first:
/// an exact code ("de"), then names that start with the query, then names that contain it.
/// An empty query gives every country in name order.
pub fn search_countries(query: &str, limit: usize) -> Vec<&'static Country> {
    let d = data();
    let q = fold(query.trim());
    let mut code = Vec::new();
    let mut prefix = Vec::new();
    let mut inside = Vec::new();
    for (c, key) in d.countries.iter().zip(&d.country_keys) {
        if c.code.as_str().eq_ignore_ascii_case(&q) {
            code.push(c);
        } else if key.starts_with(&q) {
            prefix.push(c);
        } else if key.contains(&q) {
            inside.push(c);
        }
    }
    code.into_iter()
        .chain(prefix)
        .chain(inside)
        .take(limit)
        .collect()
}

/// The cities of one country, biggest first.
pub fn cities_in(country: CountryCode) -> &'static [City] {
    let d = data();
    &d.cities[country_range(d, country)]
}

fn country_range(d: &Data, country: CountryCode) -> Range<usize> {
    d.by_country
        .binary_search_by(|(code, _)| code.as_str().cmp(country.as_str()))
        .map_or(0..0, |i| d.by_country[i].1.clone())
}

/// Cities in `country` whose name (or its plain ASCII spelling) matches `query`, case and
/// accents ignored. Names that start with the query come first, then names that contain
/// it; within each group bigger cities come first. An empty query gives the biggest cities.
pub fn search_cities(country: CountryCode, query: &str, limit: usize) -> Vec<&'static City> {
    let d = data();
    let q = fold(query.trim());
    let range = country_range(d, country);
    let mut prefix = Vec::new();
    let mut inside = Vec::new();
    for (city, (name, ascii)) in d.cities[range.clone()].iter().zip(&d.city_keys[range]) {
        if name.starts_with(&q) || (!ascii.is_empty() && ascii.starts_with(&q)) {
            prefix.push(city);
            if prefix.len() >= limit {
                break;
            }
        } else if inside.len() < limit && (name.contains(&q) || ascii.contains(&q)) {
            inside.push(city);
        }
    }
    prefix.into_iter().chain(inside).take(limit).collect()
}

pub fn city(geonames_id: u32) -> Option<&'static City> {
    let d = data();
    d.by_id
        .binary_search_by_key(&geonames_id, |(id, _)| *id)
        .ok()
        .map(|i| &d.cities[d.by_id[i].1])
}

#[cfg(test)]
mod tests;

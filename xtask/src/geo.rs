//! GeoNames dump files to the compact `assets/geo/` files read by `shellf-geo`.
//!
//! Output (UTF-8, tab-separated, one record per line, `\n` line ends, no header):
//! - `countries.tsv`: `code  name`, sorted by code.
//! - `admin1.tsv`: `CC.code  name`, only regions some kept city uses, sorted by key.
//! - `cities.tsv`: `geonames_id  CC  admin1_code  name  asciiname  lat  lon  population`,
//!   sorted by country, then population (biggest first), then id. `asciiname` is empty when
//!   it equals `name`; coordinates have at most 4 decimals (about 11 m).
//!
//! The output depends only on the input text, so re-running gives the same bytes.

use std::collections::{BTreeMap, BTreeSet};

pub const COUNTRIES_FILE: &str = "countries.tsv";
pub const ADMIN1_FILE: &str = "admin1.tsv";
pub const CITIES_FILE: &str = "cities.tsv";

/// Codes in countryInfo.txt that ISO 3166-1 has withdrawn: AN (Netherlands Antilles, split
/// 2010) and CS (Serbia and Montenegro, split 2006). No city uses them.
const WITHDRAWN: [&str; 2] = ["AN", "CS"];

pub struct Input {
    pub country_info: String,
    pub admin1: String,
    pub cities: String,
}

#[derive(Debug, PartialEq)]
pub struct Output {
    pub countries: String,
    pub admin1: String,
    pub cities: String,
    /// One line for the person running xtask.
    pub summary: String,
}

struct CityRow<'a> {
    id: u32,
    country: &'a str,
    admin1: &'a str,
    name: &'a str,
    ascii: &'a str,
    lat: String,
    lon: String,
    population: u32,
}

fn check_text(field: &str, what: &str) -> Result<(), String> {
    if field.is_empty() || field.chars().any(char::is_control) {
        return Err(format!("{what}: empty or has control characters"));
    }
    Ok(())
}

fn is_country_code(code: &str) -> bool {
    code.len() == 2 && code.bytes().all(|b| b.is_ascii_uppercase())
}

/// Formats a coordinate with at most 4 decimals and no trailing zeros.
fn fmt_coord(value: f64) -> String {
    let mut s = format!("{value:.4}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" {
        s = "0".to_string();
    }
    s
}

fn parse_coord(text: &str, limit: f64, what: &str) -> Result<String, String> {
    let v: f64 = text.parse().map_err(|_| format!("{what}: bad number"))?;
    if !v.is_finite() || v.abs() > limit {
        return Err(format!("{what}: out of range"));
    }
    Ok(fmt_coord(v))
}

pub fn generate(input: &Input) -> Result<Output, String> {
    // Countries: column 0 is the ISO code, column 4 the English short name.
    let mut countries = BTreeMap::new();
    for (n, line) in input.country_info.lines().enumerate() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let what = format!("countryInfo line {}", n + 1);
        let (Some(&code), Some(&name)) = (cols.first(), cols.get(4)) else {
            return Err(format!("{what}: too few columns"));
        };
        if !is_country_code(code) {
            return Err(format!("{what}: bad country code"));
        }
        check_text(name, &what)?;
        if WITHDRAWN.contains(&code) {
            continue;
        }
        if countries.insert(code, name).is_some() {
            return Err(format!("{what}: duplicate country code"));
        }
    }

    // Regions: `CC.code  name  asciiname  geonameid`.
    let mut regions = BTreeMap::new();
    for (n, line) in input.admin1.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let what = format!("admin1 line {}", n + 1);
        let (Some(&key), Some(&name)) = (cols.first(), cols.get(1)) else {
            return Err(format!("{what}: too few columns"));
        };
        check_text(key, &what)?;
        check_text(name, &what)?;
        regions.insert(key, name);
    }

    // Cities: see the GeoNames readme for the 19 columns.
    let mut cities = Vec::new();
    let mut ids = BTreeSet::new();
    let mut skipped = 0usize;
    for (n, line) in input.cities.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let what = format!("cities line {}", n + 1);
        if cols.len() < 15 {
            return Err(format!("{what}: too few columns"));
        }
        let id: u32 = cols[0].parse().map_err(|_| format!("{what}: bad id"))?;
        if !ids.insert(id) {
            return Err(format!("{what}: duplicate id"));
        }
        let country = cols[8];
        if !countries.contains_key(country) {
            skipped += 1;
            continue;
        }
        let (name, ascii) = (cols[1], cols[2]);
        check_text(name, &what)?;
        check_text(ascii, &what)?;
        let admin1 = cols[10];
        if admin1.chars().any(char::is_control) {
            return Err(format!("{what}: bad admin1 code"));
        }
        cities.push(CityRow {
            id,
            country,
            admin1,
            name,
            ascii: if ascii == name { "" } else { ascii },
            lat: parse_coord(cols[4], 90.0, &what)?,
            lon: parse_coord(cols[5], 180.0, &what)?,
            population: cols[14].parse().unwrap_or(0),
        });
    }
    cities.sort_by(|a, b| {
        a.country
            .cmp(b.country)
            .then(b.population.cmp(&a.population))
            .then(a.id.cmp(&b.id))
    });

    let mut out_countries = String::new();
    for (code, name) in &countries {
        out_countries.push_str(&format!("{code}\t{name}\n"));
    }

    let mut used = BTreeSet::new();
    let mut out_cities = String::new();
    for c in &cities {
        let key = format!("{}.{}", c.country, c.admin1);
        let admin1 = if regions.contains_key(key.as_str()) {
            used.insert(key);
            c.admin1
        } else {
            // Unknown region code: keep the city, show no region.
            ""
        };
        out_cities.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            c.id, c.country, admin1, c.name, c.ascii, c.lat, c.lon, c.population
        ));
    }

    let mut out_admin1 = String::new();
    for key in &used {
        out_admin1.push_str(&format!("{key}\t{}\n", regions[key.as_str()]));
    }

    let summary = format!(
        "{} countries, {} regions, {} cities ({} skipped: unknown country)",
        countries.len(),
        used.len(),
        cities.len(),
        skipped
    );
    Ok(Output {
        countries: out_countries,
        admin1: out_admin1,
        cities: out_cities,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Input {
        let country_info = "\
#ISO\tISO3\tISO-Numeric\tfips\tCountry\tCapital
XK\tXKX\t0\tKV\tKosovo\tPristina
DE\tDEU\t276\tGM\tGermany\tBerlin
CS\tSCG\t891\tYI\tSerbia and Montenegro\tBelgrade
"
        .to_string();
        let admin1 = "\
DE.05\tHesse\tHesse\t2905330
DE.16\tBerlin\tBerlin\t2950157
DE.99\tUnused\tUnused\t1
"
        .to_string();
        let row = |id: &str,
                   name: &str,
                   ascii: &str,
                   lat: &str,
                   lon: &str,
                   cc: &str,
                   a1: &str,
                   pop: &str| {
            format!(
                "{id}\t{name}\t{ascii}\talt1,alt2\t{lat}\t{lon}\tP\tPPL\t{cc}\t\t{a1}\t\t\t\t{pop}\t\t100\tEurope/Berlin\t2024-01-01\n"
            )
        };
        let cities = [
            row(
                "2925533",
                "Frankfurt am Main",
                "Frankfurt am Main",
                "50.11552",
                "8.68417",
                "DE",
                "05",
                "650000",
            ),
            row(
                "2950159", "Berlin", "Berlin", "52.52437", "13.41053", "DE", "16", "3426354",
            ),
            row(
                "786714",
                "Prishtinë",
                "Prishtine",
                "42.67272",
                "21.16688",
                "XK",
                "10097360",
                "550000",
            ),
            row("1", "Nowhere", "Nowhere", "-0.00001", "0", "ZZ", "01", "5"),
        ]
        .concat();
        Input {
            country_info,
            admin1,
            cities,
        }
    }

    #[test]
    fn generates_expected_files() {
        let out = generate(&fixture()).expect("fixture is valid");
        assert_eq!(out.countries, "DE\tGermany\nXK\tKosovo\n");
        assert_eq!(out.admin1, "DE.05\tHesse\nDE.16\tBerlin\n");
        assert_eq!(
            out.cities,
            "2950159\tDE\t16\tBerlin\t\t52.5244\t13.4105\t3426354\n\
             2925533\tDE\t05\tFrankfurt am Main\t\t50.1155\t8.6842\t650000\n\
             786714\tXK\t\tPrishtinë\tPrishtine\t42.6727\t21.1669\t550000\n"
        );
        assert!(out.summary.contains("1 skipped"));
    }

    #[test]
    fn rerun_gives_same_bytes() {
        assert_eq!(generate(&fixture()), generate(&fixture()));
    }

    #[test]
    fn coordinates_are_trimmed() {
        assert_eq!(fmt_coord(8.68), "8.68");
        assert_eq!(fmt_coord(-0.00001), "0");
        assert_eq!(fmt_coord(10.0), "10");
        assert_eq!(fmt_coord(-33.86786), "-33.8679");
    }

    #[test]
    fn rejects_bad_input() {
        let mut input = fixture();
        input.cities.push_str("x\tBad\n");
        assert!(generate(&input).is_err());
        let mut input = fixture();
        input.cities = input.cities.replace("52.52437", "95");
        assert!(generate(&input).is_err());
    }
}

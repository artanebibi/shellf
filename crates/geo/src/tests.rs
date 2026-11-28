use std::collections::HashSet;
use std::time::Instant;

use super::*;

fn cc(code: &str) -> CountryCode {
    CountryCode::parse(code).expect("valid code")
}

fn names(cities: &[&City]) -> Vec<String> {
    cities.iter().map(|c| c.name.clone()).collect()
}

#[test]
fn every_line_parses() {
    let d = data();
    assert_eq!(d.countries.len(), COUNTRIES_TSV.lines().count());
    assert_eq!(d.cities.len(), CITIES_TSV.lines().count());
    assert_eq!(d.city_keys.len(), d.cities.len());
}

#[test]
fn countries_are_complete_and_unique() {
    let all = countries();
    assert!(all.len() >= 245, "only {} countries", all.len());
    let codes: HashSet<_> = all.iter().map(|c| c.code).collect();
    assert_eq!(codes.len(), all.len());
    assert_eq!(country(cc("XK")).map(|c| c.name.as_str()), Some("Kosovo"));
    assert_eq!(country(cc("DE")).map(|c| c.name.as_str()), Some("Germany"));
    assert!(country(cc("AN")).is_none(), "withdrawn codes are dropped");
    assert!(all.iter().all(|c| !c.name.is_empty()));
}

#[test]
fn countries_are_sorted_by_name() {
    let keys: Vec<String> = countries().iter().map(|c| fold(&c.name)).collect();
    assert!(keys.windows(2).all(|w| w[0] <= w[1]));
}

#[test]
fn cities_are_sane() {
    let d = data();
    assert!(d.cities.len() > 20_000);
    let ids: HashSet<_> = d.cities.iter().map(|c| c.geonames_id).collect();
    assert_eq!(ids.len(), d.cities.len(), "ids are unique");
    let codes: HashSet<_> = countries().iter().map(|c| c.code).collect();
    for c in &d.cities {
        assert!(
            codes.contains(&c.country),
            "city {} has an unknown country",
            c.geonames_id
        );
        assert!((-90.0..=90.0).contains(&c.lat) && (-180.0..=180.0).contains(&c.lon));
        assert!(!c.name.is_empty());
    }
    let with_region = d.cities.iter().filter(|c| !c.admin1.is_empty()).count();
    assert!(
        with_region * 100 / d.cities.len() >= 95,
        "most cities have a region"
    );
}

#[test]
fn cities_are_grouped_and_biggest_first() {
    let d = data();
    let total: usize = d.by_country.iter().map(|(_, r)| r.len()).sum();
    assert_eq!(total, d.cities.len());
    for (code, _) in &d.by_country {
        let list = cities_in(*code);
        assert!(list.iter().all(|c| c.country == *code));
        assert!(list.windows(2).all(|w| w[0].population >= w[1].population));
    }
}

#[test]
fn city_by_id() {
    let f = city(2_925_533).expect("Frankfurt");
    assert_eq!(f.name, "Frankfurt am Main");
    assert_eq!(f.admin1, "Hesse");
    assert_eq!(f.country, cc("DE"));
    assert!((f.lat - 50.1155).abs() < 0.001 && (f.lon - 8.6842).abs() < 0.001);
    assert!(city(0).is_none());
}

#[test]
fn fold_ignores_case_and_accents() {
    assert_eq!(fold("Zürich"), "zurich");
    assert_eq!(fold("Prishtinë"), "prishtine");
    assert_eq!(fold("ÅLAND"), "aland");
    assert_eq!(fold("Straße"), "strasse");
    assert_eq!(fold("Łódź"), "lodz");
    assert_eq!(fold("São Paulo"), "sao paulo");
    assert_eq!(fold("Malmö Kraków Bucureşti"), "malmo krakow bucuresti");
}

#[test]
fn country_search_ranking() {
    let first = |q: &str| search_countries(q, 10).first().map(|c| c.code);
    assert_eq!(first("de"), Some(cc("DE")), "exact code first");
    assert_eq!(first("XK"), Some(cc("XK")));
    assert_eq!(first("kos"), Some(cc("XK")));
    assert_eq!(first("GERM"), Some(cc("DE")));
    assert_eq!(first("aland"), Some(cc("AX")), "accents ignored");
    // Prefix before substring: "ger" finds Germany before Algeria and Niger.
    let ger = search_countries("ger", 10);
    let pos = |code: &str| ger.iter().position(|c| c.code == cc(code));
    assert!(pos("DE") < pos("DZ") && pos("DE") < pos("NE"));
    assert!(pos("DZ").is_some() && pos("NE").is_some());
    assert_eq!(search_countries("", 3).len(), 3);
    assert_eq!(search_countries("xyzzy", 10).len(), 0);
}

#[test]
fn city_search_accents() {
    let ch = search_cities(cc("CH"), "zurich", 5);
    assert_eq!(ch.first().map(|c| c.name.as_str()), Some("Zürich"));
    assert_eq!(names(&search_cities(cc("CH"), "ZÜRICH", 1)), ["Zürich"]);
    assert_eq!(
        names(&search_cities(cc("CH"), "zuerich", 1)),
        ["Zürich"],
        "asciiname"
    );
    // GeoNames spells it "Pristina" (no accent); "prishtinë" folds like any query.
    assert_eq!(names(&search_cities(cc("XK"), "PRIŠTINA", 1)), ["Pristina"]);
    assert_eq!(
        names(&search_cities(cc("DE"), "dusseldorf", 1)),
        ["Düsseldorf"]
    );
}

#[test]
fn city_search_ranking() {
    let de = search_cities(cc("DE"), "frankfurt", 10);
    assert_eq!(
        de.first().map(|c| c.name.as_str()),
        Some("Frankfurt am Main")
    );
    assert!(
        de.iter().any(|c| c.name.contains("Oder")),
        "Frankfurt (Oder) too"
    );
    // Prefix matches come before substring matches; each group is biggest first.
    let berg = search_cities(cc("DE"), "berg", 50);
    let split = berg
        .iter()
        .position(|c| !fold(&c.name).starts_with("berg"))
        .expect("some names only contain \"berg\"");
    assert!(split > 0, "some names start with \"berg\"");
    let (prefix, inside) = berg.split_at(split);
    assert!(inside.iter().all(|c| !fold(&c.name).starts_with("berg")));
    for group in [prefix, inside] {
        assert!(group.windows(2).all(|w| w[0].population >= w[1].population));
    }
    // Same-named cities are told apart by region.
    let us = search_cities(cc("US"), "springfield", 20);
    let exact: Vec<_> = us.iter().filter(|c| c.name == "Springfield").collect();
    let regions: HashSet<_> = exact.iter().map(|c| c.admin1.as_str()).collect();
    assert!(regions.len() >= 5 && regions.contains("Illinois"));
}

#[test]
fn city_search_limits() {
    assert_eq!(search_cities(cc("US"), "a", 7).len(), 7);
    assert_eq!(search_cities(cc("US"), "", 3).len(), 3);
    assert_eq!(search_cities(cc("US"), "", 0).len(), 0);
    assert!(search_cities(cc("ZZ"), "", 10).is_empty());
    assert!(search_cities(cc("DE"), "xyzzyq", 10).is_empty());
}

#[test]
fn size_budget() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/geo");
    let total: u64 = std::fs::read_dir(&dir)
        .expect("assets/geo exists")
        .map(|e| e.expect("entry").metadata().expect("metadata").len())
        .sum();
    assert!(
        total <= 3_000_000,
        "assets/geo is {total} bytes, budget 3 MB"
    );
}

/// Timing, run with `cargo test --release -p shellf-geo -- --ignored --nocapture`.
#[test]
#[ignore = "timing; run in a release build"]
fn timing() {
    let start = Instant::now();
    let parsed = parse();
    let parse_time = start.elapsed();
    std::hint::black_box(&parsed);
    preload();
    let queries = ["fra", "köl", "berlin", "s", "ober", "xyz"];
    let start = Instant::now();
    let rounds = 100;
    for _ in 0..rounds {
        for q in queries {
            std::hint::black_box(search_cities(cc("DE"), q, 20));
        }
    }
    let de = start.elapsed() / (rounds * queries.len() as u32);
    let start = Instant::now();
    for _ in 0..rounds {
        std::hint::black_box(search_cities(cc("US"), "an", 20));
    }
    let us = start.elapsed() / rounds;
    println!("parse: {parse_time:?}; city search DE avg {de:?}; US \"an\" avg {us:?}");
}

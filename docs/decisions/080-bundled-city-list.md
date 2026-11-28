# 080: Bundled cities are GeoNames cities15000, in plain tab-separated files

- **Context:** the location picker needs countries and cities offline (hard rule 4); `assets/geo/` may use at most 3 MB, because the whole map data budget is 10 MB and M5 adds country borders.
- **Decision:** ship GeoNames `cities15000` (34,251 cities with 15,000+ people), trimmed by `xtask geo` to id, country, region, name, ASCII name, coordinates (4 decimals) and population: 1.7 MB in three UTF-8 TSV files compiled into the binary and parsed once on first use. `cities5000` (about 68,000 cities) would need about 3.4 MB and break the budget. Withdrawn codes AN and CS are dropped. Search folds case and common Latin diacritics (`shellf_geo::fold`).
- **Why:** 15,000+ covers every place a server is likely to sit; city is optional, so a smaller town can use its nearest city or a custom place. Plain text stays diffable and reviewable, parses in about 20–35 ms (under the 50 ms target) and needs no dependency.

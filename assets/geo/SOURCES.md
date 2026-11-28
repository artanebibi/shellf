# Country and city data

## Source

- Publisher: GeoNames, <https://www.geonames.org/>
- Files, downloaded on 28 Nov 2026 from <https://download.geonames.org/export/dump/>:
  - `countryInfo.txt`
  - `admin1CodesASCII.txt`
  - `cities15000.zip` (`cities15000.txt`: every city with at least 15,000 people)
- Licence: Creative Commons Attribution 4.0 (CC BY 4.0),
  <https://creativecommons.org/licenses/by/4.0/>
- Attribution (shown on the About screen, `shellf_geo::CREDIT`):
  "Country and city names: GeoNames (geonames.org), CC BY 4.0."

## How the files here are made

Dev-time only; the app never downloads anything (hard rule 4).

```sh
scripts/fetch-geo-data.sh /some/empty/dir
cargo run -p xtask -- geo /some/empty/dir
```

`xtask` (see `xtask/src/geo.rs`) changes the data like this:

- `countries.tsv` (`code`, `name`): ISO code and English short name from `countryInfo.txt`,
  sorted by code. The withdrawn codes AN (Netherlands Antilles) and CS (Serbia and Montenegro)
  are dropped; XK (Kosovo) stays. 250 countries.
- `admin1.tsv` (`CC.code`, `name`): state or region names from `admin1CodesASCII.txt`
  (the UTF-8 name column), only those that some kept city uses, sorted by key.
- `cities.tsv` (`geonames_id`, `country`, `admin1_code`, `name`, `asciiname`, `lat`, `lon`,
  `population`): from `cities15000.txt`; all other columns (alternate names, feature codes,
  time zone, elevation and so on) are dropped. `asciiname` is left empty when it equals
  `name`. Coordinates are rounded to 4 decimals (about 11 m). A region code with no entry in
  `admin1CodesASCII.txt` is left empty. Sorted by country, then population (biggest first),
  then id. 34,251 cities.

All files are UTF-8, tab-separated, one record per line, `\n` line ends, no header. Re-running
`xtask` on the same downloads gives the same bytes. Total size about 1.7 MB (budget 3 MB,
decision 080).

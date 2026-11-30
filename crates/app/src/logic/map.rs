//! The machine map's logic (spec F13): where each machine's pin goes, filters, clusters,
//! the inventory list and the zoom/pan view. Pure, so it is tested on any system.
//!
//! Everything here is machine data in memory only: the view wipes it on lock.

use std::collections::{BTreeMap, HashMap};

use shellf_core::{CountryCode, FolderId, SessionId, VaultData};
use shellf_status::State;
use zeroize::Zeroize;

/// One machine as the map shows it.
#[derive(Clone, Zeroize)]
pub struct MapMachine {
    #[zeroize(skip)]
    pub id: SessionId,
    #[zeroize(skip)]
    pub folder: Option<FolderId>,
    pub name: String,
    pub host: String,
    pub user: String,
    pub country: CountryCode,
    pub country_name: String,
    /// `None`: placed somewhere in the country (see [`spread_point`]).
    pub city: Option<String>,
    /// Map units (see `shellf_geo::map`).
    pub pos: [f32; 2],
    /// Name, host, user, tags, country and city, folded, for the search.
    haystack: String,
}

impl MapMachine {
    pub fn matches(&self, folded_query: &str) -> bool {
        folded_query
            .split_whitespace()
            .all(|word| self.haystack.contains(word))
    }
}

/// Copies what the map needs out of the vault (run on a background thread).
pub fn machines(data: &VaultData) -> Vec<MapMachine> {
    let mut areas = HashMap::new();
    data.sessions
        .iter()
        .map(|s| {
            let loc = &s.location;
            let country_name = shellf_geo::country(loc.country)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| loc.country.as_str().to_owned());
            let city_pos = loc
                .coordinates
                .map(|c| shellf_geo::map::project(c.lat, c.lon))
                .or_else(|| {
                    let city = shellf_geo::city(loc.geonames_id?)?;
                    Some(shellf_geo::map::project(
                        f64::from(city.lat),
                        f64::from(city.lon),
                    ))
                });
            let city = city_pos.and(loc.city.clone().filter(|c| !c.trim().is_empty()));
            let pos = city_pos.unwrap_or_else(|| {
                let area = areas
                    .entry(loc.country)
                    .or_insert_with(|| Landmass::of(loc.country));
                match area {
                    Some(area) => area.point(s.id.0.as_u128()),
                    None => country_point(loc.country),
                }
            });
            let mut haystack = String::new();
            for part in [&s.name, &s.host, &s.user, &country_name]
                .into_iter()
                .chain(s.tags.iter())
                .chain(city.iter())
            {
                haystack.push_str(&shellf_geo::fold(part));
                haystack.push('\n');
            }
            MapMachine {
                id: s.id,
                folder: s.folder,
                name: s.name.clone(),
                host: s.host.clone(),
                user: s.user.clone(),
                country: loc.country,
                country_name,
                city: city.or_else(|| city_pos.map(|_| "Custom place".to_owned())),
                pos,
                haystack,
            }
        })
        .collect()
}

/// A country's main landmass (its largest connected piece of land, so a machine never
/// lands on a far-off island or territory), as triangles for picking a spot in it.
/// Decision 191: a machine placed only by country gets a spot spread over this area.
struct Landmass {
    triangles: Vec<[[f32; 2]; 3]>,
    /// Running total of the triangles' areas.
    cumulative: Vec<f32>,
}

impl Landmass {
    fn of(code: CountryCode) -> Option<Self> {
        let shape = &shellf_geo::map::country(code)?.lods[shellf_geo::map::LODS - 1];
        let n = shape.points.len();
        // Union-find over points: triangles sharing a point belong to one piece of land.
        let mut parent: Vec<u32> = (0..n as u32).collect();
        fn root(parent: &mut [u32], mut i: u32) -> u32 {
            while parent[i as usize] != i {
                let up = parent[parent[i as usize] as usize];
                parent[i as usize] = up;
                i = up;
            }
            i
        }
        for t in &shape.triangles {
            if t.iter().any(|&i| i as usize >= n) {
                continue;
            }
            let a = root(&mut parent, t[0]);
            for &other in &t[1..] {
                let b = root(&mut parent, other);
                parent[b as usize] = a;
            }
        }
        let tri = |t: &[u32; 3]| t.map(|i| shape.points[i as usize]);
        let mut piece_area: HashMap<u32, f32> = HashMap::new();
        for t in shape
            .triangles
            .iter()
            .filter(|t| t.iter().all(|&i| (i as usize) < n))
        {
            *piece_area.entry(root(&mut parent, t[0])).or_default() += area(tri(t));
        }
        let (&main, _) = piece_area
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0)))?;
        let mut triangles = Vec::new();
        let mut cumulative = Vec::new();
        let mut total = 0.0;
        for t in shape
            .triangles
            .iter()
            .filter(|t| t.iter().all(|&i| (i as usize) < n))
        {
            if root(&mut parent, t[0]) != main {
                continue;
            }
            let corners = tri(t);
            let a = area(corners);
            if a <= 0.0 {
                continue;
            }
            total += a;
            triangles.push(corners);
            cumulative.push(total);
        }
        (total > 0.0).then_some(Self {
            triangles,
            cumulative,
        })
    }

    /// A spot spread evenly over the land, the same every time for the same `seed`.
    fn point(&self, seed: u128) -> [f32; 2] {
        let mut state = (seed as u64) ^ ((seed >> 64) as u64);
        let mut next = || {
            // splitmix64: turns the session id into well-mixed numbers in [0, 1).
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
        };
        let total = self.cumulative.last().copied().unwrap_or(0.0);
        let pick = next() * total;
        let at = self
            .cumulative
            .partition_point(|&c| c <= pick)
            .min(self.triangles.len() - 1);
        let [a, b, c] = self.triangles[at];
        // Uniform in the triangle: fold the unit square onto it.
        let (mut u, mut v) = (next(), next());
        if u + v > 1.0 {
            (u, v) = (1.0 - u, 1.0 - v);
        }
        [
            a[0] + u * (b[0] - a[0]) + v * (c[0] - a[0]),
            a[1] + u * (b[1] - a[1]) + v * (c[1] - a[1]),
        ]
    }
}

fn area([a, b, c]: [[f32; 2]; 3]) -> f32 {
    ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
}

/// The country under a point (map units), from the detailed shapes. `None` over the sea
/// or a shape with no ISO code.
pub fn country_at(p: [f32; 2]) -> Option<CountryCode> {
    let inside = |[a, b, c]: [[f32; 2]; 3]| {
        let side = |u: [f32; 2], v: [f32; 2]| {
            (v[0] - u[0]) * (p[1] - u[1]) - (v[1] - u[1]) * (p[0] - u[0])
        };
        let (d1, d2, d3) = (side(a, b), side(b, c), side(c, a));
        let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
        let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
        !(neg && pos)
    };
    // Smallest first, so an enclave wins over the country around it.
    shellf_geo::map::countries().iter().rev().find_map(|c| {
        let shape = &c.lods[shellf_geo::map::LODS - 1];
        let b = shape.bounds;
        if p[0] < b[0] || p[0] > b[2] || p[1] < b[1] || p[1] > b[3] {
            return None;
        }
        let n = shape.points.len();
        shape
            .triangles
            .iter()
            .filter(|t| t.iter().all(|&i| (i as usize) < n))
            .any(|t| inside(t.map(|i| shape.points[i as usize])))
            .then_some(c.code)
            .flatten()
    })
}

/// The visible machines in `country`, for "Ping all".
pub fn machines_in(
    machines: &[MapMachine],
    visible: &[usize],
    country: CountryCode,
) -> Vec<SessionId> {
    visible
        .iter()
        .filter_map(|&i| machines.get(i))
        .filter(|m| m.country == country)
        .map(|m| m.id)
        .collect()
}

/// A country's label point, or its biggest city for the few countries with no shape.
fn country_point(code: CountryCode) -> [f32; 2] {
    if let Some(c) = shellf_geo::map::country(code) {
        return c.label;
    }
    match shellf_geo::cities_in(code).first() {
        Some(city) => shellf_geo::map::project(f64::from(city.lat), f64::from(city.lon)),
        None => shellf_geo::map::project(0.0, 0.0),
    }
}

/// The status filter above the map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusFilter {
    #[default]
    All,
    Online,
    PingOnly,
    Offline,
    /// Not checked, checking or behind a jump host.
    Unknown,
}

impl StatusFilter {
    pub const ALL: [(Self, &'static str); 5] = [
        (Self::All, "All"),
        (Self::Online, "Online"),
        (Self::PingOnly, "Ping only"),
        (Self::Offline, "Offline"),
        (Self::Unknown, "Unknown"),
    ];

    fn accepts(self, state: State) -> bool {
        match self {
            Self::All => true,
            Self::Online => matches!(state, State::Online { .. }),
            Self::PingOnly => matches!(state, State::PingOnly { .. }),
            Self::Offline => matches!(state, State::Offline { .. }),
            Self::Unknown => matches!(
                state,
                State::NotChecked | State::Checking | State::BehindJump
            ),
        }
    }
}

/// The filters (spec F13: folder, tag, status, search; tags are matched by the search).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    /// Already folded with `shellf_geo::fold`.
    pub query: String,
    /// `Some(folder)`: that folder and its subfolders.
    pub folder: Option<FolderId>,
    pub status: StatusFilter,
}

/// Indices of the machines that pass the filter. `folder_of` gives a folder's parent.
pub fn visible(
    machines: &[MapMachine],
    filter: &Filter,
    states: &HashMap<SessionId, State>,
    parent_of: impl Fn(FolderId) -> Option<FolderId>,
) -> Vec<usize> {
    let in_folder = |mut f: Option<FolderId>| {
        let Some(wanted) = filter.folder else {
            return true;
        };
        for _ in 0..64 {
            match f {
                Some(id) if id == wanted => return true,
                Some(id) => f = parent_of(id),
                None => return false,
            }
        }
        false
    };
    machines
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            let state = states.get(&m.id).copied().unwrap_or(State::NotChecked);
            filter.status.accepts(state) && in_folder(m.folder) && m.matches(&filter.query)
        })
        .map(|(i, _)| i)
        .collect()
}

/// How bad a state is, for the colour of a bubble holding several machines.
pub fn severity(state: State) -> u8 {
    match state {
        State::NotChecked => 0,
        State::Checking | State::BehindJump => 1,
        State::Online { .. } => 2,
        State::PingOnly { .. } => 3,
        State::Offline { .. } => 4,
    }
}

/// One pin or bubble.
#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    /// Map units: the mean of its machines.
    pub pos: [f32; 2],
    /// Indices into the machine list.
    pub members: Vec<usize>,
    /// The worst member state (see [`severity`]).
    pub state: State,
}

/// Groups machines whose pins would be closer than about `cell_px` on screen at `zoom`
/// (pixels per map unit). The grid is fixed in map units, so panning does not change the
/// result: recompute only on zoom, filter or status changes.
pub fn cluster(
    machines: &[MapMachine],
    visible: &[usize],
    states: &HashMap<SessionId, State>,
    zoom: f32,
    cell_px: f32,
) -> Vec<Cluster> {
    let cell = (cell_px / zoom.max(1e-6)).max(1e-7);
    let mut cells: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
    for &i in visible {
        let [x, y] = machines[i].pos;
        let key = ((x / cell).floor() as i64, (y / cell).floor() as i64);
        cells.entry(key).or_default().push(i);
    }
    cells
        .into_values()
        .map(|members| {
            let n = members.len() as f32;
            let (sx, sy) = members.iter().fold((0.0, 0.0), |(sx, sy), &i| {
                (sx + machines[i].pos[0], sy + machines[i].pos[1])
            });
            let state = members
                .iter()
                .map(|&i| {
                    states
                        .get(&machines[i].id)
                        .copied()
                        .unwrap_or(State::NotChecked)
                })
                .max_by_key(|s| severity(*s))
                .unwrap_or(State::NotChecked);
            Cluster {
                pos: [sx / n, sy / n],
                members,
                state,
            }
        })
        .collect()
}

/// Countries to shade: those with a visible machine placed on the country itself.
pub fn shaded(machines: &[MapMachine], visible: &[usize]) -> Vec<CountryCode> {
    let mut codes: Vec<CountryCode> = visible
        .iter()
        .filter(|&&i| machines[i].city.is_none())
        .map(|&i| machines[i].country)
        .collect();
    codes.sort();
    codes.dedup();
    codes
}

/// One row of the inventory list beside the map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InventoryRow {
    Country {
        code: CountryCode,
        count: usize,
    },
    /// `None`: machines placed on the country only.
    City {
        name: Option<String>,
        count: usize,
    },
    Machine(usize),
}

/// Country → city → machines, with counts, sorted by name.
pub fn inventory(machines: &[MapMachine], visible: &[usize]) -> Vec<InventoryRow> {
    let mut tree: BTreeMap<(String, CountryCode), BTreeMap<Option<String>, Vec<usize>>> =
        BTreeMap::new();
    for &i in visible {
        let m = &machines[i];
        tree.entry((shellf_geo::fold(&m.country_name), m.country))
            .or_default()
            .entry(m.city.clone())
            .or_default()
            .push(i);
    }
    let mut rows = Vec::new();
    for ((_, code), cities) in tree {
        rows.push(InventoryRow::Country {
            code,
            count: cities.values().map(Vec::len).sum(),
        });
        for (name, mut list) in cities {
            list.sort_by_cached_key(|&i| shellf_geo::fold(&machines[i].name));
            rows.push(InventoryRow::City {
                name,
                count: list.len(),
            });
            rows.extend(list.into_iter().map(InventoryRow::Machine));
        }
    }
    rows
}

/// Zoom and pan: screen = offset + map · zoom (pixels, relative to the map's corner).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f32,
    pub offset: [f32; 2],
}

/// Zoom limits, in multiples of "the whole world fits".
const MAX_ZOOM_FACTOR: f32 = 400.0;

impl View {
    pub fn to_screen(self, p: [f32; 2]) -> [f32; 2] {
        [
            self.offset[0] + p[0] * self.zoom,
            self.offset[1] + p[1] * self.zoom,
        ]
    }

    pub fn to_map(self, s: [f32; 2]) -> [f32; 2] {
        [
            (s[0] - self.offset[0]) / self.zoom,
            (s[1] - self.offset[1]) / self.zoom,
        ]
    }

    /// The zoom at which the whole world fits `size`.
    pub fn world_zoom(size: [f32; 2]) -> f32 {
        (size[0])
            .min(size[1] / shellf_geo::map::MAP_HEIGHT)
            .max(1.0)
    }

    /// Shows the map-unit rectangle `[min_x, min_y, max_x, max_y]` centred in `size`, with
    /// a margin, never closer than `min_extent` map units across.
    pub fn fit(bounds: [f32; 4], size: [f32; 2], min_extent: f32) -> Self {
        let w = (bounds[2] - bounds[0]).max(min_extent);
        let h = (bounds[3] - bounds[1]).max(min_extent);
        let world = Self::world_zoom(size);
        let zoom = ((size[0] / w).min(size[1] / h) * 0.85).clamp(world, world * MAX_ZOOM_FACTOR);
        let centre = [(bounds[0] + bounds[2]) / 2.0, (bounds[1] + bounds[3]) / 2.0];
        let mut view = Self {
            zoom,
            offset: [
                size[0] / 2.0 - centre[0] * zoom,
                size[1] / 2.0 - centre[1] * zoom,
            ],
        };
        view.clamp(size);
        view
    }

    /// Zooms by `factor` keeping the map point under `at` (screen) in place.
    pub fn zoom_at(&mut self, at: [f32; 2], factor: f32, size: [f32; 2]) {
        let world = Self::world_zoom(size);
        let before = self.to_map(at);
        self.zoom = (self.zoom * factor).clamp(world, world * MAX_ZOOM_FACTOR);
        self.offset = [at[0] - before[0] * self.zoom, at[1] - before[1] * self.zoom];
        self.clamp(size);
    }

    pub fn pan(&mut self, delta: [f32; 2], size: [f32; 2]) {
        self.offset[0] += delta[0];
        self.offset[1] += delta[1];
        self.clamp(size);
    }

    /// Keeps the world on screen: centred along an axis where it is smaller than the view.
    pub fn clamp(&mut self, size: [f32; 2]) {
        let extent = [self.zoom, self.zoom * shellf_geo::map::MAP_HEIGHT];
        for axis in 0..2 {
            self.offset[axis] = if extent[axis] <= size[axis] {
                (size[axis] - extent[axis]) / 2.0
            } else {
                self.offset[axis].clamp(size[axis] - extent[axis], 0.0)
            };
        }
    }

    /// The visible rectangle in map units.
    pub fn visible_bounds(self, size: [f32; 2]) -> [f32; 4] {
        let a = self.to_map([0.0, 0.0]);
        let b = self.to_map(size);
        [a[0], a[1], b[0], b[1]]
    }
}

/// The level of detail for a zoom (pixels per map unit).
pub fn lod_for(zoom: f32) -> usize {
    // LOD 0 is simplified at 0.12°: fine while a degree is under about 6 pixels.
    if zoom / 360.0 < 6.0 {
        0
    } else {
        shellf_geo::map::LODS - 1
    }
}

/// The bounds of the given machines' pins, or `None` when there are none.
pub fn pin_bounds(machines: &[MapMachine], visible: &[usize]) -> Option<[f32; 4]> {
    visible.iter().map(|&i| machines[i].pos).fold(None, |b, p| {
        let [a, c, d, e] = b.unwrap_or([p[0], p[1], p[0], p[1]]);
        Some([a.min(p[0]), c.min(p[1]), d.max(p[0]), e.max(p[1])])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use shellf_core::{Auth, Coordinates, Folder, Location, Session};
    use std::time::Duration;

    fn code(c: &str) -> CountryCode {
        CountryCode::parse(c).expect("code")
    }

    fn session(name: &str, country: &str, city: Option<&str>) -> Session {
        let mut location = Location::country(code(country));
        if let Some(name) = city {
            let found = shellf_geo::search_cities(code(country), name, 1);
            let city = found.first().expect("city");
            location.city = Some(city.name.clone());
            location.geonames_id = Some(city.geonames_id);
        }
        Session::new(
            name,
            format!("{name}.example"),
            "root",
            location,
            Auth::Agent,
        )
    }

    fn sample() -> (VaultData, Vec<MapMachine>) {
        let folder = Folder::new("Prod", None);
        let mut a = session("berlin-1", "DE", Some("Berlin"));
        a.folder = Some(folder.id);
        a.tags = vec!["web".into()];
        let b = session("berlin-2", "DE", Some("Berlin"));
        let c = session("de-any", "DE", None);
        let d = session("paris", "FR", Some("Paris"));
        let mut e = session("custom", "US", None);
        e.location.city = Some("Cabin".into());
        e.location.coordinates = Some(Coordinates {
            lat: 40.0,
            lon: -100.0,
        });
        let data = VaultData {
            folders: vec![folder],
            sessions: vec![a, b, c, d, e],
            ..VaultData::default()
        };
        let m = machines(&data);
        (data, m)
    }

    #[test]
    fn placement() {
        let (data, m) = sample();
        assert_eq!(m[0].city.as_deref(), Some("Berlin"));
        assert_eq!(m[0].pos, m[1].pos);
        assert_eq!(m[2].city, None);
        // Somewhere in Germany, the same spot every time.
        let (lat, lon) = shellf_geo::map::unproject(m[2].pos);
        assert!((47.0..55.5).contains(&lat) && (5.5..15.5).contains(&lon));
        assert_eq!(machines(&data)[2].pos, m[2].pos);
        assert_eq!(m[4].city.as_deref(), Some("Cabin"));
        assert_eq!(m[4].pos, shellf_geo::map::project(40.0, -100.0));
        assert_eq!(m[2].country_name, "Germany");
    }

    #[test]
    fn country_only_machines_spread_over_the_mainland() {
        let data = VaultData {
            sessions: (0..200)
                .map(|i| session(&format!("fr-{i}"), "FR", None))
                .collect(),
            ..VaultData::default()
        };
        let m = machines(&data);
        let (mut lat_min, mut lat_max, mut lon_min, mut lon_max) = (90.0, -90.0, 180.0, -180.0);
        for machine in &m {
            let (lat, lon) = shellf_geo::map::unproject(machine.pos);
            // Mainland France (with Corsica's latitude), never an overseas territory.
            assert!((41.0..51.5).contains(&lat), "lat {lat}");
            assert!((-5.5..10.0).contains(&lon), "lon {lon}");
            lat_min = f64::min(lat_min, lat);
            lat_max = f64::max(lat_max, lat);
            lon_min = f64::min(lon_min, lon);
            lon_max = f64::max(lon_max, lon);
        }
        assert!(lat_max - lat_min > 5.0 && lon_max - lon_min > 8.0);
        let distinct: std::collections::HashSet<_> = m
            .iter()
            .map(|x| (x.pos[0].to_bits(), x.pos[1].to_bits()))
            .collect();
        assert_eq!(distinct.len(), m.len());
    }

    #[test]
    fn country_under_a_point() {
        let at = |lat, lon| country_at(shellf_geo::map::project(lat, lon));
        assert_eq!(at(48.85, 2.35), Some(code("FR")));
        assert_eq!(at(52.52, 13.40), Some(code("DE")));
        assert_eq!(at(41.90, 12.45), Some(code("IT")));
        assert_eq!(at(45.0, -30.0), None);
        let (_, m) = sample();
        let all: Vec<usize> = (0..m.len()).collect();
        assert_eq!(machines_in(&m, &all, code("DE")).len(), 3);
        assert_eq!(machines_in(&m, &[0], code("DE")), vec![m[0].id]);
    }

    #[test]
    fn filters() {
        let (data, m) = sample();
        let mut states = HashMap::new();
        states.insert(
            m[3].id,
            State::Offline {
                since: std::time::SystemTime::UNIX_EPOCH,
            },
        );
        states.insert(
            m[0].id,
            State::Online {
                latency: Duration::from_millis(3),
            },
        );
        let none = |_| None;
        let all = visible(&m, &Filter::default(), &states, none);
        assert_eq!(all.len(), 5);
        let filter = Filter {
            query: shellf_geo::fold("WEB"),
            ..Filter::default()
        };
        assert_eq!(visible(&m, &filter, &states, none), vec![0]);
        let filter = Filter {
            query: "germ berlin".into(),
            ..Filter::default()
        };
        assert_eq!(visible(&m, &filter, &states, none), vec![0, 1]);
        let filter = Filter {
            status: StatusFilter::Offline,
            ..Filter::default()
        };
        assert_eq!(visible(&m, &filter, &states, none), vec![3]);
        let filter = Filter {
            status: StatusFilter::Unknown,
            ..Filter::default()
        };
        assert_eq!(visible(&m, &filter, &states, none).len(), 3);
        let filter = Filter {
            folder: Some(data.folders[0].id),
            ..Filter::default()
        };
        assert_eq!(visible(&m, &filter, &states, none), vec![0]);
    }

    #[test]
    fn clusters_and_inventory() {
        let (_, m) = sample();
        let mut states = HashMap::new();
        states.insert(
            m[1].id,
            State::Offline {
                since: std::time::SystemTime::UNIX_EPOCH,
            },
        );
        let all: Vec<usize> = (0..m.len()).collect();
        // Whole world in 1000 px: Berlin's two machines share a bubble.
        let c = cluster(&m, &all, &states, 1000.0, 1.0);
        let berlin = c.iter().find(|c| c.members.contains(&0)).expect("pin");
        assert_eq!(berlin.members, vec![0, 1]);
        assert!(matches!(berlin.state, State::Offline { .. }));
        assert_eq!(c.iter().map(|c| c.members.len()).sum::<usize>(), 5);
        // Very coarse: Berlin and Paris merge.
        let coarse = cluster(&m, &all, &states, 1000.0, 200.0);
        assert!(coarse.len() < c.len());
        assert_eq!(shaded(&m, &all), vec![code("DE")]);
        let rows = inventory(&m, &all);
        assert_eq!(
            rows[0],
            InventoryRow::Country {
                code: code("FR"),
                count: 1
            }
        );
        assert_eq!(
            rows[3],
            InventoryRow::Country {
                code: code("DE"),
                count: 3
            }
        );
        assert_eq!(
            rows[4],
            InventoryRow::City {
                name: None,
                count: 1
            }
        );
        assert_eq!(
            rows[6],
            InventoryRow::City {
                name: Some("Berlin".into()),
                count: 2
            }
        );
        assert_eq!(rows.len(), 3 + 6 + 3);
    }

    #[test]
    fn view_zoom_pan_fit() {
        let size = [1000.0, 600.0];
        let world = View::world_zoom(size);
        let mut v = View::fit([0.0, 0.0, 1.0, shellf_geo::map::MAP_HEIGHT], size, 0.0);
        assert_eq!(v.zoom, world);
        let at = [500.0, 300.0];
        let before = v.to_map(at);
        v.zoom_at(at, 4.0, size);
        assert_eq!(v.zoom, world * 4.0);
        let after = v.to_map(at);
        assert!((before[0] - after[0]).abs() < 1e-4 && (before[1] - after[1]).abs() < 1e-4);
        v.pan([1e6, 0.0], size);
        assert_eq!(v.offset[0], 0.0);
        v.zoom_at(at, 1e-3, size);
        assert_eq!(v.zoom, world);
        let berlin = shellf_geo::map::project(52.5, 13.4);
        let v = View::fit([berlin[0], berlin[1], berlin[0], berlin[1]], size, 0.01);
        let s = v.to_screen(berlin);
        assert!((s[0] - 500.0).abs() < 1.0 && (s[1] - 300.0).abs() < 1.0);
        assert_eq!(lod_for(world), 0);
        assert_eq!(lod_for(world * 20.0), 1);
    }
}

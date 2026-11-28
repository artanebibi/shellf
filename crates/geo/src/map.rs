//! Country shapes for the machine map (spec F13), from Natural Earth (public domain; see
//! `assets/geo/SOURCES.md`). `cargo run -p xtask --release -- borders` simplifies them and
//! cuts them into triangles; here they are projected once (Miller cylindrical) on first use.
//!
//! Map units: x runs from 0 (180° W) to 1 (180° E); y from 0 (north pole) to
//! [`MAP_HEIGHT`] (south pole). The app only scales and shifts these to draw.

use std::sync::OnceLock;

use shellf_core::CountryCode;

const BORDERS: &[u8] = include_bytes!("../../../assets/geo/borders.bin");

/// Credit line for the About screen (Natural Earth asks for none, but it is good manners).
pub const CREDIT: &str = "Country borders: Natural Earth (naturalearthdata.com), public domain.";

/// Height of the projected world in map units (width is 1).
pub const MAP_HEIGHT: f32 = (2.0 * MILLER_POLE / std::f64::consts::TAU) as f32;

/// Miller's y at the pole: 1.25 · ln(tan(π/4 + 0.4 · π/2)).
const MILLER_POLE: f64 = 2.303_412_543_376_391;

/// Number of levels of detail: 0 for a whole-world view, the last for zoomed-in views.
pub const LODS: usize = 2;

/// One country's shape at one level of detail, in map units.
#[derive(Debug, Default)]
pub struct Shape {
    pub points: Vec<[f32; 2]>,
    /// Indices into `points`.
    pub triangles: Vec<[u32; 3]>,
    /// The outline of each ring: a range of `points` (rings are closed implicitly).
    pub rings: Vec<std::ops::Range<u32>>,
    /// `[min_x, min_y, max_x, max_y]`.
    pub bounds: [f32; 4],
}

/// One country (or territory) on the map.
#[derive(Debug)]
pub struct MapCountry {
    /// `None` for the few shapes with no ISO code (disputed areas).
    pub code: Option<CountryCode>,
    /// Where a pin for "somewhere in this country" goes, in map units.
    pub label: [f32; 2],
    pub lods: [Shape; LODS],
}

static COUNTRIES: OnceLock<Vec<MapCountry>> = OnceLock::new();

/// Every country shape, largest first (so enclaves paint on top of their neighbours).
/// Parsed and projected on first call (a few milliseconds).
pub fn countries() -> &'static [MapCountry] {
    COUNTRIES.get_or_init(|| parse(BORDERS).unwrap_or_default())
}

/// The shape of one country.
pub fn country(code: CountryCode) -> Option<&'static MapCountry> {
    countries().iter().find(|c| c.code == Some(code))
}

/// Projects latitude and longitude (degrees) to map units.
pub fn project(lat: f64, lon: f64) -> [f32; 2] {
    let lat = lat.clamp(-90.0, 90.0).to_radians();
    let y = 1.25 * (std::f64::consts::FRAC_PI_4 + 0.4 * lat).tan().ln();
    [
        ((lon.clamp(-180.0, 180.0) + 180.0) / 360.0) as f32,
        ((MILLER_POLE - y) / std::f64::consts::TAU) as f32,
    ]
}

/// The inverse of [`project`]: `(lat, lon)` in degrees.
pub fn unproject(p: [f32; 2]) -> (f64, f64) {
    let lon = f64::from(p[0]) * 360.0 - 180.0;
    let y = MILLER_POLE - f64::from(p[1]) * std::f64::consts::TAU;
    let lat = 2.5 * ((0.8 * y).exp().atan() - std::f64::consts::FRAC_PI_4);
    (
        lat.to_degrees().clamp(-90.0, 90.0),
        lon.clamp(-180.0, 180.0),
    )
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let s = self.bytes.get(self.at..self.at + N)?;
        self.at += N;
        s.try_into().ok()
    }
    fn u16(&mut self) -> Option<u16> {
        self.take().map(u16::from_le_bytes)
    }
    fn degrees(&mut self) -> Option<f64> {
        self.take()
            .map(|b| f64::from(i16::from_le_bytes(b)) / 100.0)
    }
}

fn parse(bytes: &[u8]) -> Option<Vec<MapCountry>> {
    let mut r = Reader { bytes, at: 0 };
    if r.take::<4>()? != *b"SHMB" || r.take::<1>()? != [1] || r.take::<1>()? != [LODS as u8] {
        return None;
    }
    let count = r.u16()?;
    let mut out = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let code = r.take::<2>()?;
        let code = std::str::from_utf8(&code)
            .ok()
            .and_then(|c| CountryCode::parse(c).ok());
        let lon = r.degrees()?;
        let lat = r.degrees()?;
        let mut lods: [Shape; LODS] = Default::default();
        for shape in &mut lods {
            let rings = r.u16()?;
            let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for _ in 0..rings {
                let base = shape.points.len() as u32;
                let points = r.u16()?;
                for _ in 0..points {
                    let lon = r.degrees()?;
                    let lat = r.degrees()?;
                    let p = project(lat, lon);
                    bounds = [
                        bounds[0].min(p[0]),
                        bounds[1].min(p[1]),
                        bounds[2].max(p[0]),
                        bounds[3].max(p[1]),
                    ];
                    shape.points.push(p);
                }
                shape.rings.push(base..base + u32::from(points));
                let triangles = r.u16()?;
                for _ in 0..triangles {
                    let t = [r.u16()?, r.u16()?, r.u16()?];
                    if t.iter().any(|i| *i >= points) {
                        return None;
                    }
                    shape.triangles.push(t.map(|i| base + u32::from(i)));
                }
            }
            shape.bounds = bounds;
        }
        out.push(MapCountry {
            code,
            label: project(lat, lon),
            lods,
        });
    }
    (r.at == bytes.len()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_borders_parse() {
        let all = countries();
        assert!(all.len() > 200, "{}", all.len());
        let de = country(CountryCode::parse("DE").expect("code")).expect("Germany");
        assert!(!de.lods[0].triangles.is_empty());
        assert!(de.lods[1].points.len() > de.lods[0].points.len());
        let [x, y] = de.label;
        assert!(de.lods[1].bounds[0] <= x && x <= de.lods[1].bounds[2]);
        assert!(de.lods[1].bounds[1] <= y && y <= de.lods[1].bounds[3]);
        for code in ["FR", "NO", "US", "RU", "LS", "VA"] {
            assert!(
                country(CountryCode::parse(code).expect("code")).is_some(),
                "{code}"
            );
        }
    }

    #[test]
    fn projection_round_trips() {
        for (lat, lon) in [(0.0, 0.0), (52.52, 13.4), (-33.9, 151.2), (89.0, -179.0)] {
            let p = project(lat, lon);
            let (lat2, lon2) = unproject(p);
            assert!((lat - lat2).abs() < 1e-3 && (lon - lon2).abs() < 1e-3);
        }
        assert_eq!(project(90.0, -180.0), [0.0, 0.0]);
        let south = project(-90.0, 180.0);
        assert!((south[1] - MAP_HEIGHT).abs() < 1e-5 && south[0] == 1.0);
    }
}

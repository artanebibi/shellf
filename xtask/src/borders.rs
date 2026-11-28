//! `xtask borders`: Natural Earth admin-0 countries (shapefile) → `assets/geo/borders.bin`.
//!
//! Each country's outer rings are simplified (Douglas-Peucker) at two levels of detail and
//! cut into triangles (ear clipping), so the app only transforms and paints them. Holes are
//! dropped: in admin-0 they are enclaves (Lesotho, San Marino, Vatican...), which are their
//! own countries and are drawn on top because countries are stored largest first.
//!
//! File layout (little endian), read by `shellf_geo::map`:
//! `b"SHMB"`, `u8` version (1), `u8` LOD count, `u16` country count; per country: 2-byte
//! ISO code (`b"--"` when it has none), label lon and lat (`i16`, hundredths of a degree);
//! per LOD: `u16` ring count; per ring: `u16` point count, points (`i16` lon, `i16` lat,
//! hundredths of a degree), `u16` triangle count, triangles (3 × `u16` point index).

use std::path::Path;

/// Simplification tolerance (degrees) and smallest kept ring area (square degrees) per LOD.
/// LOD 0 is for the whole world on screen, LOD 1 for zoomed-in views.
pub const LODS: [(f64, f64); 2] = [(0.12, 0.08), (0.025, 0.002)];

pub const OUTPUT: &str = "borders.bin";

type Pt = (f64, f64);

struct Country {
    code: [u8; 2],
    label: Pt,
    rings: Vec<Vec<Pt>>,
    area: f64,
}

fn le_i32(b: &[u8], at: usize) -> Result<i32, String> {
    b.get(at..at + 4)
        .map(|s| i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| "shapefile cut short".to_string())
}

fn le_f64(b: &[u8], at: usize) -> Result<f64, String> {
    let s = b.get(at..at + 8).ok_or("shapefile cut short")?;
    let mut a = [0u8; 8];
    a.copy_from_slice(s);
    Ok(f64::from_le_bytes(a))
}

/// The polygon rings of every record in a `.shp` file (empty for a null shape).
fn read_shapes(shp: &[u8]) -> Result<Vec<Vec<Vec<Pt>>>, String> {
    let mut shapes = Vec::new();
    let mut at = 100;
    while at + 8 <= shp.len() {
        let words = u32::from_be_bytes([shp[at + 4], shp[at + 5], shp[at + 6], shp[at + 7]]);
        let start = at + 8;
        let end = start + words as usize * 2;
        let kind = le_i32(shp, start)?;
        let mut rings = Vec::new();
        if kind == 5 {
            let parts = le_i32(shp, start + 36)? as usize;
            let points = le_i32(shp, start + 40)? as usize;
            let mut starts = Vec::with_capacity(parts);
            for p in 0..parts {
                starts.push(le_i32(shp, start + 44 + p * 4)? as usize);
            }
            let base = start + 44 + parts * 4;
            for p in 0..parts {
                let from = starts[p];
                let to = starts.get(p + 1).copied().unwrap_or(points);
                let mut ring = Vec::with_capacity(to - from);
                for i in from..to {
                    ring.push((le_f64(shp, base + i * 16)?, le_f64(shp, base + i * 16 + 8)?));
                }
                rings.push(ring);
            }
        } else if kind != 0 {
            return Err(format!("unexpected shape type {kind}"));
        }
        shapes.push(rings);
        at = end;
    }
    Ok(shapes)
}

/// The named text fields of every record in a `.dbf` file.
fn read_dbf(dbf: &[u8], wanted: &[&str]) -> Result<Vec<Vec<String>>, String> {
    if dbf.len() < 32 {
        return Err("dbf cut short".into());
    }
    let count = u32::from_le_bytes([dbf[4], dbf[5], dbf[6], dbf[7]]) as usize;
    let header = u16::from_le_bytes([dbf[8], dbf[9]]) as usize;
    let record = u16::from_le_bytes([dbf[10], dbf[11]]) as usize;
    let mut fields = Vec::new();
    let mut at = 32;
    let mut offset = 1;
    while dbf.get(at).is_some_and(|b| *b != 0x0d) {
        let name: String = dbf[at..at + 11]
            .iter()
            .take_while(|b| **b != 0)
            .map(|b| char::from(*b))
            .collect();
        let len = usize::from(dbf[at + 16]);
        fields.push((name, offset, len));
        offset += len;
        at += 32;
    }
    let mut spots = Vec::new();
    for w in wanted {
        let f = fields
            .iter()
            .find(|f| f.0 == *w)
            .ok_or(format!("no field {w}"))?;
        spots.push((f.1, f.2));
    }
    let mut out = Vec::with_capacity(count);
    for r in 0..count {
        let rec = dbf
            .get(header + r * record..header + (r + 1) * record)
            .ok_or("dbf cut short")?;
        out.push(
            spots
                .iter()
                .map(|(o, l)| {
                    String::from_utf8_lossy(&rec[*o..*o + *l])
                        .trim_matches([' ', '\0'])
                        .to_string()
                })
                .collect(),
        );
    }
    Ok(out)
}

/// Signed area (positive = counter-clockwise with y up).
fn signed_area(ring: &[Pt]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            a.0 * b.1 - b.0 * a.1
        })
        .sum::<f64>()
        / 2.0
}

fn seg_dist(p: Pt, a: Pt, b: Pt) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    let (x, y) = (a.0 + t * dx - p.0, a.1 + t * dy - p.1);
    (x * x + y * y).sqrt()
}

/// Douglas-Peucker on an open polyline; keeps both ends.
fn simplify(points: &[Pt], tolerance: f64) -> Vec<Pt> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((from, to)) = stack.pop() {
        let mut best = (0.0, 0);
        for i in from + 1..to {
            let d = seg_dist(points[i], points[from], points[to]);
            if d > best.0 {
                best = (d, i);
            }
        }
        if best.0 > tolerance {
            keep[best.1] = true;
            stack.push((from, best.1));
            stack.push((best.1, to));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(*p))
        .collect()
}

/// A closed ring simplified: split at the point farthest from the start so both halves
/// have distinct ends. The closing duplicate point is dropped.
fn simplify_ring(ring: &[Pt], tolerance: f64) -> Vec<Pt> {
    let mut ring = ring.to_vec();
    if ring.len() > 1 && ring.first() == ring.last() {
        ring.pop();
    }
    if ring.len() < 4 {
        return ring;
    }
    let far = (1..ring.len())
        .max_by(|a, b| {
            let da = (ring[*a].0 - ring[0].0).hypot(ring[*a].1 - ring[0].1);
            let db = (ring[*b].0 - ring[0].0).hypot(ring[*b].1 - ring[0].1);
            da.total_cmp(&db)
        })
        .unwrap_or(1);
    let mut first = simplify(&ring[..=far], tolerance);
    let mut tail: Vec<Pt> = ring[far..].to_vec();
    tail.push(ring[0]);
    let second = simplify(&tail, tolerance);
    first.pop();
    first.extend_from_slice(&second[..second.len() - 1]);
    first
}

fn cross(a: Pt, b: Pt, c: Pt) -> f64 {
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}

fn inside(p: Pt, a: Pt, b: Pt, c: Pt) -> bool {
    cross(a, b, p) >= 0.0 && cross(b, c, p) >= 0.0 && cross(c, a, p) >= 0.0
}

/// Ear clipping of a simple polygon (any orientation). A polygon with no clean ear left
/// (self-touching after simplification) is finished as a fan, which can only overdraw.
pub fn triangulate(points: &[Pt]) -> Vec<[u16; 3]> {
    let mut idx: Vec<usize> = (0..points.len()).collect();
    if signed_area(points) < 0.0 {
        idx.reverse();
    }
    let mut tris = Vec::with_capacity(points.len().saturating_sub(2));
    let mut i = 0;
    let mut misses = 0;
    while idx.len() > 3 {
        let m = idx.len();
        i %= m;
        let (a, b, c) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
        let (pa, pb, pc) = (points[a], points[b], points[c]);
        let convex = cross(pa, pb, pc) > 0.0;
        let ear = convex
            && !idx.iter().any(|&j| {
                j != a
                    && j != b
                    && j != c
                    && points[j] != pa
                    && points[j] != pb
                    && points[j] != pc
                    && inside(points[j], pa, pb, pc)
            });
        if ear || misses >= m {
            tris.push([a as u16, b as u16, c as u16]);
            idx.remove(i);
            misses = 0;
            i = i.saturating_sub(1);
        } else {
            misses += 1;
            i += 1;
        }
    }
    if idx.len() == 3 {
        tris.push([idx[0] as u16, idx[1] as u16, idx[2] as u16]);
    }
    tris
}

fn hundredths(v: f64) -> i16 {
    (v * 100.0).round().clamp(-18000.0, 18000.0) as i16
}

fn push_u16(out: &mut Vec<u8>, v: usize) -> Result<(), String> {
    let v = u16::try_from(v).map_err(|_| format!("{v} does not fit in u16"))?;
    out.extend_from_slice(&v.to_le_bytes());
    Ok(())
}

/// Reads `<raw>/ne_50m_admin_0_countries.{shp,dbf}` and builds the file contents.
pub fn generate(raw: &Path) -> Result<(Vec<u8>, String), String> {
    let base = "ne_50m_admin_0_countries";
    let read = |ext: &str| {
        std::fs::read(raw.join(format!("{base}.{ext}"))).map_err(|e| format!("{base}.{ext}: {e}"))
    };
    let shapes = read_shapes(&read("shp")?)?;
    let records = read_dbf(
        &read("dbf")?,
        &["ISO_A2_EH", "ISO_A2", "LABEL_X", "LABEL_Y"],
    )?;
    if shapes.len() != records.len() {
        return Err("shp and dbf disagree on the record count".into());
    }
    let mut countries = Vec::new();
    for (rings, rec) in shapes.into_iter().zip(records) {
        let code = [&rec[0], &rec[1]]
            .into_iter()
            .find(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_uppercase()))
            .map(|c| [c.as_bytes()[0], c.as_bytes()[1]])
            .unwrap_or(*b"--");
        let label = (
            rec[2].parse::<f64>().unwrap_or(0.0),
            rec[3].parse::<f64>().unwrap_or(0.0),
        );
        // Outer rings are clockwise in shapefiles; counter-clockwise ones are holes.
        let outer: Vec<Vec<Pt>> = rings.into_iter().filter(|r| signed_area(r) < 0.0).collect();
        let area = outer.iter().map(|r| -signed_area(r)).sum();
        countries.push(Country {
            code,
            label,
            rings: outer,
            area,
        });
    }
    countries.sort_by(|a, b| b.area.total_cmp(&a.area).then(a.code.cmp(&b.code)));
    let mut out = Vec::new();
    out.extend_from_slice(b"SHMB");
    out.push(1);
    out.push(LODS.len() as u8);
    push_u16(&mut out, countries.len())?;
    let mut stats = vec![(0usize, 0usize); LODS.len()];
    for c in &countries {
        out.extend_from_slice(&c.code);
        out.extend_from_slice(&hundredths(c.label.0).to_le_bytes());
        out.extend_from_slice(&hundredths(c.label.1).to_le_bytes());
        for (lod, (tolerance, min_area)) in LODS.iter().enumerate() {
            let mut kept: Vec<Vec<Pt>> = c
                .rings
                .iter()
                .map(|r| simplify_ring(r, *tolerance))
                .filter(|r| r.len() >= 3 && signed_area(r).abs() >= *min_area)
                .collect();
            if kept.is_empty() {
                // Keep the biggest ring of a small country so it never disappears.
                if let Some(r) = c
                    .rings
                    .iter()
                    .max_by(|a, b| signed_area(b).total_cmp(&signed_area(a)))
                {
                    let r = simplify_ring(r, tolerance / 4.0);
                    if r.len() >= 3 {
                        kept.push(r);
                    }
                }
            }
            push_u16(&mut out, kept.len())?;
            for ring in kept {
                let tris = triangulate(&ring);
                stats[lod].0 += ring.len();
                stats[lod].1 += tris.len();
                push_u16(&mut out, ring.len())?;
                for p in &ring {
                    out.extend_from_slice(&hundredths(p.0).to_le_bytes());
                    out.extend_from_slice(&hundredths(p.1).to_le_bytes());
                }
                push_u16(&mut out, tris.len())?;
                for t in tris {
                    for i in t {
                        out.extend_from_slice(&i.to_le_bytes());
                    }
                }
            }
        }
    }
    let summary = format!(
        "{} countries; points/triangles per LOD: {:?}",
        countries.len(),
        stats
    );
    Ok((out, summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_and_concave_shapes_triangulate() {
        let square = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        assert_eq!(triangulate(&square).len(), 2);
        let mut reversed = square;
        reversed.reverse();
        assert_eq!(triangulate(&reversed).len(), 2);
        // An L shape: 6 points, 4 triangles, total area 3.
        let l = [(0., 0.), (2., 0.), (2., 1.), (1., 1.), (1., 2.), (0., 2.)];
        let tris = triangulate(&l);
        assert_eq!(tris.len(), 4);
        let area: f64 = tris
            .iter()
            .map(|t| cross(l[t[0] as usize], l[t[1] as usize], l[t[2] as usize]).abs() / 2.0)
            .sum();
        assert!((area - 3.0).abs() < 1e-9);
    }

    #[test]
    fn simplify_drops_points_on_a_line() {
        let ring = [
            (0., 0.),
            (1., 0.001),
            (2., 0.),
            (2., 2.),
            (0., 2.),
            (0., 0.),
        ];
        let s = simplify_ring(&ring, 0.01);
        assert_eq!(s.len(), 4);
    }
}

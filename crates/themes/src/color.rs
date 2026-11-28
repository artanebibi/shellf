//! Colour arithmetic: WCAG 2 contrast, mixing, and HSV for the colour picker.

use shellf_core::RgbColor;

pub const BLACK: RgbColor = RgbColor::new(0, 0, 0);
pub const WHITE: RgbColor = RgbColor::new(255, 255, 255);

/// WCAG 2 relative luminance, 0.0 (black) to 1.0 (white).
pub fn luminance(c: RgbColor) -> f64 {
    let channel = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.039_28 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

/// WCAG 2 contrast ratio between two colours, 1.0 to 21.0 (order does not matter).
pub fn contrast(a: RgbColor, b: RgbColor) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// True for a dark colour (white text reads better on it than black text).
pub fn is_dark(c: RgbColor) -> bool {
    contrast(c, WHITE) >= contrast(c, BLACK)
}

/// `a` moved towards `b` by `t` (0.0 = `a`, 1.0 = `b`), in sRGB.
pub fn mix(a: RgbColor, b: RgbColor, t: f64) -> RgbColor {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| {
        let v = f64::from(x) + (f64::from(y) - f64::from(x)) * t;
        v.round().clamp(0.0, 255.0) as u8
    };
    RgbColor::new(ch(a.r, b.r), ch(a.g, b.g), ch(a.b, b.b))
}

/// The lowest contrast of `c` against any of `against`.
pub fn min_contrast(c: RgbColor, against: &[RgbColor]) -> f64 {
    against
        .iter()
        .map(|&b| contrast(c, b))
        .fold(f64::INFINITY, f64::min)
}

/// `c`, moved towards white or black just far enough to reach `min` contrast against every
/// colour in `against` (or as far as it goes). Picks whichever direction works best.
pub fn ensure_contrast(c: RgbColor, against: &[RgbColor], min: f64) -> RgbColor {
    if against.is_empty() || min_contrast(c, against) >= min {
        return c;
    }
    let mut best = c;
    let mut best_score = min_contrast(c, against);
    for target in [WHITE, BLACK] {
        for step in 1..=20 {
            let candidate = mix(c, target, f64::from(step) * 0.05);
            let score = min_contrast(candidate, against);
            if score >= min {
                // The first step that works in this direction; prefer the smaller change.
                if best_score < min || step_distance(c, candidate) < step_distance(c, best) {
                    best = candidate;
                    best_score = score;
                }
                break;
            }
            if best_score < min && score > best_score {
                best = candidate;
                best_score = score;
            }
        }
    }
    best
}

fn step_distance(a: RgbColor, b: RgbColor) -> i32 {
    (i32::from(a.r) - i32::from(b.r)).abs()
        + (i32::from(a.g) - i32::from(b.g)).abs()
        + (i32::from(a.b) - i32::from(b.b)).abs()
}

/// Hue (0..360), saturation and value (0..1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

pub fn to_hsv(c: RgbColor) -> Hsv {
    let r = f32::from(c.r) / 255.0;
    let g = f32::from(c.g) / 255.0;
    let b = f32::from(c.b) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    Hsv { h, s, v: max }
}

pub fn from_hsv(hsv: Hsv) -> RgbColor {
    let h = hsv.h.rem_euclid(360.0);
    let s = hsv.s.clamp(0.0, 1.0);
    let v = hsv.v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    RgbColor::new(to(r), to(g), to(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_matches_wcag_examples() {
        assert!((contrast(BLACK, WHITE) - 21.0).abs() < 1e-9);
        assert!((contrast(WHITE, WHITE) - 1.0).abs() < 1e-9);
        // #767676 on white is the classic 4.54:1.
        let grey = RgbColor::from_u32(0x767676);
        assert!((contrast(grey, WHITE) - 4.54).abs() < 0.01);
    }

    #[test]
    fn ensure_contrast_reaches_the_target() {
        let bg = RgbColor::from_u32(0x282c34);
        let dim = RgbColor::from_u32(0x3a3f4b);
        let fixed = ensure_contrast(dim, &[bg], 4.5);
        assert!(contrast(fixed, bg) >= 4.5);
        let fine = RgbColor::from_u32(0xffffff);
        assert_eq!(ensure_contrast(fine, &[bg], 4.5), fine);
        let light_bg = RgbColor::from_u32(0xfafafa);
        let pale = RgbColor::from_u32(0xdddddd);
        let fixed = ensure_contrast(pale, &[light_bg], 4.5);
        assert!(contrast(fixed, light_bg) >= 4.5);
    }

    #[test]
    fn hsv_round_trips() {
        for v in [
            0x000000, 0xffffff, 0xff0000, 0x13a10e, 0x3b78ff, 0x881798, 0xc19c00,
        ] {
            let c = RgbColor::from_u32(v);
            assert_eq!(from_hsv(to_hsv(c)), c, "{v:06x}");
        }
    }
}

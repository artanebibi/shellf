//! The main window's size: defaults, and saved sizes kept within sane limits.

/// Size of the window on first start, in logical pixels.
pub const DEFAULT_SIZE: (f32, f32) = (1200.0, 760.0);
/// The window cannot be made smaller than this.
pub const MIN_SIZE: (f32, f32) = (800.0, 500.0);
/// Saved sizes above this are treated as broken.
const MAX_SIDE: f32 = 16_384.0;

/// The size to open with: the saved one if it is usable, else the default.
pub fn initial_size(saved: Option<(f32, f32)>) -> (f32, f32) {
    match saved {
        Some((w, h)) if w.is_finite() && h.is_finite() && w <= MAX_SIDE && h <= MAX_SIDE => {
            (w.max(MIN_SIZE.0), h.max(MIN_SIZE.1))
        }
        _ => DEFAULT_SIZE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(initial_size(None), DEFAULT_SIZE);
        assert_eq!(initial_size(Some((1400.0, 900.0))), (1400.0, 900.0));
        assert_eq!(initial_size(Some((100.0, 100.0))), MIN_SIZE);
        assert_eq!(initial_size(Some((f32::NAN, 900.0))), DEFAULT_SIZE);
        assert_eq!(initial_size(Some((1e9, 900.0))), DEFAULT_SIZE);
    }
}

//! Size and position math for the terminal view: cells from pixels and back, wheel steps,
//! click counts and zoom.

/// Line height for a terminal font size (logical pixels).
pub fn cell_height(font_size: f32) -> f32 {
    (font_size * 1.3).round().max(1.0)
}

/// How many whole cells fit: at least 2 columns and 1 row, at most `u16::MAX`.
pub fn grid_size(width: f32, height: f32, cell_w: f32, cell_h: f32) -> (u16, u16) {
    fn fit(len: f32, cell: f32, min: u16) -> u16 {
        if !(len.is_finite() && cell.is_finite()) || cell <= 0.0 {
            return min;
        }
        let n = (len / cell).floor();
        if n >= f32::from(u16::MAX) {
            u16::MAX
        } else if n < f32::from(min) {
            min
        } else {
            n as u16
        }
    }
    (fit(width, cell_w, 2), fit(height, cell_h, 1))
}

/// The cell under a point given relative to the grid's top-left corner, kept inside the grid.
pub fn cell_at(x: f32, y: f32, cell_w: f32, cell_h: f32, cols: u16, rows: u16) -> (u16, u16) {
    fn index(pos: f32, cell: f32, count: u16) -> u16 {
        if count == 0 || cell <= 0.0 || !pos.is_finite() || pos <= 0.0 {
            return 0;
        }
        let i = (pos / cell).floor();
        let last = count - 1;
        if i >= f32::from(last) { last } else { i as u16 }
    }
    (index(x, cell_w, cols), index(y, cell_h, rows))
}

/// How a mouse selection grows, from the click count and Alt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionGrow {
    Simple,
    Word,
    Line,
    Block,
}

pub fn selection_grow(click_count: usize, alt: bool) -> SelectionGrow {
    if alt {
        return SelectionGrow::Block;
    }
    match click_count {
        0 | 1 => SelectionGrow::Simple,
        2 => SelectionGrow::Word,
        _ => SelectionGrow::Line,
    }
}

/// Collects fractional wheel movement (touchpads send small pixel steps) into whole lines.
#[derive(Debug, Default)]
pub struct WheelAccumulator {
    rest: f32,
}

impl WheelAccumulator {
    /// `delta_px` is positive when the wheel moves up (towards older output). Returns whole
    /// lines to move, positive = up.
    pub fn lines(&mut self, delta_px: f32, line_height: f32) -> i32 {
        if line_height <= 0.0 || !delta_px.is_finite() {
            return 0;
        }
        self.rest += delta_px / line_height;
        let whole = self.rest.trunc();
        self.rest -= whole;
        whole.clamp(-1000.0, 1000.0) as i32
    }
}

/// One zoom step (spec: Ctrl+= / Ctrl+-), kept within `range`.
pub fn zoom(font_size: f32, step: f32, range: (f32, f32)) -> f32 {
    (font_size + step).clamp(range.0, range.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_from_pixels() {
        assert_eq!(grid_size(800.0, 600.0, 8.0, 17.0), (100, 35));
        assert_eq!(grid_size(5.0, 5.0, 8.0, 17.0), (2, 1));
        assert_eq!(grid_size(f32::NAN, 600.0, 8.0, 17.0), (2, 35));
        assert_eq!(grid_size(800.0, 600.0, 0.0, 17.0), (2, 35));
        assert_eq!(grid_size(1e9, 1e9, 1.0, 1.0), (u16::MAX, u16::MAX));
    }

    #[test]
    fn cell_hits() {
        assert_eq!(cell_at(0.0, 0.0, 8.0, 16.0, 80, 24), (0, 0));
        assert_eq!(cell_at(15.9, 16.0, 8.0, 16.0, 80, 24), (1, 1));
        assert_eq!(cell_at(-5.0, 9999.0, 8.0, 16.0, 80, 24), (0, 23));
        assert_eq!(cell_at(9999.0, 3.0, 8.0, 16.0, 80, 24), (79, 0));
    }

    #[test]
    fn heights() {
        assert_eq!(cell_height(13.0), 17.0);
        assert_eq!(cell_height(0.0), 1.0);
    }

    #[test]
    fn clicks() {
        assert_eq!(selection_grow(1, false), SelectionGrow::Simple);
        assert_eq!(selection_grow(2, false), SelectionGrow::Word);
        assert_eq!(selection_grow(3, false), SelectionGrow::Line);
        assert_eq!(selection_grow(2, true), SelectionGrow::Block);
    }

    #[test]
    fn wheel_collects_small_steps() {
        let mut w = WheelAccumulator::default();
        assert_eq!(w.lines(6.0, 16.0), 0);
        assert_eq!(w.lines(6.0, 16.0), 0);
        assert_eq!(w.lines(6.0, 16.0), 1);
        assert_eq!(w.lines(-48.0, 16.0), -2);
        assert_eq!(w.lines(1.0, 0.0), 0);
    }

    #[test]
    fn zoom_steps() {
        assert_eq!(zoom(13.0, 1.0, (6.0, 48.0)), 14.0);
        assert_eq!(zoom(48.0, 1.0, (6.0, 48.0)), 48.0);
        assert_eq!(zoom(6.0, -1.0, (6.0, 48.0)), 6.0);
    }
}

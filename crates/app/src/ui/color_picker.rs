//! A mouse-friendly colour picker drawn with plain GPUI quads: a saturation and value field
//! and a hue strip made of small cells. Click or drag across them; the hex field next to it
//! (in the theme editor) takes exact values.

use std::rc::Rc;

use gpui::{Context, Div, MouseButton, MouseDownEvent, MouseMoveEvent, Window, div, prelude::*};

use super::theme::px;
use shellf_themes::color::{Hsv, contrast, from_hsv};

use super::theme;

/// Cells across and down the saturation/value field, and along the hue strip.
const SV_COLS: usize = 24;
const SV_ROWS: usize = 14;
const HUE_CELLS: usize = 36;
const CELL: f32 = 10.;

/// The picker for `hsv`. `on_change` gets the new colour while the mouse is pressed on it.
pub fn color_picker<V: 'static>(
    hsv: Hsv,
    cx: &mut Context<V>,
    on_change: impl Fn(&mut V, Hsv, &mut Window, &mut Context<V>) + 'static,
) -> Div {
    let on_change: Rc<OnChange<V>> = Rc::new(on_change);
    let sel_col = ((hsv.s * (SV_COLS - 1) as f32).round() as usize).min(SV_COLS - 1);
    let sel_row = (((1.0 - hsv.v) * (SV_ROWS - 1) as f32).round() as usize).min(SV_ROWS - 1);
    let mut field = div()
        .flex()
        .flex_col()
        .flex_none()
        .border_1()
        .border_color(theme::border());
    for row in 0..SV_ROWS {
        let mut line = div().flex().flex_none();
        for col in 0..SV_COLS {
            let value = Hsv {
                h: hsv.h,
                s: col as f32 / (SV_COLS - 1) as f32,
                v: 1.0 - row as f32 / (SV_ROWS - 1) as f32,
            };
            let color = from_hsv(value);
            let marked = row == sel_row && col == sel_col;
            let mark = if contrast(color, shellf_themes::color::WHITE) > 3.0 {
                gpui::white()
            } else {
                gpui::black()
            };
            line = line.child(
                div()
                    .size(px(CELL))
                    .flex_none()
                    .bg(theme::rgba(color))
                    .when(marked, |d| d.border_2().border_color(mark))
                    .cursor_crosshair()
                    .map(|d| pickable(d, cx, &on_change, value)),
            );
        }
        field = field.child(line);
    }

    let sel_hue = ((hsv.h / 360.0 * HUE_CELLS as f32) as usize).min(HUE_CELLS - 1);
    let mut strip = div()
        .flex()
        .flex_none()
        .mt(px(8.))
        .border_1()
        .border_color(theme::border());
    for i in 0..HUE_CELLS {
        let h = (i as f32 + 0.5) * 360.0 / HUE_CELLS as f32;
        let value = Hsv {
            h,
            s: hsv.s.max(0.05),
            v: hsv.v.max(0.05),
        };
        let swatch = from_hsv(Hsv { h, s: 1.0, v: 1.0 });
        strip = strip.child(
            div()
                .w(px(CELL * SV_COLS as f32 / HUE_CELLS as f32))
                .h(px(16.))
                .flex_none()
                .bg(theme::rgba(swatch))
                .when(i == sel_hue, |d| d.border_2().border_color(gpui::black()))
                .cursor_pointer()
                .map(|d| pickable(d, cx, &on_change, value)),
        );
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .child(field)
        .child(strip)
        .child(
            div()
                .mt(px(4.))
                .text_size(px(theme::text::SM))
                .text_color(theme::text_muted())
                .child("Click or drag to pick a colour; the strip picks the hue."),
        )
}

type OnChange<V> = dyn Fn(&mut V, Hsv, &mut Window, &mut Context<V>);

/// Picks `value` when the mouse is pressed on `el` or dragged across it.
fn pickable<V: 'static>(
    el: Div,
    cx: &mut Context<V>,
    on_change: &Rc<OnChange<V>>,
    value: Hsv,
) -> Div {
    let down = on_change.clone();
    let moved = on_change.clone();
    el.on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, _: &MouseDownEvent, window, cx| down(this, value, window, cx)),
    )
    .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, window, cx| {
        if e.pressed_button == Some(MouseButton::Left) {
            moved(this, value, window, cx)
        }
    }))
}

/// A small square showing `color`.
pub fn swatch(color: shellf_core::RgbColor, size: f32) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(theme::radius::SM))
        .border_1()
        .border_color(theme::border())
        .bg(theme::rgba(color))
}

//! The remote monitoring bar under each terminal pane (decision 141): host, CPU with a small
//! live graph, memory, upload and download speed, uptime, users and disks.

use gpui::{Div, Rgba, SharedString, div, prelude::*};

use super::theme::px;

use super::icon::{Icon, icon};
use super::theme::{self, Hue, hue};
use crate::logic::monitor::{self, HISTORY};
use crate::monitoring::TabMonitor;

/// The bar for one pane, or `None` when there is nothing to show yet.
pub fn render(m: &TabMonitor) -> Option<Div> {
    let bar = || {
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(24.))
            .px(px(4.))
            .overflow_hidden()
            .whitespace_nowrap()
            .bg(theme::panel())
            .border_t_1()
            .border_color(theme::border())
            .text_size(px(theme::text::SM))
            .text_color(theme::text())
    };
    let sentence = |text: &str| {
        bar().child(
            div()
                .px(px(6.))
                .text_color(theme::text_muted())
                .child(SharedString::from(text.to_owned())),
        )
    };
    if m.not_linux {
        return Some(sentence("Remote monitoring works with Linux servers only."));
    }
    if let Some(error) = &m.error {
        return Some(sentence(&format!("Remote monitoring is off: {error}")));
    }
    if !m.has_data {
        return None;
    }
    let f = m.figures();
    let cpu = f.cpu.map_or_else(|| "-".to_owned(), |c| format!("{c:.0}%"));
    let mut bar = bar()
        .child(item(Icon::Monitor, hue(Hue::Blue), f.host.clone()))
        .child(item(Icon::Cpu, hue(Hue::Green), cpu).child(graph(f.cpu_history.iter().copied())))
        .child(item(
            Icon::Memory,
            hue(Hue::Green),
            monitor::memory(f.mem_used_kib, f.mem_total_kib),
        ))
        .child(item(
            Icon::ArrowUp,
            hue(Hue::Cyan),
            monitor::speed(f.up_bps),
        ))
        .child(item(
            Icon::ArrowDown,
            hue(Hue::Blue),
            monitor::speed(f.down_bps),
        ))
        .child(item(
            Icon::Clock,
            hue(Hue::Magenta),
            monitor::uptime(f.uptime_secs),
        ))
        .child(item(
            Icon::Users,
            hue(Hue::Yellow),
            monitor::users(&f.users),
        ));
    for (i, (mount, percent)) in f.disks.iter().enumerate() {
        let text = format!("{mount}: {percent}%");
        bar = bar.child(if i == 0 {
            item(Icon::HardDrive, theme::text_muted(), text)
        } else {
            cell().child(SharedString::from(text))
        });
    }
    Some(bar)
}

/// One cell: a divider on the left, then its content.
fn cell() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .h_full()
        .px(px(8.))
        .border_r_1()
        .border_color(theme::border())
}

fn item(which: Icon, color: Rgba, text: impl Into<SharedString>) -> Div {
    cell().child(icon(which, px(13.), color)).child(text.into())
}

/// A small bar graph of recent CPU readings (0–100 %).
fn graph(values: impl ExactSizeIterator<Item = f32>) -> Div {
    let (w, h) = (2.0_f32, 14.0_f32);
    let missing = HISTORY.saturating_sub(values.len());
    div()
        .flex()
        .items_end()
        .w(px(w * HISTORY as f32 + 2.))
        .h(px(h + 2.))
        .p(px(1.))
        .rounded(px(theme::radius::SM))
        .bg(theme::field_bg())
        .child(div().w(px(w * missing as f32)))
        .children(values.map(move |v| {
            div()
                .w(px(w))
                .h(px((v / 100. * h).max(1.)))
                .bg(hue(Hue::Green))
        }))
}

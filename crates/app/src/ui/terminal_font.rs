//! The bundled terminal font, Cascadia Mono (SIL Open Font License 1.1; see
//! `assets/fonts/README.md`). It is compiled into the exe and registered with GPUI's text
//! system at startup, so the terminal looks the same on every PC and nothing is downloaded.

use std::borrow::Cow;

use gpui::App;

/// The family name inside the font files.
pub const FAMILY: &str = "Cascadia Mono";

/// Credit for the About screen.
pub const CREDIT: &str = "Terminal font: Cascadia Mono by Microsoft, licensed under the SIL Open \
    Font License 1.1.";

const FILES: [&[u8]; 4] = [
    include_bytes!("../../../../assets/fonts/CascadiaMono-Regular.ttf"),
    include_bytes!("../../../../assets/fonts/CascadiaMono-Bold.ttf"),
    include_bytes!("../../../../assets/fonts/CascadiaMono-Italic.ttf"),
    include_bytes!("../../../../assets/fonts/CascadiaMono-BoldItalic.ttf"),
];

/// Registers the four styles. If that fails, GPUI falls back to a system font.
pub fn load(cx: &mut App) {
    let fonts = FILES.iter().map(|bytes| Cow::Borrowed(*bytes)).collect();
    match cx.text_system().add_fonts(fonts) {
        Ok(()) => log::info!("terminal font loaded"),
        Err(err) => log::warn!("could not load the terminal font: {err}"),
    }
}

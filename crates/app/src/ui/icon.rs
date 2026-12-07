//! Vector icons (decision 140): Lucide SVGs (ISC; see `assets/icons/LICENSE.md`) embedded
//! in the exe and served to GPUI's `svg()` element by [`Assets`]. GPUI draws an SVG as a
//! one-colour mask, so every icon takes its colour from the theme at the call site.

use std::borrow::Cow;

use gpui::{AssetSource, Hsla, Img, Pixels, SharedString, Svg, img, prelude::*, svg};

macro_rules! icons {
    ($($variant:ident => $file:literal,)*) => {
        /// Every icon shellf draws.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon { $($variant,)* }

        impl Icon {
            /// The asset path GPUI asks [`Assets`] for.
            pub fn path(self) -> &'static str {
                match self { $(Icon::$variant => concat!("icons/", $file, ".svg"),)* }
            }
        }

        const FILES: &[(&str, &[u8])] = &[
            $((concat!("icons/", $file, ".svg"),
               include_bytes!(concat!("../../../../assets/icons/", $file, ".svg"))),)*
        ];
    };
}

icons! {
    Activity => "activity",
    ArrowDown => "arrow-down",
    ArrowUp => "arrow-up",
    Bot => "bot",
    ChevronDown => "chevron-down",
    ChevronsDownUp => "chevrons-down-up",
    ChevronsUpDown => "chevrons-up-down",
    ChevronUp => "chevron-up",
    Clock => "clock",
    Close => "x",
    Cpu => "cpu",
    Download => "download",
    File => "file",
    FileArchive => "file-archive",
    FileCode => "file-code",
    FileImage => "file-image",
    FileLink => "file-symlink",
    FilePen => "file-pen-line",
    FilePlus => "file-plus",
    FileText => "file-text",
    Fingerprint => "fingerprint",
    FolderFilled => "folder-filled",
    FolderOpenFilled => "folder-open-filled",
    FolderPlus => "folder-plus",
    FolderTree => "folder-tree",
    FolderUp => "folder-up",
    HardDrive => "hard-drive",
    Highlighter => "highlighter",
    History => "history",
    Home => "house",
    Info => "info",
    Key => "key-round",
    Lock => "lock",
    Map => "map",
    Memory => "memory-stick",
    Minus => "minus",
    Monitor => "monitor",
    Moon => "moon",
    Palette => "palette",
    PanelLeft => "panel-left",
    Plus => "plus",
    Refresh => "refresh-cw",
    Search => "search",
    Server => "server",
    Settings => "settings",
    Shield => "shield",
    Square => "square",
    Sun => "sun",
    Terminal => "terminal",
    Trash => "trash-2",
    Upload => "upload",
    Users => "users",
    WindowRestore => "copy",
    Zap => "zap",
}

/// An icon element of `size` pixels in `color`.
pub fn icon(which: Icon, size: Pixels, color: impl Into<Hsla>) -> Svg {
    svg()
        .path(which.path())
        .size(size)
        .flex_none()
        .text_color(color.into())
}

/// The app mark (decision 155): the icon artwork as a PNG, for the title bar, the lock
/// screen and the home screen. Drawn in full colour, unlike the one-colour icons.
const APP_MARK: &str = "brand/shellf-128.png";
const APP_MARK_BYTES: &[u8] = include_bytes!("../../../../assets/brand/shellf-128.png");

/// The app mark at `size` pixels.
pub fn app_mark(size: Pixels) -> Img {
    img(APP_MARK).size(size).flex_none()
}

/// The embedded icon files, handed to `Application::with_assets`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if path == APP_MARK {
            return Ok(Some(Cow::Borrowed(APP_MARK_BYTES)));
        }
        Ok(FILES
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(FILES
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

/// Credit for the About screen.
pub const CREDIT: &str = "Icons: Lucide (ISC licence), partly derived from Feather by Cole \
    Bemis (MIT licence).";

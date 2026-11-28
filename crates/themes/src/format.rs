//! Import and export: Windows Terminal JSON, iTerm2 `.itermcolors`, base16 YAML and our TOML.

use std::fmt::Write as _;

use shellf_core::RgbColor;

use crate::color::mix;
use crate::json::{self, Value};
use crate::{ANSI_NAMES, Theme};

/// Theme files larger than this are refused (a Windows Terminal `settings.json` with many
/// profiles is still far below it).
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Why a file could not be imported, in plain words (never quotes the file's contents).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ImportError {
    #[error("This file is too large to be a theme (over 2 MB).")]
    TooLarge,
    #[error("shellf could not open this file.")]
    Unreadable,
    #[error("This file is not a text file, so it cannot be a theme.")]
    NotText,
    #[error(
        "This file does not look like a theme. shellf reads Windows Terminal colour schemes \
         (.json), iTerm2 colour presets (.itermcolors), base16 schemes (.yaml) and its own \
         themes (.toml)."
    )]
    NotATheme,
    #[error("This Windows Terminal file has no colour schemes in it.")]
    NoSchemes,
    #[error("The colour \u{201c}{0}\u{201d} is missing or is not a colour like #1e1e2e.")]
    MissingColor(String),
}

/// The file formats themes can be written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    /// Our own `.toml`.
    Shellf,
    /// One Windows Terminal colour scheme object (`.json`), ready to paste into `"schemes"`.
    WindowsTerminal,
    /// iTerm2 colour preset (`.itermcolors`).
    Iterm2,
    /// base16 scheme (`.yaml`). Lossy: base16 has no separate bright colours.
    Base16,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 4] = [
        ExportFormat::Shellf,
        ExportFormat::WindowsTerminal,
        ExportFormat::Iterm2,
        ExportFormat::Base16,
    ];

    /// File extension without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Shellf => "toml",
            ExportFormat::WindowsTerminal => "json",
            ExportFormat::Iterm2 => "itermcolors",
            ExportFormat::Base16 => "yaml",
        }
    }

    /// Shown on the export buttons.
    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Shellf => "shellf theme (.toml)",
            ExportFormat::WindowsTerminal => "Windows Terminal (.json)",
            ExportFormat::Iterm2 => "iTerm2 (.itermcolors)",
            ExportFormat::Base16 => "base16 (.yaml)",
        }
    }
}

/// Writes `theme` in `format`.
pub fn export(theme: &Theme, format: ExportFormat) -> String {
    match format {
        ExportFormat::Shellf => theme.to_toml(),
        ExportFormat::WindowsTerminal => export_windows_terminal(theme),
        ExportFormat::Iterm2 => export_iterm2(theme),
        ExportFormat::Base16 => export_base16(theme),
    }
}

/// Reads every theme in a file. `file_name` picks the format by its extension (the content
/// decides when the extension is unknown) and names an iTerm2 preset, which has no name
/// inside.
pub fn import(bytes: &[u8], file_name: &str) -> Result<Vec<Theme>, ImportError> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(ImportError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ImportError::NotText)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (stem, ext) = match file_name.rsplit_once('.') {
        Some((stem, ext)) => (stem, ext.to_ascii_lowercase()),
        None => (file_name, String::new()),
    };
    let stem = stem.rsplit(['/', '\\']).next().unwrap_or(stem);
    match ext.as_str() {
        "json" => import_windows_terminal(text),
        "itermcolors" | "plist" | "xml" => import_iterm2(text, stem).map(|t| vec![t]),
        "yaml" | "yml" => import_base16(text, stem).map(|t| vec![t]),
        "toml" => Theme::from_toml(text).map(|t| vec![t]),
        _ => {
            let trimmed = text.trim_start();
            if trimmed.starts_with('<') {
                import_iterm2(text, stem).map(|t| vec![t])
            } else if trimmed.starts_with('{') || trimmed.starts_with('[') {
                import_windows_terminal(text)
            } else if text.contains("base00") {
                import_base16(text, stem).map(|t| vec![t])
            } else {
                Theme::from_toml(text).map(|t| vec![t])
            }
        }
    }
}

// ----- Windows Terminal -----

const WT_ANSI: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "purple",
    "cyan",
    "white",
    "brightBlack",
    "brightRed",
    "brightGreen",
    "brightYellow",
    "brightBlue",
    "brightPurple",
    "brightCyan",
    "brightWhite",
];

/// One scheme object, an array of them, or a whole `settings.json` with `"schemes"`.
pub fn import_windows_terminal(text: &str) -> Result<Vec<Theme>, ImportError> {
    let value = json::parse(text).ok_or(ImportError::NotATheme)?;
    let schemes: Vec<&Value> = match &value {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => match value.get("schemes") {
            Some(Value::Array(items)) => items.iter().collect(),
            Some(_) => return Err(ImportError::NoSchemes),
            None if value.get("profiles").is_some() => return Err(ImportError::NoSchemes),
            None => vec![&value],
        },
        _ => return Err(ImportError::NotATheme),
    };
    if schemes.is_empty() {
        return Err(ImportError::NoSchemes);
    }
    schemes.into_iter().map(wt_scheme).collect()
}

fn wt_scheme(v: &Value) -> Result<Theme, ImportError> {
    if !matches!(v, Value::Object(_)) {
        return Err(ImportError::NotATheme);
    }
    let colour = |key: &str| v.get(key).and_then(Value::as_str).and_then(parse_colour);
    let required = |key: &str| colour(key).ok_or_else(|| ImportError::MissingColor(key.into()));
    let name = v.get("name").and_then(Value::as_str).unwrap_or("");
    let foreground = required("foreground")?;
    let background = required("background")?;
    let mut ansi = [RgbColor::default(); 16];
    for (slot, key) in ansi.iter_mut().zip(WT_ANSI) {
        *slot = match colour(key) {
            Some(c) => c,
            // Some exporters write "magenta" instead of "purple".
            None => colour(&key.replace("urple", "agenta").replace("Purple", "Magenta"))
                .ok_or_else(|| ImportError::MissingColor(key.into()))?,
        };
    }
    Ok(Theme {
        name: Theme::clean_name(name),
        foreground,
        background,
        cursor: colour("cursorColor").unwrap_or(foreground),
        // Windows Terminal's default selection is white (drawn see-through).
        selection_background: colour("selectionBackground").unwrap_or(crate::color::WHITE),
        ansi,
    })
}

/// `#rrggbb` or `#rgb`; Windows Terminal also writes `#rrggbbaa` (alpha ignored).
fn parse_colour(text: &str) -> Option<RgbColor> {
    let t = text.trim();
    let hex = t.strip_prefix('#').unwrap_or(t);
    let hex = if hex.len() == 8 { &hex[..6] } else { hex };
    RgbColor::parse_hex(hex).ok()
}

fn export_windows_terminal(t: &Theme) -> String {
    let mut out = String::from("{\n");
    let mut line = |key: &str, value: String, last: bool| {
        let comma = if last { "" } else { "," };
        let _ = writeln!(out, "    {}: {}{comma}", json::quote(key), value);
    };
    line("name", json::quote(&t.name), false);
    let hex = |c: RgbColor| json::quote(&c.to_hex().to_uppercase());
    line("foreground", hex(t.foreground), false);
    line("background", hex(t.background), false);
    line("cursorColor", hex(t.cursor), false);
    line("selectionBackground", hex(t.selection_background), false);
    for (i, key) in WT_ANSI.iter().enumerate() {
        line(key, hex(t.ansi[i]), i == 15);
    }
    out.push_str("}\n");
    out
}

// ----- iTerm2 -----

#[derive(Debug, PartialEq)]
enum Token {
    Open(String),
    Close(String),
    Empty(String),
    Text(String),
}

fn xml_tokens(text: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("<!--") {
            let end = after.find("-->")?;
            rest = &after[end + 3..];
        } else if rest.starts_with("<?") || rest.starts_with("<!") {
            let end = rest.find('>')?;
            rest = &rest[end + 1..];
        } else if let Some(after) = rest.strip_prefix('<') {
            let end = after.find('>')?;
            let tag = after[..end].trim();
            rest = &after[end + 1..];
            if let Some(name) = tag.strip_prefix('/') {
                tokens.push(Token::Close(name.trim().to_string()));
            } else if let Some(name) = tag.strip_suffix('/') {
                tokens.push(Token::Empty(tag_name(name)));
            } else {
                tokens.push(Token::Open(tag_name(tag)));
            }
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            let raw = &rest[..end];
            rest = &rest[end..];
            if !raw.trim().is_empty() {
                tokens.push(Token::Text(unescape_xml(raw.trim())));
            }
        }
        if tokens.len() > 100_000 {
            return None;
        }
    }
    Some(tokens)
}

fn tag_name(tag: &str) -> String {
    tag.split_whitespace().next().unwrap_or("").to_string()
}

fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[derive(Debug)]
enum Plist {
    Dict(Vec<(String, Plist)>),
    Other(String),
}

struct PlistReader {
    tokens: std::vec::IntoIter<Token>,
}

impl PlistReader {
    fn value(&mut self, open: Token, depth: usize) -> Option<Plist> {
        if depth > 32 {
            return None;
        }
        match open {
            Token::Open(name) if name == "dict" => {
                let mut entries = Vec::new();
                loop {
                    match self.tokens.next()? {
                        Token::Close(n) if n == "dict" => return Some(Plist::Dict(entries)),
                        Token::Open(n) if n == "key" => {
                            let key = match self.tokens.next()? {
                                Token::Text(t) => {
                                    self.tokens.next()?; // </key>
                                    t
                                }
                                Token::Close(_) => String::new(),
                                _ => return None,
                            };
                            let next = self.tokens.next()?;
                            entries.push((key, self.value(next, depth + 1)?));
                        }
                        _ => return None,
                    }
                }
            }
            Token::Open(name) if name == "array" => loop {
                match self.tokens.next()? {
                    Token::Close(n) if n == "array" => return Some(Plist::Other(String::new())),
                    other => {
                        self.value(other, depth + 1)?;
                    }
                }
            },
            Token::Open(name) => match self.tokens.next()? {
                Token::Text(t) => {
                    self.tokens.next()?; // closing tag
                    Some(Plist::Other(t))
                }
                Token::Close(n) if n == name => Some(Plist::Other(String::new())),
                _ => None,
            },
            Token::Empty(name) => Some(Plist::Other(name)),
            _ => None,
        }
    }
}

fn plist_get<'a>(entries: &'a [(String, Plist)], key: &str) -> Option<&'a Plist> {
    entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn iterm_colour(entries: &[(String, Plist)], key: &str) -> Option<RgbColor> {
    let Plist::Dict(colour) = plist_get(entries, key)? else {
        return None;
    };
    let component = |name: &str| -> Option<u8> {
        let Plist::Other(text) = plist_get(colour, name)? else {
            return None;
        };
        let v: f64 = text.trim().parse().ok()?;
        v.is_finite()
            .then(|| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    };
    Some(RgbColor::new(
        component("Red Component")?,
        component("Green Component")?,
        component("Blue Component")?,
    ))
}

/// An iTerm2 colour preset. It holds no name, so the file name is used.
pub fn import_iterm2(text: &str, name: &str) -> Result<Theme, ImportError> {
    let tokens = xml_tokens(text).ok_or(ImportError::NotATheme)?;
    let mut iter = tokens.into_iter();
    // Find the top-level dict (inside <plist>).
    let open = iter
        .by_ref()
        .find(|t| matches!(t, Token::Open(n) if n == "dict"))
        .ok_or(ImportError::NotATheme)?;
    let mut reader = PlistReader { tokens: iter };
    let Some(Plist::Dict(entries)) = reader.value(open, 0) else {
        return Err(ImportError::NotATheme);
    };
    let required = |key: &str| {
        iterm_colour(&entries, key).ok_or_else(|| ImportError::MissingColor(key.into()))
    };
    let foreground = required("Foreground Color")?;
    let background = required("Background Color")?;
    let mut ansi = [RgbColor::default(); 16];
    for (i, slot) in ansi.iter_mut().enumerate() {
        *slot = required(&format!("Ansi {i} Color"))?;
    }
    Ok(Theme {
        name: Theme::clean_name(name),
        foreground,
        background,
        cursor: iterm_colour(&entries, "Cursor Color").unwrap_or(foreground),
        selection_background: iterm_colour(&entries, "Selection Color")
            .unwrap_or_else(|| mix(background, foreground, 0.25)),
        ansi,
    })
}

fn export_iterm2(t: &Theme) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    let mut entry = |key: &str, c: RgbColor| {
        let _ = writeln!(out, "\t<key>{key}</key>\n\t<dict>");
        let _ = writeln!(out, "\t\t<key>Alpha Component</key>\n\t\t<real>1</real>");
        for (name, v) in [("Blue", c.b), ("Green", c.g), ("Red", c.r)] {
            let _ = writeln!(
                out,
                "\t\t<key>{name} Component</key>\n\t\t<real>{:.6}</real>",
                f64::from(v) / 255.0
            );
        }
        let _ = writeln!(
            out,
            "\t\t<key>Color Space</key>\n\t\t<string>sRGB</string>\n\t</dict>"
        );
    };
    for (i, c) in t.ansi.iter().enumerate() {
        entry(&format!("Ansi {i} Color"), *c);
    }
    entry("Background Color", t.background);
    entry("Bold Color", t.foreground);
    entry("Cursor Color", t.cursor);
    entry("Cursor Text Color", t.background);
    entry("Foreground Color", t.foreground);
    entry("Selected Text Color", t.foreground);
    entry("Selection Color", t.selection_background);
    out.push_str("</dict>\n</plist>\n");
    out
}

// ----- base16 -----

/// base16 slot for each ANSI colour (the usual base16-shell mapping).
const BASE16_ANSI: [usize; 16] = [
    0x00, 0x08, 0x0B, 0x0A, 0x0D, 0x0E, 0x0C, 0x05, 0x03, 0x08, 0x0B, 0x0A, 0x0D, 0x0E, 0x0C, 0x07,
];

/// A base16 scheme: flat `base00`...`base0F` plus `scheme` (classic) or `name` with a
/// `palette:` block (the newer tinted-theming layout).
pub fn import_base16(text: &str, fallback_name: &str) -> Result<Theme, ImportError> {
    let mut base: [Option<RgbColor>; 16] = [None; 16];
    let mut name = None;
    let mut seen_any = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().trim_matches(['"', '\'']);
        let value = yaml_scalar(value);
        if key == "scheme" || key == "name" {
            name = Some(value.to_string());
        } else if let Some(slot) = key.strip_prefix("base")
            && slot.len() == 2
            && let Ok(i) = usize::from_str_radix(slot, 16)
            && i < 16
        {
            seen_any = true;
            base[i] = parse_colour(value);
        }
    }
    if !seen_any {
        return Err(ImportError::NotATheme);
    }
    let get = |i: usize| base[i].ok_or_else(|| ImportError::MissingColor(format!("base{i:02X}")));
    let mut ansi = [RgbColor::default(); 16];
    for (slot, &b) in ansi.iter_mut().zip(BASE16_ANSI.iter()) {
        *slot = get(b)?;
    }
    Ok(Theme {
        name: Theme::clean_name(name.as_deref().unwrap_or(fallback_name)),
        foreground: get(0x05)?,
        background: get(0x00)?,
        cursor: get(0x05)?,
        selection_background: get(0x02)?,
        ansi,
    })
}

/// A YAML scalar value: quotes removed, or a trailing ` # comment` cut off.
fn yaml_scalar(value: &str) -> &str {
    let v = value.trim();
    for q in ['"', '\''] {
        if let Some(inner) = v.strip_prefix(q)
            && let Some(end) = inner.find(q)
        {
            return &inner[..end];
        }
    }
    match v.find(" #") {
        Some(i) => v[..i].trim(),
        None => v,
    }
}

fn export_base16(t: &Theme) -> String {
    let a = t.ansi;
    let base: [RgbColor; 16] = [
        t.background,
        mix(t.background, t.selection_background, 0.5),
        t.selection_background,
        a[8],
        mix(a[8], t.foreground, 0.5),
        t.foreground,
        mix(t.foreground, a[15], 0.5),
        a[15],
        a[1],
        mix(a[1], a[3], 0.5),
        a[3],
        a[2],
        a[6],
        a[4],
        a[5],
        mix(a[1], t.background, 0.3),
    ];
    let mut out = String::new();
    let _ = writeln!(out, "scheme: {}", yaml_quote(&t.name));
    let _ = writeln!(out, "author: \"exported from shellf\"");
    for (i, c) in base.iter().enumerate() {
        let _ = writeln!(out, "base{i:02X}: \"{}\"", &c.to_hex()[1..]);
    }
    out
}

fn yaml_quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "'"))
}

/// The suggested file name for exporting `theme`.
pub fn export_file_name(theme: &Theme, format: ExportFormat) -> String {
    format!(
        "{}.{}",
        crate::store::file_stem(&theme.name),
        format.extension()
    )
}

/// Every ANSI colour name, for error messages and the editor.
pub fn ansi_name(i: usize) -> &'static str {
    ANSI_NAMES.get(i).copied().unwrap_or("colour")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin_themes;

    const WT_SCHEME: &str = r##"{
        "name": "Test Scheme",
        "background": "#1E1E2E", "foreground": "#CDD6F4",
        "cursorColor": "#F5E0DC", "selectionBackground": "#585B70",
        "black": "#45475A", "red": "#F38BA8", "green": "#A6E3A1", "yellow": "#F9E2AF",
        "blue": "#89B4FA", "purple": "#F5C2E7", "cyan": "#94E2D5", "white": "#BAC2DE",
        "brightBlack": "#585B70", "brightRed": "#F38BA8", "brightGreen": "#A6E3A1",
        "brightYellow": "#F9E2AF", "brightBlue": "#89B4FA", "brightPurple": "#F5C2E7",
        "brightCyan": "#94E2D5", "brightWhite": "#A6ADC8"
    }"##;

    #[test]
    fn windows_terminal_single_array_and_settings() {
        let one = import(WT_SCHEME.as_bytes(), "x.json").expect("one");
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].name, "Test Scheme");
        assert_eq!(one[0].ansi[5], RgbColor::from_u32(0xf5c2e7));
        assert_eq!(one[0].background, RgbColor::from_u32(0x1e1e2e));

        let array = format!("[{WT_SCHEME}, {WT_SCHEME}]");
        assert_eq!(import(array.as_bytes(), "x.json").expect("array").len(), 2);

        let settings = format!(
            "// settings.json\n{{\"profiles\": {{\"list\": []}}, \"schemes\": [{WT_SCHEME},],}}"
        );
        assert_eq!(
            import(settings.as_bytes(), "settings.json")
                .expect("s")
                .len(),
            1
        );

        let none = "{\"profiles\": {}}";
        assert_eq!(
            import(none.as_bytes(), "x.json"),
            Err(ImportError::NoSchemes)
        );
        let broken = WT_SCHEME.replace("\"red\"", "\"rouge\"");
        assert_eq!(
            import(broken.as_bytes(), "x.json"),
            Err(ImportError::MissingColor("red".into()))
        );
    }

    #[test]
    fn every_format_round_trips() {
        for t in builtin_themes() {
            for format in [
                ExportFormat::Shellf,
                ExportFormat::WindowsTerminal,
                ExportFormat::Iterm2,
            ] {
                let text = export(&t, format);
                let file = export_file_name(&t, format);
                let back = import(text.as_bytes(), &file).expect("import");
                let mut expected = t.clone();
                if format == ExportFormat::Iterm2 {
                    // iTerm2 presets carry no name: the file name is used.
                    expected.name = crate::store::file_stem(&t.name);
                }
                assert_eq!(back, vec![expected], "{} {format:?}", t.name);
            }
            // base16 keeps the normal colours, foreground and background.
            let text = export(&t, ExportFormat::Base16);
            let back = import(text.as_bytes(), "x.yaml").expect("base16");
            assert_eq!(back[0].name, t.name);
            assert_eq!(back[0].foreground, t.foreground);
            assert_eq!(back[0].background, t.background);
            // (Black and white are base00 and base05 there, the background and foreground.)
            assert_eq!(back[0].ansi[1..7], t.ansi[1..7], "{}", t.name);
            assert_eq!(back[0].ansi[15], t.ansi[15]);
        }
    }

    #[test]
    fn iterm2_preset_from_a_real_layout() {
        let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
<!-- a comment -->
"#
        .to_string()
            + &(0..16)
                .map(|i| {
                    format!(
                        "<key>Ansi {i} Color</key><dict><key>Color Space</key><string>sRGB</string>\
                         <key>Red Component</key><real>1</real><key>Green Component</key>\
                         <real>0.5</real><key>Blue Component</key><integer>0</integer></dict>"
                    )
                })
                .collect::<String>()
            + "<key>Background Color</key><dict><key>Red Component</key><real>0</real>\
               <key>Green Component</key><real>0</real><key>Blue Component</key><real>0</real></dict>\
               <key>Foreground Color</key><dict><key>Red Component</key><real>1</real>\
               <key>Green Component</key><real>1</real><key>Blue Component</key><real>1</real></dict>\
               <key>Some Flag</key><true/><key>List</key><array><string>a</string></array>\
               </dict></plist>";
        let t = &import(text.as_bytes(), "C:\\themes\\Orange Thing.itermcolors").expect("t")[0];
        assert_eq!(t.name, "Orange Thing");
        assert_eq!(t.ansi[3], RgbColor::new(255, 128, 0));
        assert_eq!(t.cursor, RgbColor::new(255, 255, 255));
        assert!(import(b"<plist><dict>", "x.itermcolors").is_err());
    }

    #[test]
    fn base16_classic_and_tinted_layouts() {
        let classic = "scheme: \"Ocean\" # name\nauthor: someone\n".to_string()
            + &(0..16)
                .map(|i| format!("base{i:02X}: \"{:02x}{:02x}{:02x}\"\n", i * 16, i * 8, i))
                .collect::<String>();
        let t = &import(classic.as_bytes(), "ocean.yaml").expect("classic")[0];
        assert_eq!(t.name, "Ocean");
        assert_eq!(t.background, RgbColor::new(0, 0, 0));
        assert_eq!(t.foreground, RgbColor::new(0x50, 0x28, 5));
        assert_eq!(t.ansi[1], RgbColor::new(0x80, 0x40, 8));
        let tinted = "system: \"base16\"\nname: 'Tinted'\npalette:\n".to_string()
            + &(0..16)
                .map(|i| format!("  base{i:02X}: \"#{:02x}0000\"\n", i))
                .collect::<String>();
        let t = &import(tinted.as_bytes(), "t.yml").expect("tinted")[0];
        assert_eq!(t.name, "Tinted");
        assert_eq!(t.ansi[15], RgbColor::new(7, 0, 0));
        let missing = classic.replace("base0D", "baseZZ");
        assert_eq!(
            import(missing.as_bytes(), "o.yaml"),
            Err(ImportError::MissingColor("base0D".into()))
        );
    }

    #[test]
    fn refuses_junk_and_sniffs_unknown_extensions() {
        assert_eq!(
            import(&[0xff, 0xfe, 0x00], "x.json"),
            Err(ImportError::NotText)
        );
        assert_eq!(import(b"hello", "x.txt"), Err(ImportError::NotATheme));
        let big = vec![b' '; MAX_FILE_BYTES as usize + 1];
        assert_eq!(import(&big, "x.json"), Err(ImportError::TooLarge));
        assert_eq!(
            import(WT_SCHEME.as_bytes(), "noext").expect("sniff").len(),
            1
        );
        // Error texts never quote the file.
        let err = import(b"{\"secret-looking\": 1}", "x.json").unwrap_err();
        assert!(!err.to_string().contains("secret-looking"));
    }
}

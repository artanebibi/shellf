//! Turns keys, mouse events, paste and focus changes into the bytes an xterm-compatible
//! terminal sends to the server (`TERM=xterm-256color`). Pure functions: easy to test.

use crate::terminal::GridPoint;

/// Terminal modes that change how input is encoded (set by the remote program).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    /// DECCKM: arrow keys send `ESC O A` instead of `ESC [ A`.
    pub app_cursor: bool,
    /// DECKPAM: the keypad sends application sequences.
    pub app_keypad: bool,
    /// Bracketed paste (mode 2004).
    pub bracketed_paste: bool,
    /// Which mouse events the program wants (modes 1000/1002/1003).
    pub mouse: MouseReporting,
    /// How mouse positions are encoded (modes 1005/1006).
    pub mouse_encoding: MouseEncoding,
    /// The alternate screen is active (mode 1049 and friends).
    pub alt_screen: bool,
    /// Mouse wheel sends arrow keys on the alternate screen (mode 1007).
    pub alternate_scroll: bool,
    /// The program wants focus in/out reports (mode 1004).
    pub focus_reporting: bool,
}

/// Mouse events the remote program asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseReporting {
    /// None: the mouse selects text locally.
    #[default]
    Off,
    /// Presses and releases (1000).
    Click,
    /// Plus motion while a button is held (1002).
    Drag,
    /// Plus all motion (1003).
    Motion,
}

/// Mouse position encoding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseEncoding {
    /// X10 bytes (positions up to 223).
    #[default]
    Default,
    /// UTF-8 extended (1005).
    Utf8,
    /// SGR (1006), used by vim, htop and tmux.
    Sgr,
}

/// A key the terminal knows how to encode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A printable character (after the keyboard layout and Shift were applied).
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// F1 to F24.
    F(u8),
}

/// Modifier keys held with a key or mouse event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// What Backspace sends (spec F2 "Keys").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackspaceMode {
    /// DEL, `^?` (0x7f), like xterm and OpenSSH.
    #[default]
    Delete,
    /// `^H` (0x08).
    CtrlH,
}

/// Encodes a key press, or `None` when the key sends nothing (the app may then use it as a
/// shortcut). Ctrl+letter gives the control character, Alt adds an ESC prefix, and
/// modified arrows and function keys use the xterm `CSI 1;m` form.
pub fn encode_key(
    key: Key,
    mods: Mods,
    modes: &Modes,
    backspace: BackspaceMode,
) -> Option<Vec<u8>> {
    let _ = (key, mods, modes, backspace);
    unimplemented!("term worker")
}

/// Encodes pasted text: line breaks become carriage returns, and with bracketed paste the
/// text is wrapped in `ESC [200~` ... `ESC [201~` after removing any bracket markers inside
/// it (so pasted text cannot end the paste early and run commands).
pub fn encode_paste(text: &str, modes: &Modes) -> Vec<u8> {
    let _ = (text, modes);
    unimplemented!("term worker")
}

/// True when pasting `text` would send more than one line (spec F3: ask first).
pub fn is_multiline(text: &str) -> bool {
    let _ = text;
    unimplemented!("term worker")
}

/// A mouse button, including wheel steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

/// What the mouse did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    /// Movement; `button` is the held button, if any.
    Motion,
}

/// One mouse event over the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseEvent {
    pub button: Option<MouseButton>,
    pub action: MouseAction,
    pub point: GridPoint,
    pub mods: Mods,
}

/// Encodes a mouse event for the program, or `None` when the program does not want it (then
/// the app handles it locally: selection, scrolling).
pub fn encode_mouse(event: &MouseEvent, modes: &Modes) -> Option<Vec<u8>> {
    let _ = (event, modes);
    unimplemented!("term worker")
}

/// Encodes a focus change (`ESC [I` / `ESC [O`) when the program asked for focus reports.
pub fn encode_focus(focused: bool, modes: &Modes) -> Option<Vec<u8>> {
    let _ = (focused, modes);
    unimplemented!("term worker")
}

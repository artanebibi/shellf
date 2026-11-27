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

/// The xterm modifier parameter: 1 + Shift (1) + Alt (2) + Ctrl (4).
fn modifier_param(mods: Mods) -> u8 {
    1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl)
}

fn has_mods(mods: Mods) -> bool {
    mods.shift || mods.alt || mods.ctrl
}

/// Keys with a final letter: `CSI X` / `SS3 X`, or `CSI 1 ; m X` with modifiers.
fn letter_key(letter: u8, mods: Mods, ss3: bool) -> Vec<u8> {
    if has_mods(mods) {
        format!("\x1b[1;{}{}", modifier_param(mods), letter as char).into_bytes()
    } else if ss3 {
        vec![0x1b, b'O', letter]
    } else {
        vec![0x1b, b'[', letter]
    }
}

/// Keys of the form `CSI n ~`, or `CSI n ; m ~` with modifiers.
fn tilde_key(number: u8, mods: Mods) -> Vec<u8> {
    if has_mods(mods) {
        format!("\x1b[{number};{}~", modifier_param(mods)).into_bytes()
    } else {
        format!("\x1b[{number}~").into_bytes()
    }
}

/// The C0 control code xterm sends for Ctrl plus this character, if any.
fn ctrl_code(c: char) -> Option<u8> {
    Some(match c {
        '@' | ' ' | '2' => 0x00,
        'a'..='z' => c as u8 - b'a' + 1,
        'A'..='Z' => c as u8 - b'A' + 1,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '~' | '6' => 0x1e,
        '_' | '/' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

fn with_alt(alt: bool, mut bytes: Vec<u8>) -> Vec<u8> {
    if alt {
        bytes.insert(0, 0x1b);
    }
    bytes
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
    let bytes = match key {
        Key::Char(c) => {
            let base = match (mods.ctrl, ctrl_code(c)) {
                (true, Some(code)) => vec![code],
                _ => c.to_string().into_bytes(),
            };
            with_alt(mods.alt, base)
        }
        Key::Enter => with_alt(mods.alt, vec![b'\r']),
        Key::Tab if mods.shift => b"\x1b[Z".to_vec(),
        Key::Tab => with_alt(mods.alt, vec![b'\t']),
        Key::Escape => with_alt(mods.alt, vec![0x1b]),
        Key::Backspace => {
            // Ctrl+Backspace sends the other code, as in xterm.
            let del = matches!(backspace, BackspaceMode::Delete) != mods.ctrl;
            with_alt(mods.alt, vec![if del { 0x7f } else { 0x08 }])
        }
        Key::Up => letter_key(b'A', mods, modes.app_cursor),
        Key::Down => letter_key(b'B', mods, modes.app_cursor),
        Key::Right => letter_key(b'C', mods, modes.app_cursor),
        Key::Left => letter_key(b'D', mods, modes.app_cursor),
        Key::Home => letter_key(b'H', mods, modes.app_cursor),
        Key::End => letter_key(b'F', mods, modes.app_cursor),
        Key::Insert => tilde_key(2, mods),
        Key::Delete => tilde_key(3, mods),
        Key::PageUp => tilde_key(5, mods),
        Key::PageDown => tilde_key(6, mods),
        Key::F(n @ 1..=24) => {
            // F13-F24 are Shift+F1-F12, as in xterm's terminfo (kf13 = CSI 1;2P).
            let (n, mods) = if n > 12 {
                (
                    n - 12,
                    Mods {
                        shift: true,
                        ..mods
                    },
                )
            } else {
                (n, mods)
            };
            match n {
                1 => letter_key(b'P', mods, true),
                2 => letter_key(b'Q', mods, true),
                3 => letter_key(b'R', mods, true),
                4 => letter_key(b'S', mods, true),
                5 => tilde_key(15, mods),
                6 => tilde_key(17, mods),
                7 => tilde_key(18, mods),
                8 => tilde_key(19, mods),
                9 => tilde_key(20, mods),
                10 => tilde_key(21, mods),
                11 => tilde_key(23, mods),
                _ => tilde_key(24, mods),
            }
        }
        Key::F(_) => return None,
    };
    Some(bytes)
}

const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";

/// Encodes pasted text: line breaks become carriage returns, and with bracketed paste the
/// text is wrapped in `ESC [200~` ... `ESC [201~` after removing any bracket markers inside
/// it (so pasted text cannot end the paste early and run commands).
pub fn encode_paste(text: &str, modes: &Modes) -> Vec<u8> {
    let mut body = text.replace("\r\n", "\r").replace('\n', "\r");
    // Removing one marker can join the pieces of another, so repeat until none is left.
    while body.contains(PASTE_START) || body.contains(PASTE_END) {
        body = body.replace(PASTE_START, "").replace(PASTE_END, "");
    }
    if modes.bracketed_paste {
        format!("{PASTE_START}{body}{PASTE_END}").into_bytes()
    } else {
        body.into_bytes()
    }
}

/// True when pasting `text` would send more than one line (spec F3: ask first).
/// Line breaks at the very end do not count: `ls\n` is one line.
pub fn is_multiline(text: &str) -> bool {
    text.trim_end_matches(['\r', '\n']).contains(['\r', '\n'])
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

fn button_code(button: MouseButton) -> u32 {
    match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
    }
}

fn is_wheel(button: Option<MouseButton>) -> bool {
    matches!(button, Some(MouseButton::WheelUp | MouseButton::WheelDown))
}

/// Encodes a mouse event for the program, or `None` when the program does not want it (then
/// the app handles it locally: selection, scrolling).
pub fn encode_mouse(event: &MouseEvent, modes: &Modes) -> Option<Vec<u8>> {
    let wanted = match (modes.mouse, event.action) {
        (MouseReporting::Off, _) => false,
        // Wheel steps are reported as presses only.
        (_, MouseAction::Release) => !is_wheel(event.button),
        (_, MouseAction::Press) => event.button.is_some(),
        (MouseReporting::Motion, MouseAction::Motion) => !is_wheel(event.button),
        (MouseReporting::Drag, MouseAction::Motion) => {
            event.button.is_some() && !is_wheel(event.button)
        }
        (MouseReporting::Click, MouseAction::Motion) => false,
    };
    if !wanted {
        return None;
    }

    let mut code = match (event.action, event.button) {
        // Plain X10/UTF-8 encodings cannot say which button went up.
        (MouseAction::Release, _) if modes.mouse_encoding != MouseEncoding::Sgr => 3,
        (_, Some(button)) => button_code(button),
        (_, None) => 3,
    };
    if event.action == MouseAction::Motion {
        code += 32;
    }
    if event.mods.shift {
        code += 4;
    }
    if event.mods.alt {
        code += 8;
    }
    if event.mods.ctrl {
        code += 16;
    }

    let x = u32::from(event.point.col) + 1;
    let y = u32::from(event.point.row) + 1;
    match modes.mouse_encoding {
        MouseEncoding::Sgr => {
            let end = if event.action == MouseAction::Release {
                'm'
            } else {
                'M'
            };
            Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes())
        }
        MouseEncoding::Default => {
            let byte = |v: u32| u8::try_from(v + 32).ok();
            Some(vec![0x1b, b'[', b'M', byte(code)?, byte(x)?, byte(y)?])
        }
        MouseEncoding::Utf8 => {
            let mut out = b"\x1b[M".to_vec();
            for v in [code, x, y] {
                // Positions above 2015 do not fit in two UTF-8 bytes; xterm sends nothing.
                if v + 32 > 0x7ff {
                    return None;
                }
                let c = char::from_u32(v + 32)?;
                let mut buf = [0; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            Some(out)
        }
    }
}

/// Encodes a focus change (`ESC [I` / `ESC [O`) when the program asked for focus reports.
pub fn encode_focus(focused: bool, modes: &Modes) -> Option<Vec<u8>> {
    if !modes.focus_reporting {
        return None;
    }
    Some(if focused {
        b"\x1b[I".to_vec()
    } else {
        b"\x1b[O".to_vec()
    })
}

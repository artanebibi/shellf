//! Input encoding, checked against xterm's sequences (ctlseqs: "PC-Style Function Keys",
//! "Mouse Tracking", "Bracketed Paste Mode", "FocusIn/FocusOut").

use shellf_term::GridPoint;
use shellf_term::input::*;

const NONE: Mods = Mods {
    shift: false,
    ctrl: false,
    alt: false,
};
const SHIFT: Mods = Mods {
    shift: true,
    ..NONE
};
const CTRL: Mods = Mods { ctrl: true, ..NONE };
const ALT: Mods = Mods { alt: true, ..NONE };

fn key(k: Key, mods: Mods) -> Vec<u8> {
    encode_key(k, mods, &Modes::default(), BackspaceMode::Delete).unwrap()
}

fn app_key(k: Key) -> Vec<u8> {
    let modes = Modes {
        app_cursor: true,
        ..Modes::default()
    };
    encode_key(k, NONE, &modes, BackspaceMode::Delete).unwrap()
}

#[test]
fn printable_characters_pass_through() {
    assert_eq!(key(Key::Char('a'), NONE), b"a");
    assert_eq!(key(Key::Char('A'), SHIFT), b"A");
    assert_eq!(key(Key::Char('é'), NONE), "é".as_bytes());
}

#[test]
fn ctrl_gives_c0_codes() {
    // Ctrl+A = SOH (0x01) ... Ctrl+Z = SUB (0x1a), shifted or not.
    assert_eq!(key(Key::Char('a'), CTRL), [0x01]);
    assert_eq!(key(Key::Char('c'), CTRL), [0x03]);
    assert_eq!(key(Key::Char('Z'), CTRL), [0x1a]);
    // Ctrl+Space and Ctrl+@ = NUL.
    assert_eq!(key(Key::Char(' '), CTRL), [0x00]);
    assert_eq!(key(Key::Char('@'), CTRL), [0x00]);
    // Ctrl+[ = ESC, Ctrl+\ = FS, Ctrl+] = GS, Ctrl+^ = RS, Ctrl+_ = US.
    assert_eq!(key(Key::Char('['), CTRL), [0x1b]);
    assert_eq!(key(Key::Char('\\'), CTRL), [0x1c]);
    assert_eq!(key(Key::Char(']'), CTRL), [0x1d]);
    assert_eq!(key(Key::Char('^'), CTRL), [0x1e]);
    assert_eq!(key(Key::Char('_'), CTRL), [0x1f]);
    // Ctrl+? = DEL; Ctrl+2..8 like VT220 / xterm.
    assert_eq!(key(Key::Char('?'), CTRL), [0x7f]);
    assert_eq!(key(Key::Char('2'), CTRL), [0x00]);
    assert_eq!(key(Key::Char('6'), CTRL), [0x1e]);
    // Characters without a control code are sent as they are.
    assert_eq!(key(Key::Char('1'), CTRL), b"1");
}

#[test]
fn alt_adds_an_esc_prefix() {
    assert_eq!(key(Key::Char('x'), ALT), b"\x1bx");
    let ctrl_alt = Mods {
        ctrl: true,
        alt: true,
        ..NONE
    };
    assert_eq!(key(Key::Char('x'), ctrl_alt), [0x1b, 0x18]);
    assert_eq!(key(Key::Enter, ALT), b"\x1b\r");
}

#[test]
fn enter_tab_escape() {
    // Enter = CR, Tab = HT, Shift+Tab = CSI Z (back tab), Escape = ESC.
    assert_eq!(key(Key::Enter, NONE), b"\r");
    assert_eq!(key(Key::Tab, NONE), b"\t");
    assert_eq!(key(Key::Tab, SHIFT), b"\x1b[Z");
    assert_eq!(key(Key::Escape, NONE), b"\x1b");
}

#[test]
fn backspace_follows_the_setting() {
    let modes = Modes::default();
    // DEL (^?) by default, BS (^H) when set; Ctrl swaps them as in xterm.
    assert_eq!(
        encode_key(Key::Backspace, NONE, &modes, BackspaceMode::Delete).unwrap(),
        [0x7f]
    );
    assert_eq!(
        encode_key(Key::Backspace, NONE, &modes, BackspaceMode::CtrlH).unwrap(),
        [0x08]
    );
    assert_eq!(
        encode_key(Key::Backspace, CTRL, &modes, BackspaceMode::Delete).unwrap(),
        [0x08]
    );
    assert_eq!(
        encode_key(Key::Backspace, ALT, &modes, BackspaceMode::Delete).unwrap(),
        [0x1b, 0x7f]
    );
}

#[test]
fn arrows_normal_application_and_modified() {
    // Normal mode: CSI A..D; DECCKM: SS3 A..D.
    assert_eq!(key(Key::Up, NONE), b"\x1b[A");
    assert_eq!(key(Key::Down, NONE), b"\x1b[B");
    assert_eq!(key(Key::Right, NONE), b"\x1b[C");
    assert_eq!(key(Key::Left, NONE), b"\x1b[D");
    assert_eq!(app_key(Key::Up), b"\x1bOA");
    assert_eq!(app_key(Key::Left), b"\x1bOD");
    // Modified: CSI 1 ; m X with m = 1 + shift + 2 alt + 4 ctrl.
    assert_eq!(key(Key::Up, SHIFT), b"\x1b[1;2A");
    assert_eq!(key(Key::Left, ALT), b"\x1b[1;3D");
    assert_eq!(key(Key::Right, CTRL), b"\x1b[1;5C");
    let all = Mods {
        shift: true,
        ctrl: true,
        alt: true,
    };
    assert_eq!(key(Key::Down, all), b"\x1b[1;8B");
}

#[test]
fn editing_keys_with_modifiers() {
    // Home/End: CSI H / CSI F (SS3 H / SS3 F with DECCKM), CSI 1;m H with modifiers.
    assert_eq!(key(Key::Home, NONE), b"\x1b[H");
    assert_eq!(key(Key::End, NONE), b"\x1b[F");
    assert_eq!(app_key(Key::Home), b"\x1bOH");
    assert_eq!(key(Key::End, CTRL), b"\x1b[1;5F");
    // Insert 2~, Delete 3~, PageUp 5~, PageDown 6~; CSI n ; m ~ with modifiers.
    assert_eq!(key(Key::Insert, NONE), b"\x1b[2~");
    assert_eq!(key(Key::Delete, NONE), b"\x1b[3~");
    assert_eq!(key(Key::PageUp, NONE), b"\x1b[5~");
    assert_eq!(key(Key::PageDown, NONE), b"\x1b[6~");
    assert_eq!(key(Key::Delete, SHIFT), b"\x1b[3;2~");
    assert_eq!(key(Key::PageUp, CTRL), b"\x1b[5;5~");
}

#[test]
fn function_keys() {
    // F1-F4: SS3 P..S; with modifiers CSI 1 ; m P..S.
    assert_eq!(key(Key::F(1), NONE), b"\x1bOP");
    assert_eq!(key(Key::F(4), NONE), b"\x1bOS");
    assert_eq!(key(Key::F(1), SHIFT), b"\x1b[1;2P");
    assert_eq!(key(Key::F(3), CTRL), b"\x1b[1;5R");
    // F5-F12: CSI 15/17/18/19/20/21/23/24 ~.
    let codes = [15, 17, 18, 19, 20, 21, 23, 24];
    for (i, code) in codes.iter().enumerate() {
        let f = 5 + i as u8;
        assert_eq!(
            key(Key::F(f), NONE),
            format!("\x1b[{code}~").into_bytes(),
            "F{f}"
        );
    }
    assert_eq!(key(Key::F(5), ALT), b"\x1b[15;3~");
    assert_eq!(key(Key::F(12), CTRL), b"\x1b[24;5~");
    // F13-F24 = Shift+F1..F12 (xterm terminfo kf13 = CSI 1;2P, kf24 = CSI 24;2~).
    assert_eq!(key(Key::F(13), NONE), b"\x1b[1;2P");
    assert_eq!(key(Key::F(17), NONE), b"\x1b[15;2~");
    assert_eq!(key(Key::F(24), NONE), b"\x1b[24;2~");
    assert_eq!(key(Key::F(13), CTRL), b"\x1b[1;6P");
    let modes = Modes::default();
    assert_eq!(
        encode_key(Key::F(0), NONE, &modes, BackspaceMode::Delete),
        None
    );
    assert_eq!(
        encode_key(Key::F(25), NONE, &modes, BackspaceMode::Delete),
        None
    );
}

#[test]
fn paste_turns_line_breaks_into_cr() {
    let modes = Modes::default();
    assert_eq!(encode_paste("a\nb\r\nc\rd", &modes), b"a\rb\rc\rd");
}

#[test]
fn bracketed_paste_wraps_and_strips_markers() {
    let modes = Modes {
        bracketed_paste: true,
        ..Modes::default()
    };
    // Mode 2004: ESC [200~ text ESC [201~.
    assert_eq!(encode_paste("ls\n", &modes), b"\x1b[200~ls\r\x1b[201~");
    // A marker inside the text cannot end the paste early, even when built from pieces.
    assert_eq!(
        encode_paste("a\x1b[201~rm -rf x\n\x1b[20\x1b[201~1~b", &modes),
        b"\x1b[200~arm -rf x\rb\x1b[201~"
    );
    assert_eq!(encode_paste("x\x1b[200~y", &Modes::default()), b"xy");
}

#[test]
fn multiline_paste_detection() {
    assert!(!is_multiline("ls -la"));
    assert!(!is_multiline("ls -la\n"));
    assert!(!is_multiline("ls\r\n"));
    assert!(is_multiline("ls\nrm x"));
    assert!(is_multiline("a\rb"));
    assert!(!is_multiline(""));
}

fn mouse(button: Option<MouseButton>, action: MouseAction, col: u16, row: u16) -> MouseEvent {
    MouseEvent {
        button,
        action,
        point: GridPoint { col, row },
        mods: NONE,
    }
}

fn modes(mouse: MouseReporting, mouse_encoding: MouseEncoding) -> Modes {
    Modes {
        mouse,
        mouse_encoding,
        ..Modes::default()
    }
}

#[test]
fn mouse_off_is_handled_locally() {
    let ev = mouse(Some(MouseButton::Left), MouseAction::Press, 0, 0);
    assert_eq!(encode_mouse(&ev, &Modes::default()), None);
}

#[test]
fn mouse_x10_encoding() {
    let m = modes(MouseReporting::Click, MouseEncoding::Default);
    // CSI M Cb Cx Cy, each + 32, positions 1-based: left press at (0,0) = CSI M SP ! !.
    let press = mouse(Some(MouseButton::Left), MouseAction::Press, 0, 0);
    assert_eq!(encode_mouse(&press, &m).unwrap(), b"\x1b[M !!");
    // Release is button 3.
    let release = mouse(Some(MouseButton::Left), MouseAction::Release, 9, 4);
    assert_eq!(encode_mouse(&release, &m).unwrap(), b"\x1b[M#*%");
    // Right press with Shift+Ctrl: 2 + 4 + 16 = 22.
    let mut right = mouse(Some(MouseButton::Right), MouseAction::Press, 1, 1);
    right.mods = Mods {
        shift: true,
        ctrl: true,
        alt: false,
    };
    assert_eq!(
        encode_mouse(&right, &m).unwrap(),
        [0x1b, b'[', b'M', 22 + 32, 34, 34]
    );
    // Positions beyond 223 cannot be sent.
    let far = mouse(Some(MouseButton::Left), MouseAction::Press, 223, 0);
    assert_eq!(encode_mouse(&far, &m), None);
    let edge = mouse(Some(MouseButton::Left), MouseAction::Press, 222, 0);
    assert_eq!(
        encode_mouse(&edge, &m).unwrap(),
        [0x1b, b'[', b'M', 32, 255, 33]
    );
}

#[test]
fn mouse_utf8_encoding() {
    let m = modes(MouseReporting::Click, MouseEncoding::Utf8);
    // Mode 1005: values above 127 are UTF-8 encoded: x = 300 -> 301 + 32 = U+014D.
    let ev = mouse(Some(MouseButton::Middle), MouseAction::Press, 300, 0);
    let mut expected = b"\x1b[M!".to_vec();
    expected.extend("\u{14d}!".as_bytes());
    assert_eq!(encode_mouse(&ev, &m).unwrap(), expected);
}

#[test]
fn mouse_sgr_encoding() {
    let m = modes(MouseReporting::Click, MouseEncoding::Sgr);
    // Mode 1006: CSI < b ; x ; y M (press) or m (release, same button).
    let press = mouse(Some(MouseButton::Left), MouseAction::Press, 4, 2);
    assert_eq!(encode_mouse(&press, &m).unwrap(), b"\x1b[<0;5;3M");
    let release = mouse(Some(MouseButton::Right), MouseAction::Release, 4, 2);
    assert_eq!(encode_mouse(&release, &m).unwrap(), b"\x1b[<2;5;3m");
    let mut alt = mouse(Some(MouseButton::Middle), MouseAction::Press, 500, 300);
    alt.mods = ALT;
    assert_eq!(encode_mouse(&alt, &m).unwrap(), b"\x1b[<9;501;301M");
}

#[test]
fn mouse_wheel() {
    let m = modes(MouseReporting::Click, MouseEncoding::Sgr);
    // Wheel up = button 64, down = 65; only presses.
    let up = mouse(Some(MouseButton::WheelUp), MouseAction::Press, 0, 0);
    assert_eq!(encode_mouse(&up, &m).unwrap(), b"\x1b[<64;1;1M");
    let down = mouse(Some(MouseButton::WheelDown), MouseAction::Press, 0, 0);
    assert_eq!(encode_mouse(&down, &m).unwrap(), b"\x1b[<65;1;1M");
    let x10 = modes(MouseReporting::Click, MouseEncoding::Default);
    assert_eq!(
        encode_mouse(&up, &x10).unwrap(),
        [0x1b, b'[', b'M', 96, 33, 33]
    );
    let release = mouse(Some(MouseButton::WheelUp), MouseAction::Release, 0, 0);
    assert_eq!(encode_mouse(&release, &m), None);
}

#[test]
fn mouse_motion_by_mode() {
    let drag = mouse(Some(MouseButton::Left), MouseAction::Motion, 2, 3);
    let hover = mouse(None, MouseAction::Motion, 2, 3);
    // 1000: no motion at all.
    let click = modes(MouseReporting::Click, MouseEncoding::Sgr);
    assert_eq!(encode_mouse(&drag, &click), None);
    assert_eq!(encode_mouse(&hover, &click), None);
    // 1002: motion with a button held, button + 32.
    let cell = modes(MouseReporting::Drag, MouseEncoding::Sgr);
    assert_eq!(encode_mouse(&drag, &cell).unwrap(), b"\x1b[<32;3;4M");
    assert_eq!(encode_mouse(&hover, &cell), None);
    // 1003: all motion; no button = 3 + 32 = 35.
    let all = modes(MouseReporting::Motion, MouseEncoding::Sgr);
    assert_eq!(encode_mouse(&hover, &all).unwrap(), b"\x1b[<35;3;4M");
    let x10 = modes(MouseReporting::Motion, MouseEncoding::Default);
    assert_eq!(
        encode_mouse(&hover, &x10).unwrap(),
        [0x1b, b'[', b'M', 67, 35, 36]
    );
}

#[test]
fn focus_reports() {
    // Mode 1004: CSI I on focus in, CSI O on focus out.
    let on = Modes {
        focus_reporting: true,
        ..Modes::default()
    };
    assert_eq!(encode_focus(true, &on).unwrap(), b"\x1b[I");
    assert_eq!(encode_focus(false, &on).unwrap(), b"\x1b[O");
    assert_eq!(encode_focus(true, &Modes::default()), None);
}

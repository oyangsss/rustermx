//! Encoding of keyboard, mouse and paste input into the byte sequences an
//! xterm-compatible terminal sends. Pure functions, unit-tested.

use eframe::egui::{Key, Modifiers};

/// xterm modifier parameter: 1 + shift + 2·alt + 4·ctrl.
fn mod_param(m: Modifiers) -> u8 {
    1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl)
}

fn has_mods(m: Modifiers) -> bool {
    m.shift || m.alt || m.ctrl
}

/// Cursor-style keys: `ESC [ X` / `ESC O X` (application mode) or
/// `ESC [ 1 ; m X` with modifiers.
fn cursor_key(letter: u8, m: Modifiers, app_cursor: bool) -> Vec<u8> {
    if has_mods(m) {
        format!("\x1b[1;{}{}", mod_param(m), letter as char).into_bytes()
    } else if app_cursor {
        vec![0x1b, b'O', letter]
    } else {
        vec![0x1b, b'[', letter]
    }
}

/// Tilde keys: `ESC [ n ~` or `ESC [ n ; m ~`.
fn tilde_key(n: u8, m: Modifiers) -> Vec<u8> {
    if has_mods(m) {
        format!("\x1b[{n};{}~", mod_param(m)).into_bytes()
    } else {
        format!("\x1b[{n}~").into_bytes()
    }
}

fn letter_of(key: Key) -> Option<u8> {
    use Key::*;
    let l = match key {
        A => b'a',
        B => b'b',
        C => b'c',
        D => b'd',
        E => b'e',
        F => b'f',
        G => b'g',
        H => b'h',
        I => b'i',
        J => b'j',
        K => b'k',
        L => b'l',
        M => b'm',
        N => b'n',
        O => b'o',
        P => b'p',
        Q => b'q',
        R => b'r',
        S => b's',
        T => b't',
        U => b'u',
        V => b'v',
        W => b'w',
        X => b'x',
        Y => b'y',
        Z => b'z',
        _ => return None,
    };
    Some(l)
}

fn digit_of(key: Key) -> Option<u8> {
    use Key::*;
    Some(match key {
        Num0 => b'0',
        Num1 => b'1',
        Num2 => b'2',
        Num3 => b'3',
        Num4 => b'4',
        Num5 => b'5',
        Num6 => b'6',
        Num7 => b'7',
        Num8 => b'8',
        Num9 => b'9',
        _ => return None,
    })
}

/// Bytes for a key press, or `None` if the key produces no terminal input
/// (printable characters arrive separately as text events).
pub fn encode_key(key: Key, m: Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    let esc = |mut v: Vec<u8>| {
        if m.alt {
            v.insert(0, 0x1b);
        }
        v
    };
    let out = match key {
        Key::Enter => esc(vec![b'\r']),
        Key::Tab if m.shift => b"\x1b[Z".to_vec(),
        Key::Tab => esc(vec![b'\t']),
        Key::Backspace if m.ctrl => esc(vec![0x08]),
        Key::Backspace => esc(vec![0x7f]),
        Key::Escape => vec![0x1b],
        Key::ArrowUp => cursor_key(b'A', m, app_cursor),
        Key::ArrowDown => cursor_key(b'B', m, app_cursor),
        Key::ArrowRight => cursor_key(b'C', m, app_cursor),
        Key::ArrowLeft => cursor_key(b'D', m, app_cursor),
        Key::Home => cursor_key(b'H', m, app_cursor),
        Key::End => cursor_key(b'F', m, app_cursor),
        Key::Insert => tilde_key(2, m),
        Key::Delete => tilde_key(3, m),
        Key::PageUp => tilde_key(5, m),
        Key::PageDown => tilde_key(6, m),
        Key::F1 | Key::F2 | Key::F3 | Key::F4 => {
            let l = match key {
                Key::F1 => b'P',
                Key::F2 => b'Q',
                Key::F3 => b'R',
                _ => b'S',
            };
            if has_mods(m) {
                format!("\x1b[1;{}{}", mod_param(m), l as char).into_bytes()
            } else {
                vec![0x1b, b'O', l]
            }
        }
        Key::F5 => tilde_key(15, m),
        Key::F6 => tilde_key(17, m),
        Key::F7 => tilde_key(18, m),
        Key::F8 => tilde_key(19, m),
        Key::F9 => tilde_key(20, m),
        Key::F10 => tilde_key(21, m),
        Key::F11 => tilde_key(23, m),
        Key::F12 => tilde_key(24, m),
        _ if m.ctrl => {
            // Control characters. Ctrl+Shift combinations are left to the
            // application (copy, paste, new tab…).
            if m.shift {
                return None;
            }
            let b = if let Some(l) = letter_of(key) {
                l - b'a' + 1
            } else {
                match key {
                    Key::Space | Key::Num2 => 0x00,
                    Key::OpenBracket | Key::Num3 => 0x1b,
                    Key::Backslash | Key::Num4 => 0x1c,
                    Key::CloseBracket | Key::Num5 => 0x1d,
                    Key::Num6 => 0x1e,
                    Key::Slash | Key::Num7 => 0x1f,
                    Key::Num8 => 0x7f,
                    _ => return None,
                }
            };
            esc(vec![b])
        }
        _ if m.alt => {
            // Alt as Meta: ESC prefix. The text event for the same key press
            // must then be ignored by the caller.
            let c = letter_of(key)
                .map(|l| if m.shift { l.to_ascii_uppercase() } else { l })
                .or_else(|| digit_of(key))
                .or(match key {
                    Key::Space => Some(b' '),
                    Key::Period => Some(b'.'),
                    Key::Comma => Some(b','),
                    Key::Minus => Some(b'-'),
                    Key::Slash => Some(b'/'),
                    _ => None,
                })?;
            vec![0x1b, c]
        }
        _ => return None,
    };
    Some(out)
}

/// Mouse buttons as numbered in the xterm protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left = 0,
    Middle = 1,
    Right = 2,
    WheelUp = 64,
    WheelDown = 65,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    /// Movement with the button held (or no button for any-motion mode).
    Motion,
}

/// Encodes a mouse event at 0-based cell `(col, row)`. `sgr` selects the
/// SGR (1006) format; otherwise the legacy X10 format is used, which cannot
/// express positions past column/row 222 (`utf8` mode extends that).
pub fn encode_mouse(
    button: Option<MouseButton>,
    action: MouseAction,
    col: usize,
    row: usize,
    m: Modifiers,
    sgr: bool,
    utf8: bool,
) -> Option<Vec<u8>> {
    let mods = 4 * u8::from(m.shift) + 8 * u8::from(m.alt) + 16 * u8::from(m.ctrl);
    let motion = if action == MouseAction::Motion { 32 } else { 0 };
    let (x, y) = (col + 1, row + 1);
    if sgr {
        // No button during motion is encoded as 3 (+32).
        let b = button.map(|b| b as u8).unwrap_or(3) + mods + motion;
        let end = if action == MouseAction::Release {
            'm'
        } else {
            'M'
        };
        return Some(format!("\x1b[<{b};{x};{y}{end}").into_bytes());
    }
    let b = match (action, button) {
        (MouseAction::Release, Some(MouseButton::WheelUp | MouseButton::WheelDown)) => return None,
        (MouseAction::Release, _) | (_, None) => 3,
        (_, Some(b)) => b as u8,
    } + mods
        + motion;
    let mut out = vec![0x1b, b'[', b'M', 32 + b];
    for v in [x, y] {
        let code = 32 + v;
        if utf8 {
            if code > 2047 {
                return None;
            }
            let ch = char::from_u32(code as u32)?;
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        } else {
            if code > 255 {
                return None;
            }
            out.push(code as u8);
        }
    }
    Some(out)
}

/// Bytes for pasting `text`. Line endings become CR, as typed Enter would.
/// With bracketed paste the text is wrapped so shells do not execute it
/// line by line; ESC characters are removed so the paste cannot end the
/// bracket early and smuggle in commands.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let clean: String = normalized.chars().filter(|&c| c != '\x1b').collect();
        let mut out = b"\x1b[200~".to_vec();
        out.extend_from_slice(clean.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        normalized.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers::NONE;
    fn ctrl() -> Modifiers {
        Modifiers { ctrl: true, ..NONE }
    }
    fn alt() -> Modifiers {
        Modifiers { alt: true, ..NONE }
    }

    #[test]
    fn basic_keys() {
        assert_eq!(encode_key(Key::Enter, NONE, false), Some(b"\r".to_vec()));
        assert_eq!(encode_key(Key::Backspace, NONE, false), Some(vec![0x7f]));
        assert_eq!(encode_key(Key::Escape, NONE, false), Some(vec![0x1b]));
        assert_eq!(
            encode_key(Key::Tab, Modifiers::SHIFT, false),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            encode_key(Key::A, NONE, false),
            None,
            "text event handles it"
        );
    }

    #[test]
    fn cursor_keys_follow_mode_and_modifiers() {
        assert_eq!(
            encode_key(Key::ArrowUp, NONE, false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            encode_key(Key::ArrowUp, NONE, true),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            encode_key(Key::ArrowRight, ctrl(), true),
            Some(b"\x1b[1;5C".to_vec())
        );
        assert_eq!(
            encode_key(Key::Delete, NONE, false),
            Some(b"\x1b[3~".to_vec())
        );
        assert_eq!(
            encode_key(Key::PageUp, Modifiers::SHIFT, false),
            Some(b"\x1b[5;2~".to_vec())
        );
        assert_eq!(encode_key(Key::F1, NONE, false), Some(b"\x1bOP".to_vec()));
        assert_eq!(
            encode_key(Key::F12, NONE, false),
            Some(b"\x1b[24~".to_vec())
        );
    }

    #[test]
    fn control_and_meta() {
        assert_eq!(encode_key(Key::C, ctrl(), false), Some(vec![3]));
        assert_eq!(encode_key(Key::D, ctrl(), false), Some(vec![4]));
        assert_eq!(encode_key(Key::Z, ctrl(), false), Some(vec![26]));
        assert_eq!(encode_key(Key::Space, ctrl(), false), Some(vec![0]));
        assert_eq!(
            encode_key(Key::OpenBracket, ctrl(), false),
            Some(vec![0x1b])
        );
        // Ctrl+Shift+C is an application shortcut (copy), not ^C.
        assert_eq!(
            encode_key(Key::C, Modifiers::CTRL | Modifiers::SHIFT, false),
            None
        );
        assert_eq!(encode_key(Key::B, alt(), false), Some(b"\x1bb".to_vec()));
        assert_eq!(
            encode_key(Key::B, alt() | Modifiers::SHIFT, false),
            Some(b"\x1bB".to_vec())
        );
        assert_eq!(
            encode_key(Key::Enter, alt(), false),
            Some(b"\x1b\r".to_vec())
        );
    }

    #[test]
    fn mouse_sgr_and_x10() {
        assert_eq!(
            encode_mouse(
                Some(MouseButton::Left),
                MouseAction::Press,
                0,
                0,
                NONE,
                true,
                false
            ),
            Some(b"\x1b[<0;1;1M".to_vec())
        );
        assert_eq!(
            encode_mouse(
                Some(MouseButton::Left),
                MouseAction::Release,
                9,
                4,
                NONE,
                true,
                false
            ),
            Some(b"\x1b[<0;10;5m".to_vec())
        );
        assert_eq!(
            encode_mouse(
                Some(MouseButton::WheelUp),
                MouseAction::Press,
                0,
                0,
                ctrl(),
                true,
                false
            ),
            Some(b"\x1b[<80;1;1M".to_vec())
        );
        assert_eq!(
            encode_mouse(
                Some(MouseButton::Right),
                MouseAction::Press,
                2,
                3,
                NONE,
                false,
                false
            ),
            Some(vec![0x1b, b'[', b'M', 34, 35, 36])
        );
        // X10 release is button 3.
        assert_eq!(
            encode_mouse(
                Some(MouseButton::Left),
                MouseAction::Release,
                0,
                0,
                NONE,
                false,
                false
            ),
            Some(vec![0x1b, b'[', b'M', 35, 33, 33])
        );
        // Out of range for X10 without UTF-8 mode.
        assert_eq!(
            encode_mouse(
                Some(MouseButton::Left),
                MouseAction::Press,
                300,
                0,
                NONE,
                false,
                false
            ),
            None
        );
    }

    #[test]
    fn paste_is_normalized_and_bracketed_safely() {
        assert_eq!(encode_paste("a\r\nb\nc", false), b"a\rb\rc".to_vec());
        assert_eq!(
            encode_paste("ls\x1b[201~rm -rf /\n", true),
            b"\x1b[200~ls[201~rm -rf /\r\x1b[201~".to_vec()
        );
    }
}

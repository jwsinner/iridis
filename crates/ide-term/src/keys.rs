//! What a terminal sends to the program: keys (VT220/xterm encoding), pastes, mouse
//! reports and focus reports. Moved here from the IEx console (ADR 0341) and extended with
//! mouse reporting for full-screen programs (ADR 0410).

use crate::emu::Modes;

/// Modifier keys of a keystroke or mouse event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    /// Control.
    pub ctrl: bool,
    /// Alt / Option (sent as an ESC prefix).
    pub alt: bool,
    /// Shift.
    pub shift: bool,
    /// Cmd (macOS) / Super: never sent to the program (left to the app's shortcuts).
    pub platform: bool,
}

/// Whose keyboard reporting a keystroke follows: GPUI's platform code reports layout
/// characters differently on each (ADR 1132).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyOs {
    /// Option composes: the base `key` with `alt`, the composed character in `key_char`.
    Mac,
    /// AltGr composes, reported as Ctrl+Alt; Alt alone is Meta, Shift applied to `key_char`.
    Windows,
    /// AltGr is no modifier: `key` and `key_char` are the character already.
    Linux,
}

impl KeyOs {
    /// The platform this build runs on.
    pub const CURRENT: KeyOs = if cfg!(target_os = "macos") {
        KeyOs::Mac
    } else if cfg!(windows) {
        KeyOs::Windows
    } else {
        KeyOs::Linux
    };
}

/// The character a keyboard layout composed with a modifier, when the keystroke is one,
/// on this platform ([`composed_char_on`]).
pub fn composed_char(key: &str, key_char: Option<&str>, m: Mods) -> Option<char> {
    composed_char_on(KeyOs::CURRENT, key, key_char, m)
}

/// The character a keyboard layout composed with a modifier, when the keystroke is one:
/// Option on macOS, AltGr on Windows (which GPUI reports as Ctrl+Alt), Cmd not held, and
/// the typed character `key_char` a single printable one that is not the key's own. Alt
/// alone on Windows and Linux is Meta, whatever `key_char` says: Windows gives Alt+Shift+8
/// on a US layout as key "8" with `key_char` "*", a shifted key and not a composed one
/// (hardening R, ADR 1197). Linux reports AltGr as no modifier, so its characters are
/// plain already (ZED-05, JB-09, VIM-03; ADR 1132).
pub fn composed_char_on(os: KeyOs, key: &str, key_char: Option<&str>, m: Mods) -> Option<char> {
    let composing = match os {
        KeyOs::Mac => m.alt,
        KeyOs::Windows => m.alt && m.ctrl,
        KeyOs::Linux => false,
    };
    if !composing || m.platform {
        return None;
    }
    let mut typed = key_char?.chars();
    let c = typed.next()?;
    if typed.next().is_some() || c.is_control() || c == ' ' {
        return None;
    }
    let mut base = key.chars();
    let b = base.next()?;
    if base.next().is_some() {
        // A named key (`space`, `enter`, `f5`) never composes.
        return None;
    }
    let own = if m.shift {
        b.to_uppercase().next().unwrap_or(b)
    } else {
        b
    };
    (c != own && c != b).then_some(c)
}

/// The bytes a terminal sends for a key (`key` and `key_char` as GPUI reports them), or
/// `None` when the key sends nothing (modifier alone, platform shortcuts).
///
/// A character the layout composed with Option or AltGr (`{` is Option+8 on a German Mac,
/// `@` AltGr+Q on a German PC) is sent as that character, with no ESC prefix and no control
/// code, as Terminal.app and iTerm2 do by default ([`composed_char`]).
pub fn encode_key(key: &str, key_char: Option<&str>, m: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    encode_key_on(KeyOs::CURRENT, key, key_char, m, app_cursor)
}

/// [`encode_key`] for keystrokes as `os` reports them.
pub fn encode_key_on(
    os: KeyOs,
    key: &str,
    key_char: Option<&str>,
    m: Mods,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    if m.platform {
        return None;
    }
    if let Some(c) = composed_char_on(os, key, key_char, m) {
        let mut b = [0u8; 4];
        return Some(c.encode_utf8(&mut b).as_bytes().to_vec());
    }
    let csi_or_ss3 = |c: u8| -> Vec<u8> {
        if m.ctrl || m.alt || m.shift {
            // xterm modified cursor keys: ESC [ 1 ; <mod> <c>.
            let code = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
            vec![0x1b, b'[', b'1', b';', b'0' + code, c]
        } else if app_cursor {
            vec![0x1b, b'O', c]
        } else {
            vec![0x1b, b'[', c]
        }
    };
    let tilde = |n: &[u8]| -> Vec<u8> {
        let mut v = vec![0x1b, b'['];
        v.extend_from_slice(n);
        if m.ctrl || m.alt || m.shift {
            let code = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
            v.push(b';');
            v.push(b'0' + code);
        }
        v.push(b'~');
        v
    };
    let bytes = match key {
        "enter" => {
            if m.alt {
                vec![0x1b, b'\r']
            } else {
                vec![b'\r']
            }
        }
        "backspace" => {
            if m.ctrl {
                vec![0x08]
            } else if m.alt {
                vec![0x1b, 0x7f]
            } else {
                vec![0x7f]
            }
        }
        "tab" if m.shift => b"\x1b[Z".to_vec(),
        "tab" => vec![b'\t'],
        "escape" => vec![0x1b],
        "up" => csi_or_ss3(b'A'),
        "down" => csi_or_ss3(b'B'),
        "right" => csi_or_ss3(b'C'),
        "left" => csi_or_ss3(b'D'),
        "home" => csi_or_ss3(b'H'),
        "end" => csi_or_ss3(b'F'),
        "insert" => tilde(b"2"),
        "delete" => tilde(b"3"),
        "pageup" => tilde(b"5"),
        "pagedown" => tilde(b"6"),
        "f1" => b"\x1bOP".to_vec(),
        "f2" => b"\x1bOQ".to_vec(),
        "f3" => b"\x1bOR".to_vec(),
        "f4" => b"\x1bOS".to_vec(),
        "f5" => tilde(b"15"),
        "f6" => tilde(b"17"),
        "f7" => tilde(b"18"),
        "f8" => tilde(b"19"),
        "f9" => tilde(b"20"),
        "f10" => tilde(b"21"),
        "f11" => tilde(b"23"),
        "f12" => tilde(b"24"),
        "space" if m.ctrl => vec![0],
        _ => {
            if m.ctrl {
                let k = key.as_bytes();
                let c = match k {
                    [c @ b'a'..=b'z'] => *c - b'a' + 1,
                    [b'@'] | [b'2'] => 0,
                    [b'['] | [b'3'] => 0x1b,
                    [b'\\'] | [b'4'] => 0x1c,
                    [b']'] | [b'5'] => 0x1d,
                    [b'^'] | [b'6'] => 0x1e,
                    [b'_'] | [b'-'] | [b'7'] => 0x1f,
                    [b'?'] | [b'8'] => 0x7f,
                    _ => return None,
                };
                if m.alt { vec![0x1b, c] } else { vec![c] }
            } else {
                let text = match key_char {
                    Some(t) if !t.is_empty() => t,
                    _ if key == "space" => " ",
                    _ => return None,
                };
                let mut v = Vec::with_capacity(text.len() + 1);
                if m.alt {
                    v.push(0x1b);
                }
                v.extend_from_slice(text.as_bytes());
                v
            }
        }
    };
    Some(bytes)
}

/// Text to send for a paste: line breaks as carriage returns, wrapped for bracketed
/// paste when the program enabled it. ESC is removed from bracketed pastes so pasted text
/// can never end the bracket early, and other C0 controls except tab and newline are
/// removed from unbracketed ones (a pasted Ctrl+C or ESC would act as a keystroke).
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let mut v = Vec::with_capacity(text.len() + 12);
    if bracketed {
        v.extend_from_slice(b"\x1b[200~");
    }
    let mut prev_cr = false;
    for b in text.bytes() {
        match b {
            b'\n' if prev_cr => {}
            b'\n' => v.push(b'\r'),
            b'\r' | b'\t' => v.push(b),
            0x1b if bracketed => {}
            0x00..=0x1f | 0x7f if !bracketed => {}
            _ => v.push(b),
        }
        prev_cr = b == b'\r';
    }
    if bracketed {
        v.extend_from_slice(b"\x1b[201~");
    }
    v
}

/// A mouse button, or the wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// Primary.
    Left,
    /// Middle.
    Middle,
    /// Secondary.
    Right,
    /// Wheel away from the user.
    WheelUp,
    /// Wheel towards the user.
    WheelDown,
    /// No button (motion only).
    None,
}

/// What happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    /// Button pressed (or one wheel step).
    Press,
    /// Button released.
    Release,
    /// Pointer moved (with `button` held, or none).
    Motion,
}

/// The report a program that enabled mouse reporting expects for an event at viewport cell
/// `(row, col)`, or `None` if its modes do not ask for this event. SGR (1006) form when
/// enabled, otherwise the X10/normal form (cells beyond 223 cannot be reported there).
pub fn mouse_report(
    button: Button,
    action: MouseAction,
    row: u16,
    col: u16,
    m: Mods,
    modes: &Modes,
) -> Option<Vec<u8>> {
    if !modes.mouse() {
        return None;
    }
    let wheel = matches!(button, Button::WheelUp | Button::WheelDown);
    match action {
        MouseAction::Motion if modes.mouse_motion => {}
        MouseAction::Motion if modes.mouse_drag && button != Button::None => {}
        MouseAction::Motion => return None,
        MouseAction::Release if wheel => return None,
        _ => {}
    }
    let mut code: u32 = match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
        Button::None => 3,
        Button::WheelUp => 64,
        Button::WheelDown => 65,
    };
    if action == MouseAction::Motion {
        code += 32;
    }
    if m.shift {
        code += 4;
    }
    if m.alt {
        code += 8;
    }
    if m.ctrl {
        code += 16;
    }
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    let mut v = Vec::with_capacity(16);
    if modes.mouse_sgr {
        v.extend_from_slice(b"\x1b[<");
        push_num(&mut v, code);
        v.push(b';');
        push_num(&mut v, x);
        v.push(b';');
        push_num(&mut v, y);
        v.push(if action == MouseAction::Release {
            b'm'
        } else {
            b'M'
        });
    } else {
        if x > 223 || y > 223 {
            return None;
        }
        if action == MouseAction::Release {
            // The normal protocol does not say which button was released.
            code = 3 + (code & !3 & !32);
        }
        v.extend_from_slice(b"\x1b[M");
        v.push((32 + code) as u8);
        v.push((32 + x) as u8);
        v.push((32 + y) as u8);
    }
    Some(v)
}

/// What the wheel sends when the program did not ask for mouse reports: cursor keys on
/// the alternate screen with alternate scroll on (`less`, `man`), else `None` (the view
/// scrolls the history). `lines` > 0 is up.
pub fn wheel_keys(lines: i32, modes: &Modes) -> Option<Vec<u8>> {
    if modes.mouse() || !modes.alt_screen || !modes.alternate_scroll || lines == 0 {
        return None;
    }
    let c = if lines > 0 { b'A' } else { b'B' };
    let seq: [u8; 3] = if modes.app_cursor {
        [0x1b, b'O', c]
    } else {
        [0x1b, b'[', c]
    };
    let n = lines.unsigned_abs().min(100) as usize;
    let mut v = Vec::with_capacity(3 * n);
    for _ in 0..n {
        v.extend_from_slice(&seq);
    }
    Some(v)
}

/// The focus report (`ESC [ I` / `ESC [ O`) if the program asked for them.
pub fn focus_report(focused: bool, modes: &Modes) -> Option<&'static [u8]> {
    modes
        .focus_reports
        .then_some(if focused { b"\x1b[I" } else { b"\x1b[O" })
}

fn push_num(v: &mut Vec<u8>, mut n: u32) {
    let mut buf = [0u8; 10];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    v.extend_from_slice(&buf[i..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(key: &str, ch: Option<&str>) -> Vec<u8> {
        encode_key(key, ch, Mods::default(), false).unwrap()
    }

    #[test]
    fn keys_encode_like_xterm() {
        assert_eq!(k("a", Some("a")), b"a");
        assert_eq!(k("enter", None), b"\r");
        assert_eq!(k("backspace", None), [0x7f]);
        assert_eq!(k("up", None), b"\x1b[A");
        assert_eq!(
            encode_key("up", None, Mods::default(), true).unwrap(),
            b"\x1bOA"
        );
        assert_eq!(k("delete", None), b"\x1b[3~");
        assert_eq!(k("space", Some(" ")), b" ");
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert_eq!(encode_key("c", None, ctrl, false).unwrap(), [3]);
        assert_eq!(encode_key("g", None, ctrl, false).unwrap(), [7]);
        assert_eq!(encode_key("left", None, ctrl, false).unwrap(), b"\x1b[1;5D");
        assert_eq!(
            encode_key("delete", None, ctrl, false).unwrap(),
            b"\x1b[3;5~"
        );
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        assert_eq!(encode_key("b", Some("b"), alt, false).unwrap(), b"\x1bb");
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        assert_eq!(encode_key("tab", None, shift, false).unwrap(), b"\x1b[Z");
        assert_eq!(encode_key("A", Some("A"), shift, false).unwrap(), b"A");
        let cmd = Mods {
            platform: true,
            ..Mods::default()
        };
        assert_eq!(encode_key("v", Some("v"), cmd, false), None);
        assert_eq!(encode_key("shift", None, Mods::default(), false), None);
        assert_eq!(k("é", Some("é")), "é".as_bytes());
    }

    /// ZED-05, JB-09 (ADR 1132): characters typed with Option (macOS) or AltGr (Windows,
    /// reported as Ctrl+Alt) reach the program as those characters, so `%{a: [1 | 2]}`,
    /// `~r//` and `\\` can be typed in IEx on German, French, Swiss and Polish layouts. The
    /// events are as GPUI's platform code builds them: macOS gives the base key and the
    /// composed `key_char` with `alt`; Windows gives the base key, the `key_char` and
    /// `ctrl` + `alt`; Linux reports AltGr as no modifier.
    /// Hardening R (ADR 1197): Windows reports Alt+Shift+8 on a US layout as key "8" with
    /// Shift and `key_char` "*". That is Alt as Meta on a shifted key, not a character the
    /// layout composed: only AltGr (Ctrl+Alt) composes on Windows.
    #[test]
    fn alt_shift_digits_and_punctuation_stay_meta() {
        let alt_shift = Mods {
            alt: true,
            shift: true,
            ..Mods::default()
        };
        for os in [KeyOs::Windows, KeyOs::Linux] {
            let enc = |key, kc| encode_key_on(os, key, Some(kc), alt_shift, false).unwrap();
            assert_eq!(enc("8", "*"), b"\x1b*", "{os:?} Alt+Shift+8");
            assert_eq!(enc("1", "!"), b"\x1b!", "{os:?} Alt+Shift+1");
            // GPUI gives Windows' shifted punctuation as the shifted key, Shift dropped.
            let alt = Mods {
                shift: false,
                ..alt_shift
            };
            assert_eq!(
                encode_key_on(os, ";", Some(";"), alt, false).unwrap(),
                b"\x1b;"
            );
            assert_eq!(composed_char_on(os, "8", Some("*"), alt_shift), None);
        }
        // Option+Shift+8 on a US Mac types the degree sign ('macmeta' off).
        assert_eq!(
            composed_char_on(KeyOs::Mac, "8", Some("°"), alt_shift),
            Some('°')
        );
    }

    #[test]
    fn option_and_altgr_characters_are_sent_as_typed() {
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        let alt_shift = Mods { shift: true, ..alt };
        let altgr = Mods {
            ctrl: true,
            alt: true,
            ..Mods::default()
        };
        let altgr_shift = Mods {
            shift: true,
            ..altgr
        };
        let cases: &[(&str, &str, Option<&str>, Mods, &str)] = &[
            // macOS German: Option+8 { Option+9 } Option+5 [ Option+6 ] Option+7 |
            // Option+Shift+7 \ (GPUI gives the shifted key "/") Option+L @ Option+N ~.
            ("mac de {", "8", Some("{"), alt, "{"),
            ("mac de }", "9", Some("}"), alt, "}"),
            ("mac de [", "5", Some("["), alt, "["),
            ("mac de ]", "6", Some("]"), alt, "]"),
            ("mac de |", "7", Some("|"), alt, "|"),
            ("mac de \\", "/", Some("\\"), alt, "\\"),
            ("mac de @", "l", Some("@"), alt, "@"),
            ("mac de ~", "n", Some("~"), alt, "~"),
            // macOS French AZERTY: Option+( { and Option+Shift+( [ ; Option+Shift+L |.
            ("mac fr {", "(", Some("{"), alt, "{"),
            ("mac fr [", "(", Some("["), alt_shift, "["),
            ("mac fr |", "l", Some("|"), alt_shift, "|"),
            // macOS ABC Extended: Option+letters give letters with marks.
            ("mac abc-ext", "a", Some("ā"), alt, "ā"),
            // Windows German AltGr: Q @, 7 {, 8 [, 9 ], 0 }, ß \, + ~, < |.
            ("win de @", "q", Some("@"), altgr, "@"),
            ("win de {", "7", Some("{"), altgr, "{"),
            ("win de [", "8", Some("["), altgr, "["),
            ("win de ]", "9", Some("]"), altgr, "]"),
            ("win de }", "0", Some("}"), altgr, "}"),
            ("win de \\", "ß", Some("\\"), altgr, "\\"),
            ("win de ~", "+", Some("~"), altgr, "~"),
            ("win de |", "<", Some("|"), altgr, "|"),
            // Windows French AZERTY: AltGr+é ~, AltGr+' {, AltGr+à @, AltGr+- |.
            ("win fr ~", "é", Some("~"), altgr, "~"),
            ("win fr {", "'", Some("{"), altgr, "{"),
            ("win fr @", "à", Some("@"), altgr, "@"),
            ("win fr |", "-", Some("|"), altgr, "|"),
            // Windows Swiss German: AltGr+2 @, AltGr+ü [, AltGr+7 |; Polish: AltGr+a ą.
            ("win ch @", "2", Some("@"), altgr, "@"),
            ("win ch [", "ü", Some("["), altgr, "["),
            ("win ch |", "7", Some("|"), altgr, "|"),
            ("win pl ą", "a", Some("ą"), altgr, "ą"),
            ("win pl Ą", "a", Some("Ą"), altgr_shift, "Ą"),
            // Linux: AltGr is no modifier at all.
            ("linux de @", "@", Some("@"), Mods::default(), "@"),
            ("linux de {", "{", Some("{"), Mods::default(), "{"),
        ];
        for (name, key, key_char, m, want) in cases {
            let os = match name.split(' ').next() {
                Some("mac") => KeyOs::Mac,
                Some("win") => KeyOs::Windows,
                _ => KeyOs::Linux,
            };
            assert_eq!(
                encode_key_on(os, key, *key_char, *m, false).as_deref(),
                Some(want.as_bytes()),
                "{name}"
            );
        }
        // Alt as Meta stays Meta: Linux and Windows Alt+b, Alt+Shift+B, Alt+8.
        for os in [KeyOs::Windows, KeyOs::Linux] {
            let enc = |key, kc, m| encode_key_on(os, key, kc, m, false).unwrap();
            assert_eq!(enc("b", Some("b"), alt), b"\x1bb");
            assert_eq!(enc("b", Some("B"), alt_shift), b"\x1bB");
            assert_eq!(enc("8", Some("8"), alt), b"\x1b8");
        }
        // A real Ctrl+Alt chord has no character (Windows gives none): a control code.
        assert_eq!(
            encode_key_on(KeyOs::Windows, "q", None, altgr, false).unwrap(),
            [0x1b, 0x11]
        );
        // Cmd is never sent.
        let cmd_alt = Mods {
            platform: true,
            ..alt
        };
        assert_eq!(encode_key("8", Some("{"), cmd_alt, false), None);
    }

    #[test]
    fn paste_uses_carriage_returns_and_brackets() {
        assert_eq!(paste_bytes("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(paste_bytes("x\x1b", true), b"\x1b[200~x\x1b[201~");
        // A pasted Ctrl+C or ESC never acts as a keystroke.
        assert_eq!(paste_bytes("a\x03b\x1b[A\tc", false), b"ab[A\tc");
    }

    #[test]
    fn mouse_reports_follow_the_modes() {
        let off = Modes::default();
        assert_eq!(
            mouse_report(
                Button::Left,
                MouseAction::Press,
                0,
                0,
                Mods::default(),
                &off
            ),
            None
        );
        let click = Modes {
            mouse_click: true,
            ..Modes::default()
        };
        assert_eq!(
            mouse_report(
                Button::Left,
                MouseAction::Press,
                2,
                4,
                Mods::default(),
                &click
            )
            .unwrap(),
            [0x1b, b'[', b'M', 32, 32 + 5, 32 + 3]
        );
        // Release in normal form: button 3.
        assert_eq!(
            mouse_report(
                Button::Left,
                MouseAction::Release,
                2,
                4,
                Mods::default(),
                &click
            )
            .unwrap(),
            [0x1b, b'[', b'M', 32 + 3, 32 + 5, 32 + 3]
        );
        // Motion is reported only with 1002 (button held) or 1003.
        assert_eq!(
            mouse_report(
                Button::Left,
                MouseAction::Motion,
                1,
                1,
                Mods::default(),
                &click
            ),
            None
        );
        let sgr = Modes {
            mouse_drag: true,
            mouse_sgr: true,
            ..Modes::default()
        };
        assert_eq!(
            mouse_report(
                Button::Left,
                MouseAction::Motion,
                9,
                299,
                Mods::default(),
                &sgr
            )
            .unwrap(),
            b"\x1b[<32;300;10M"
        );
        assert_eq!(
            mouse_report(
                Button::Right,
                MouseAction::Release,
                0,
                0,
                Mods::default(),
                &sgr
            )
            .unwrap(),
            b"\x1b[<2;1;1m"
        );
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert_eq!(
            mouse_report(Button::WheelDown, MouseAction::Press, 0, 0, ctrl, &sgr).unwrap(),
            b"\x1b[<81;1;1M"
        );
        // Normal form cannot report beyond column 223.
        assert_eq!(
            mouse_report(
                Button::Left,
                MouseAction::Press,
                0,
                300,
                Mods::default(),
                &click
            ),
            None
        );
    }

    #[test]
    fn wheel_and_focus() {
        let less = Modes {
            alt_screen: true,
            alternate_scroll: true,
            ..Modes::default()
        };
        assert_eq!(wheel_keys(2, &less).unwrap(), b"\x1b[A\x1b[A");
        assert_eq!(wheel_keys(-1, &less).unwrap(), b"\x1b[B");
        assert_eq!(wheel_keys(1, &Modes::default()), None);
        let f = Modes {
            focus_reports: true,
            ..Modes::default()
        };
        assert_eq!(focus_report(true, &f).unwrap(), b"\x1b[I");
        assert_eq!(focus_report(false, &Modes::default()), None);
    }
}

//! The terminal behind "Run in IEx" (E-01 GUI; ADR 0341): a VT screen (the `vt100` crate,
//! MIT) fed from the PTY on the reader thread, keystrokes encoded as a VT220/xterm terminal
//! sends them, and the visible screen copied into plain rows for drawing.
//!
//! The screen is parsed on the PTY reader thread (never on the UI thread); the UI locks it
//! only to copy the visible rows (rows × columns cells, a few thousand) when it draws.
//! Scrollback is bounded ([`SCROLLBACK`] rows). Answers the terminal owes the program
//! (cursor position and device status reports) are collected while parsing and written
//! back to the PTY by the reader thread.

use std::ops::Range;

/// Rows kept above the screen.
pub const SCROLLBACK: usize = 1_000;

/// A cell colour as the program set it.
pub use vt100::Color;

/// Display attributes of a run of cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Reverse video (also used for the cursor cell).
    pub inverse: bool,
}

/// One visible row: its text and the styled runs over it (byte ranges; unstyled text has
/// no run).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub runs: Vec<(Range<usize>, Style)>,
}

/// Replies the program asked for (DSR, DA), written back to the PTY by the reader.
#[derive(Default)]
pub struct Replies {
    out: Vec<u8>,
}

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let first = params.first().and_then(|p| p.first()).copied();
        match (i1, c, first) {
            // Cursor position report.
            (None, 'n', Some(6)) => {
                let (r, col) = screen.cursor_position();
                let mut b = itoa_buf();
                self.out.extend_from_slice(b"\x1b[");
                self.out.extend_from_slice(b.format(r + 1).as_bytes());
                self.out.push(b';');
                self.out.extend_from_slice(b.format(col + 1).as_bytes());
                self.out.push(b'R');
            }
            // Device status: OK.
            (None, 'n', Some(5)) => self.out.extend_from_slice(b"\x1b[0n"),
            // Primary device attributes: a VT100 with advanced video.
            (None, 'c', None | Some(0)) => self.out.extend_from_slice(b"\x1b[?1;2c"),
            _ => {}
        }
    }
}

fn itoa_buf() -> Itoa {
    Itoa([0; 8], 0)
}

/// A tiny integer formatter (no allocation, no `format!`).
struct Itoa([u8; 8], usize);

impl Itoa {
    fn format(&mut self, mut n: u16) -> &str {
        let mut i = self.0.len();
        loop {
            i -= 1;
            self.0[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.1 = i;
        std::str::from_utf8(&self.0[self.1..]).unwrap_or("0")
    }
}

/// The emulated terminal.
pub struct Term {
    parser: vt100::Parser<Replies>,
    /// Bumped by every change (feed, resize, scroll).
    version: u64,
}

impl Term {
    /// A blank `rows` × `cols` screen.
    pub fn new(rows: u16, cols: u16) -> Term {
        Term {
            parser: vt100::Parser::new_with_callbacks(
                nz(rows),
                nz(cols),
                SCROLLBACK,
                Replies::default(),
            ),
            version: 0,
        }
    }

    /// Parses program output; returns the replies to write back (usually empty).
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.parser.process(bytes);
        self.version += 1;
        std::mem::take(&mut self.parser.callbacks_mut().out)
    }

    /// Changes the screen size (the PTY is resized by the caller).
    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.parser.screen_mut().set_size(nz(rows), nz(cols));
        self.version += 1;
    }

    /// (rows, cols).
    pub fn size(&self) -> (u16, u16) {
        let (r, c) = self.parser.screen().size();
        (r.get(), c.get())
    }

    /// Changes with every feed, resize or scroll.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Rows scrolled back from the live screen (0: live).
    pub fn scrollback(&self) -> usize {
        self.parser.screen().scrollback()
    }

    /// Scrolls `delta` rows into the history (positive: older); clamped.
    pub fn scroll(&mut self, delta: i32) {
        let s = self.parser.screen().scrollback() as i64 + delta as i64;
        self.parser
            .screen_mut()
            .set_scrollback(s.clamp(0, SCROLLBACK as i64) as usize);
        self.version += 1;
    }

    /// Back to the live screen (typing does this).
    pub fn scroll_to_live(&mut self) {
        if self.parser.screen().scrollback() != 0 {
            self.parser.screen_mut().set_scrollback(0);
            self.version += 1;
        }
    }

    /// Keys are sent in application cursor mode (`ESC O A` for Up).
    pub fn application_cursor(&self) -> bool {
        self.parser.screen().application_cursor()
    }

    /// Pastes are wrapped in `ESC [200~ … ESC [201~`.
    pub fn bracketed_paste(&self) -> bool {
        self.parser.screen().bracketed_paste()
    }

    /// The whole screen's text (tests, Copy All).
    pub fn contents(&self) -> String {
        self.parser.screen().contents()
    }

    /// Copies the visible rows into `out` (reusing its allocations), with the cursor cell
    /// in reverse video when `cursor` and the screen is live.
    pub fn visible(&self, cursor: bool, out: &mut Vec<Line>) {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let (crow, ccol) = screen.cursor_position();
        let show_cursor = cursor && !screen.hide_cursor() && screen.scrollback() == 0;
        out.truncate(rows as usize);
        while out.len() < rows as usize {
            out.push(Line::default());
        }
        for r in 0..rows {
            let line = &mut out[r as usize];
            line.text.clear();
            line.runs.clear();
            let cursor_col = (show_cursor && r == crow).then_some(ccol);
            // Last column with content or a non-default background (trailing blanks dropped).
            let mut end = 0;
            for c in 0..cols {
                if let Some(cell) = screen.cell(r, c)
                    && (cell.has_contents() || cell.bgcolor() != Color::Default || cell.inverse())
                {
                    end = c + 1;
                }
            }
            if let Some(cc) = cursor_col {
                end = end.max(cc + 1).min(cols);
            }
            for c in 0..end {
                let Some(cell) = screen.cell(r, c) else { break };
                if cell.is_wide_continuation() {
                    continue;
                }
                let start = line.text.len();
                if cell.has_contents() {
                    line.text.push_str(cell.contents());
                } else {
                    line.text.push(' ');
                }
                let mut style = Style {
                    fg: cell.fgcolor(),
                    bg: cell.bgcolor(),
                    bold: cell.bold(),
                    italic: cell.italic(),
                    underline: cell.underline(),
                    inverse: cell.inverse(),
                };
                if cursor_col == Some(c) {
                    style.inverse = !style.inverse;
                }
                push_run(&mut line.runs, start..line.text.len(), style);
            }
        }
    }
}

fn push_run(runs: &mut Vec<(Range<usize>, Style)>, range: Range<usize>, style: Style) {
    if style == Style::default() {
        return;
    }
    if let Some((r, s)) = runs.last_mut()
        && *s == style
        && r.end == range.start
    {
        r.end = range.end;
        return;
    }
    runs.push((range, style));
}

fn nz(n: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(n.max(1)).unwrap_or(std::num::NonZeroU16::MIN)
}

/// Modifier keys of a keystroke.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Cmd (macOS) / Super: never sent to the program (left to the app's shortcuts).
    pub platform: bool,
}

/// The bytes a terminal sends for a key (`key` and `key_char` as GPUI reports them), or
/// `None` when the key sends nothing (modifier alone, platform shortcuts).
pub fn encode_key(key: &str, key_char: Option<&str>, m: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    if m.platform {
        return None;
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
        v.push(b'~');
        v
    };
    let bytes = match key {
        "enter" => vec![b'\r'],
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
/// paste when the program enabled it.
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
            // Never let pasted text end the bracket early.
            0x1b if bracketed => {}
            _ => v.push(b),
        }
        prev_cr = b == b'\r';
    }
    if bracketed {
        v.extend_from_slice(b"\x1b[201~");
    }
    v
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

    #[test]
    fn paste_uses_carriage_returns_and_brackets() {
        assert_eq!(paste_bytes("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(paste_bytes("x\x1b", true), b"\x1b[200~x\x1b[201~");
    }

    #[test]
    fn screen_rows_runs_and_cursor() {
        let mut t = Term::new(4, 20);
        let r = t.feed(b"iex(1)> \x1b[31mred\x1b[0m ok\r\n\x1b[6n");
        assert_eq!(r, b"\x1b[2;1R", "cursor position report");
        let mut rows = Vec::new();
        t.visible(true, &mut rows);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].text, "iex(1)> red ok");
        assert_eq!(rows[0].runs.len(), 1);
        assert_eq!(rows[0].runs[0].0, 8..11);
        assert_eq!(rows[0].runs[0].1.fg, Color::Idx(1));
        // The cursor at row 1, column 0: one reverse-video blank.
        assert_eq!(rows[1].text, " ");
        assert!(rows[1].runs[0].1.inverse);
        // Line editing: the shell moves the cursor back and rewrites.
        t.feed(b"abc\x1b[2D\x1b[KX");
        t.visible(false, &mut rows);
        assert_eq!(rows[1].text, "aX");
        let v = t.version();
        t.resize(10, 40);
        assert_eq!(t.size(), (10, 40));
        assert!(t.version() > v);
    }

    #[test]
    fn scrollback_is_bounded_and_returns_to_live() {
        let mut t = Term::new(2, 10);
        for _ in 0..(SCROLLBACK + 50) {
            t.feed(b"line\r\n");
        }
        t.scroll(5);
        assert_eq!(t.scrollback(), 5);
        t.scroll(SCROLLBACK as i32 * 2);
        assert!(t.scrollback() <= SCROLLBACK);
        t.scroll_to_live();
        assert_eq!(t.scrollback(), 0);
        assert_eq!(Itoa([0; 8], 0).format(1234), "1234");
    }
}

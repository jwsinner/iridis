//! Keys in Vim notation (`<C-h>`, `<Esc>`, `<leader>ff`, `jk`): parsing, printing, and the
//! conversion from a GPUI keystroke (ADR 0671).
//!
//! A printable key is its character with Shift already applied (`A`, `?`), so `<S-a>` and
//! `A` are the same key. Special keys keep a Shift flag (`<S-Tab>`). Ctrl, Alt (Meta) and
//! Cmd are flags on every key; `<C-[>` is Esc, as in a terminal.

use std::fmt;

/// What was pressed, without modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Code {
    /// A character (Shift applied).
    Char(char),
    Esc,
    Enter,
    Tab,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    /// A function key, `F1`..`F24`.
    F(u8),
}

/// One key press: a code and its modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub code: Code,
    pub ctrl: bool,
    pub alt: bool,
    pub cmd: bool,
    /// Shift, for keys that are not characters (`<S-Tab>`, `<S-Up>`).
    pub shift: bool,
}

impl Key {
    /// A plain character.
    pub const fn ch(c: char) -> Key {
        Key {
            code: Code::Char(c),
            ctrl: false,
            alt: false,
            cmd: false,
            shift: false,
        }
    }

    /// A special key without modifiers.
    pub const fn special(code: Code) -> Key {
        Key {
            code,
            ctrl: false,
            alt: false,
            cmd: false,
            shift: false,
        }
    }

    /// `Ctrl` + a character.
    pub const fn ctrl(c: char) -> Key {
        Key {
            code: Code::Char(c),
            ctrl: true,
            alt: false,
            cmd: false,
            shift: false,
        }
    }

    pub const ESC: Key = Key::special(Code::Esc);
    pub const ENTER: Key = Key::special(Code::Enter);

    /// The character of a key without Ctrl, Alt or Cmd.
    pub fn char(self) -> Option<char> {
        match self.code {
            Code::Char(c) if !self.ctrl && !self.alt && !self.cmd => Some(c),
            _ => None,
        }
    }

    /// Esc and `<C-[>` (Ctrl-C stays the IDE's copy).
    pub fn is_escape(self) -> bool {
        self == Key::ESC || self == Key::ctrl('[')
    }

    /// The key from a GPUI keystroke: `key` (`a`, `escape`, `space`, `f5`), the typed
    /// character `key_char` (Shift and the keyboard layout applied) and the modifiers.
    pub fn from_gpui(key: &str, key_char: Option<&str>, m: Mods) -> Option<Key> {
        Self::from_gpui_on(ide_term::keys::KeyOs::CURRENT, key, key_char, m)
    }

    /// [`Key::from_gpui`] for keystrokes as `os` reports them.
    pub fn from_gpui_on(
        os: ide_term::keys::KeyOs,
        key: &str,
        key_char: Option<&str>,
        m: Mods,
    ) -> Option<Key> {
        let mut k = Key {
            code: Code::Esc,
            ctrl: m.ctrl,
            alt: m.alt,
            cmd: m.cmd,
            shift: false,
        };
        let special = match key {
            "escape" => Some(Code::Esc),
            "enter" => Some(Code::Enter),
            "tab" => Some(Code::Tab),
            "backspace" => Some(Code::Backspace),
            "delete" => Some(Code::Delete),
            "up" => Some(Code::Up),
            "down" => Some(Code::Down),
            "left" => Some(Code::Left),
            "right" => Some(Code::Right),
            "home" => Some(Code::Home),
            "end" => Some(Code::End),
            "pageup" => Some(Code::PageUp),
            "pagedown" => Some(Code::PageDown),
            "insert" => Some(Code::Insert),
            "space" => Some(Code::Char(' ')),
            _ => None,
        };
        if let Some(code) = special {
            k.code = code;
            k.shift = m.shift && !matches!(code, Code::Char(_));
            if code == Code::Char(' ') && m.shift {
                k.shift = false;
            }
            return Some(k);
        }
        if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
            && (1..=24).contains(&n)
        {
            k.code = Code::F(n);
            k.shift = m.shift;
            return Some(k);
        }
        // Modifier keys alone are not keys.
        if matches!(
            key,
            "shift" | "control" | "alt" | "platform" | "function" | "capslock"
        ) {
            return None;
        }
        // A character the layout made with Option (macOS) or AltGr (Windows reports it as
        // Ctrl+Alt) is that character: `{` on a German Mac is Option+8, `@` on a German PC
        // AltGr+Q (VIM-03, ADR 1132).
        if let Some(c) = composed_on(os, key, key_char, m) {
            return Some(Key::ch(c));
        }
        let meta_char = key_char
            .filter(|_| m.alt && !m.ctrl && !m.cmd)
            .and_then(|t| {
                let mut it = t.chars();
                let c = it.next()?;
                (it.next().is_none() && !c.is_control() && c != ' ').then_some(c)
            });
        let c = if let Some(c) = meta_char {
            // Alt as Meta: the shifted character it typed, `<M-*>` for Alt+Shift+8.
            c
        } else if m.ctrl || m.alt || m.cmd {
            // `ctrl-a` comes with key "a"; Shift with Ctrl gives the upper case letter.
            let mut it = key.chars();
            let c = it.next()?;
            if it.next().is_some() {
                return None;
            }
            if m.shift { c.to_ascii_uppercase() } else { c }
        } else {
            let typed = key_char.unwrap_or(key);
            let mut it = typed.chars();
            let c = it.next()?;
            if it.next().is_some() {
                return None;
            }
            c
        };
        k.code = Code::Char(c);
        Some(k)
    }
}

/// The character a keyboard layout composed with Option (macOS) or AltGr (Windows, where
/// GPUI reports it as Ctrl+Alt), if the keystroke is one ([`ide_term::keys::composed_char`],
/// shared with the terminal). That is Vim's behaviour with `'macmeta'` off, its default
/// (`:help 'macmeta'`): Option keys are interpreted by the keyboard layout and arrive as
/// the characters they type. Alt used as Meta (Alt+j on Linux and Windows: key "j",
/// `key_char` "j") stays `<M-j>` (ADR 1132).
/// Keystrokes as `os` reports them (Windows Alt alone is Meta: ADR 1197).
fn composed_on(
    os: ide_term::keys::KeyOs,
    key: &str,
    key_char: Option<&str>,
    m: Mods,
) -> Option<char> {
    ide_term::keys::composed_char_on(
        os,
        key,
        key_char,
        ide_term::keys::Mods {
            ctrl: m.ctrl,
            alt: m.alt,
            shift: m.shift,
            platform: m.cmd,
        },
    )
}

/// Modifier flags (a plain copy of GPUI's, so this module stays free of GPUI).
#[derive(Clone, Copy, Debug, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
}

/// The name of a special key in `<...>` notation.
fn code_name(code: Code) -> Option<String> {
    Some(
        match code {
            Code::Esc => "Esc",
            Code::Enter => "CR",
            Code::Tab => "Tab",
            Code::Backspace => "BS",
            Code::Delete => "Del",
            Code::Up => "Up",
            Code::Down => "Down",
            Code::Left => "Left",
            Code::Right => "Right",
            Code::Home => "Home",
            Code::End => "End",
            Code::PageUp => "PageUp",
            Code::PageDown => "PageDown",
            Code::Insert => "Insert",
            Code::F(n) => return Some(format!("F{n}")),
            Code::Char(' ') => "Space",
            Code::Char('<') => "lt",
            Code::Char('|') => "Bar",
            Code::Char('\\') => "Bslash",
            Code::Char(_) => return None,
        }
        .to_owned(),
    )
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let plain = !self.ctrl && !self.alt && !self.cmd && !self.shift;
        match (self.code, plain) {
            (Code::Char(c), true) if c != '<' && c != ' ' => write!(f, "{c}"),
            (code, _) => {
                f.write_str("<")?;
                if self.ctrl {
                    f.write_str("C-")?;
                }
                if self.alt {
                    f.write_str("M-")?;
                }
                if self.cmd {
                    f.write_str("D-")?;
                }
                if self.shift {
                    f.write_str("S-")?;
                }
                match (code, code_name(code)) {
                    (Code::Char(c), None) => write!(f, "{c}")?,
                    (Code::Char(' '), Some(_)) if !plain => f.write_str("Space")?,
                    (_, Some(n)) => f.write_str(&n)?,
                    (_, None) => {}
                }
                f.write_str(">")
            }
        }
    }
}

/// Keys as Vim notation (`<C-w>h`).
pub fn to_notation(keys: &[Key]) -> String {
    let mut s = String::new();
    for k in keys {
        s.push_str(&k.to_string());
    }
    s
}

/// Parses Vim key notation. `leader` replaces `<leader>` (and `<localleader>`). Unknown
/// `<...>` names are taken literally, as Vim does.
pub fn parse(s: &str, leader: Key) -> Result<Vec<Key>, String> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '<'
            && let Some(len) = chars[i + 1..].iter().position(|&c| c == '>')
            && len > 0
        {
            let name: String = chars[i + 1..i + 1 + len].iter().collect();
            if let Some(k) = parse_name(&name, leader) {
                out.extend(k);
                i += len + 2;
                continue;
            }
        }
        out.push(Key::ch(c));
        i += 1;
    }
    Ok(out)
}

/// One `<...>` name, or `None` when it is not a key name (then `<` is literal).
fn parse_name(name: &str, leader: Key) -> Option<Vec<Key>> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "leader" | "localleader" => return Some(vec![leader]),
        "nop" => return Some(Vec::new()),
        _ => {}
    }
    let mut k = Key::ch(' ');
    let mut rest = name;
    loop {
        let b = rest.as_bytes();
        if b.len() > 2 && b[1] == b'-' {
            match b[0].to_ascii_lowercase() {
                b'c' => k.ctrl = true,
                b'm' | b'a' => k.alt = true,
                b'd' => k.cmd = true,
                b's' => k.shift = true,
                _ => return None,
            }
            rest = &rest[2..];
        } else {
            break;
        }
    }
    let code = match rest.to_ascii_lowercase().as_str() {
        "esc" => Code::Esc,
        "cr" | "enter" | "return" => Code::Enter,
        "tab" => Code::Tab,
        "bs" | "backspace" => Code::Backspace,
        "del" | "delete" => Code::Delete,
        "up" => Code::Up,
        "down" => Code::Down,
        "left" => Code::Left,
        "right" => Code::Right,
        "home" => Code::Home,
        "end" => Code::End,
        "pageup" => Code::PageUp,
        "pagedown" => Code::PageDown,
        "insert" => Code::Insert,
        "space" => Code::Char(' '),
        "lt" => Code::Char('<'),
        "bar" => Code::Char('|'),
        "bslash" => Code::Char('\\'),
        f if f.starts_with('f') && f.len() > 1 && f[1..].parse::<u8>().is_ok() => {
            Code::F(f[1..].parse().ok()?)
        }
        _ => {
            let mut it = rest.chars();
            let c = it.next()?;
            if it.next().is_some() {
                return None;
            }
            Code::Char(c)
        }
    };
    if let Code::Char(c) = code {
        // `<S-a>` is `A`; `<C-A>` is `<C-a>` (Vim cannot tell them apart either).
        if k.shift {
            k.shift = false;
            k.code = Code::Char(c.to_ascii_uppercase());
        } else if k.ctrl && c.is_ascii_uppercase() {
            k.code = Code::Char(c.to_ascii_lowercase());
        } else {
            k.code = Code::Char(c);
        }
        if k.ctrl && k.code == Code::Char('[') && !k.alt && !k.cmd {
            return Some(vec![Key::ESC]);
        }
    } else {
        k.code = code;
    }
    if !k.ctrl && !k.alt && !k.cmd && !k.shift && matches!(k.code, Code::Char(_)) {
        return Some(vec![k]);
    }
    Some(vec![k])
}

#[cfg(test)]
mod tests {
    use super::{Code, Key, Mods, parse, to_notation};

    const SPACE: Key = Key::ch(' ');

    #[test]
    fn parses_and_prints_notation() {
        let k = parse("<leader>ff", SPACE).unwrap();
        assert_eq!(k, vec![SPACE, Key::ch('f'), Key::ch('f')]);
        let k = parse("<C-w>h", SPACE).unwrap();
        assert_eq!(k, vec![Key::ctrl('w'), Key::ch('h')]);
        assert_eq!(to_notation(&k), "<C-w>h");
        assert_eq!(parse("<C-[>", SPACE).unwrap(), vec![Key::ESC]);
        assert_eq!(parse("<S-a>", SPACE).unwrap(), vec![Key::ch('A')]);
        assert_eq!(
            parse("<lt>x", SPACE).unwrap(),
            vec![Key::ch('<'), Key::ch('x')]
        );
        assert_eq!(parse("a<b", SPACE).unwrap().len(), 3, "a lone < is literal");
        let st = parse("<S-Tab>", SPACE).unwrap()[0];
        assert!(st.shift && st.code == Code::Tab);
        assert_eq!(to_notation(&[st]), "<S-Tab>");
        assert_eq!(to_notation(&[SPACE]), "<Space>");
        assert_eq!(
            to_notation(&parse("<Esc><CR><BS>", SPACE).unwrap()),
            "<Esc><CR><BS>"
        );
        assert!(parse("<Nop>", SPACE).unwrap().is_empty());
    }

    #[test]
    fn converts_gpui_keystrokes() {
        let m = Mods::default();
        assert_eq!(Key::from_gpui("a", Some("a"), m), Some(Key::ch('a')));
        let shift = Mods { shift: true, ..m };
        assert_eq!(Key::from_gpui("a", Some("A"), shift), Some(Key::ch('A')));
        assert_eq!(Key::from_gpui("4", Some("$"), shift), Some(Key::ch('$')));
        let ctrl = Mods { ctrl: true, ..m };
        assert_eq!(Key::from_gpui("d", None, ctrl), Some(Key::ctrl('d')));
        assert_eq!(Key::from_gpui("escape", None, m), Some(Key::ESC));
        assert_eq!(Key::from_gpui("space", Some(" "), m), Some(SPACE));
        assert_eq!(Key::from_gpui("shift", None, shift), None);
        assert_eq!(
            Key::from_gpui("f5", None, m),
            Some(Key::special(Code::F(5)))
        );
        assert!(Key::from_gpui("[", None, ctrl).unwrap().is_escape());
    }

    /// VIM-03, VSC-09, JB-09 (ADR 1132): a character typed with Option (macOS) or AltGr
    /// (Windows: Ctrl+Alt) is that character, not Alt plus the base key, so `f{`, `di[`,
    /// `@a`, `"|`-style commands and `~` work on non-US layouts. The keystrokes are built as
    /// GPUI's platform code builds them (see the terminal's matching test in `ide-term`).
    /// Alt used as Meta, and real Ctrl+Alt chords with no character, keep their modifiers.
    #[test]
    fn option_and_altgr_characters_are_characters() {
        use ide_term::keys::KeyOs;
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
        let none = Mods::default();
        let cases: &[(&str, &str, Option<&str>, Mods, char)] = &[
            ("mac German {", "8", Some("{"), alt, '{'),
            ("mac German [", "5", Some("["), alt, '['),
            ("mac German @", "l", Some("@"), alt, '@'),
            ("mac German |", "7", Some("|"), alt, '|'),
            ("mac German \\", "/", Some("\\"), alt, '\\'),
            ("mac German ~", "n", Some("~"), alt, '~'),
            ("mac French [", "(", Some("["), alt_shift, '['),
            ("mac ABC Extended", "e", Some("ē"), alt, 'ē'),
            ("win German @", "q", Some("@"), altgr, '@'),
            ("win German {", "7", Some("{"), altgr, '{'),
            ("win German ]", "9", Some("]"), altgr, ']'),
            ("win German \\", "ß", Some("\\"), altgr, '\\'),
            ("win French @", "à", Some("@"), altgr, '@'),
            ("win French ~", "é", Some("~"), altgr, '~'),
            ("win Swiss [", "ü", Some("["), altgr, '['),
            ("win Polish ł", "l", Some("ł"), altgr, 'ł'),
            (
                "linux German @ (AltGr is no modifier)",
                "@",
                Some("@"),
                none,
                '@',
            ),
            (
                "US-International after a dead key and space",
                "^",
                Some("^"),
                none,
                '^',
            ),
        ];
        for (name, key, key_char, m, want) in cases {
            let os = match name.split(' ').next() {
                Some("mac") => KeyOs::Mac,
                Some("win") => KeyOs::Windows,
                _ => KeyOs::Linux,
            };
            assert_eq!(
                Key::from_gpui_on(os, key, *key_char, *m),
                Some(Key::ch(*want)),
                "{name}"
            );
        }
        for os in [KeyOs::Windows, KeyOs::Linux] {
            // Meta stays Meta.
            let mj = Key::from_gpui_on(os, "j", Some("j"), alt).unwrap();
            assert!(mj.alt && mj.code == Code::Char('j'), "{mj}");
            assert_eq!(to_notation(&[mj]), "<M-j>");
            // Alt+Shift+8 on a US layout is Meta on the shifted key (hardening R, ADR 1197).
            let star = Key::from_gpui_on(os, "8", Some("*"), alt_shift).unwrap();
            assert_eq!(to_notation(&[star]), "<M-*>", "{os:?}");
            // So `nmap <M-*> …` in keymap.txt matches it.
            assert_eq!(parse("<M-*>", Key::ch(' ')).unwrap(), vec![star], "{os:?}");
        }
        // A Ctrl+Alt chord with no character keeps both.
        let ca = Key::from_gpui_on(KeyOs::Windows, "q", None, altgr).unwrap();
        assert!(ca.ctrl && ca.alt);
        // Cmd chords are never characters.
        let cmd_alt = Mods { cmd: true, ..alt };
        assert!(Key::from_gpui("8", Some("{"), cmd_alt).unwrap().cmd);
    }
}

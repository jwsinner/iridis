//! Registers (`:help registers`): unnamed, `0` (last yank), `1`–`9` (deletes of a line or
//! more, shifted), `-` (small deletes), `a`–`z` (`A`–`Z` append), `_` (black hole), `+` and
//! `*` (the system clipboard), and the read-only `.` `/` `:`.
//!
//! With `clipboard=unnamedplus` (on by default, as in LazyVim) the unnamed register is the
//! system clipboard: yanks and deletes also write it, and puts read it.

/// How a register's text is put.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegKind {
    Charwise,
    /// Whole lines; the text ends with a line break.
    Linewise,
    /// A block: one entry per line, `\n`-separated.
    Blockwise,
}

/// A register's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reg {
    pub text: String,
    pub kind: RegKind,
}

/// The registers. The clipboard ones are not stored here: writes become an effect and
/// reads ask the editor.
#[derive(Default)]
pub struct Registers {
    unnamed: Option<Reg>,
    yank: Option<Reg>,
    numbered: [Option<Reg>; 9],
    small: Option<Reg>,
    named: [Option<Reg>; 26],
    /// The last inserted text (`.`).
    pub last_insert: String,
    /// The last search pattern (`/`).
    pub last_search: String,
    /// The last command line (`:`).
    pub last_cmd: String,
    /// What was last written to the clipboard (to keep its kind when read back).
    clip_written: Option<Reg>,
}

/// Why text went to a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Yank,
    Delete,
}

impl Registers {
    /// Whether `c` names a register (`"c`).
    pub fn valid(c: char) -> bool {
        c.is_ascii_alphanumeric() || matches!(c, '"' | '-' | '_' | '+' | '*' | '.' | '/' | ':')
    }

    /// Stores `reg` in `name` (`None`: the unnamed register) for a yank or a delete.
    /// Returns the text for the clipboard when it should be written there.
    pub fn store(
        &mut self,
        name: Option<char>,
        reg: Reg,
        why: Why,
        unnamedplus: bool,
    ) -> Option<String> {
        match name {
            Some('_') => return None,
            Some('+' | '*') => {
                self.unnamed = Some(reg.clone());
                self.clip_written = Some(reg.clone());
                return Some(reg.text);
            }
            Some(c @ 'a'..='z') => {
                self.named[(c as u8 - b'a') as usize] = Some(reg.clone());
            }
            Some(c @ 'A'..='Z') => {
                let slot = &mut self.named[(c.to_ascii_lowercase() as u8 - b'a') as usize];
                match slot {
                    Some(old) => {
                        if reg.kind == RegKind::Linewise && old.kind != RegKind::Linewise {
                            old.text.push('\n');
                            old.kind = RegKind::Linewise;
                        }
                        old.text.push_str(&reg.text);
                    }
                    None => *slot = Some(reg.clone()),
                }
                let merged = slot.clone();
                self.unnamed = merged;
                return None;
            }
            _ => match why {
                Why::Yank => self.yank = Some(reg.clone()),
                Why::Delete => {
                    if reg.kind == RegKind::Linewise || reg.text.contains('\n') {
                        self.numbered.rotate_right(1);
                        self.numbered[0] = Some(reg.clone());
                    } else {
                        self.small = Some(reg.clone());
                    }
                }
            },
        }
        self.unnamed = Some(reg.clone());
        if unnamedplus && name.is_none() {
            self.clip_written = Some(reg.clone());
            return Some(reg.text);
        }
        None
    }

    /// The content of `name` (`None`: the unnamed register). `clipboard` reads the system
    /// clipboard (only called for `+`, `*`, or the unnamed register with `unnamedplus`).
    pub fn get(
        &self,
        name: Option<char>,
        unnamedplus: bool,
        clipboard: &dyn Fn() -> Option<String>,
    ) -> Option<Reg> {
        let clip = || {
            let text = clipboard()?;
            if let Some(w) = &self.clip_written
                && w.text == text
            {
                return Some(w.clone());
            }
            let kind = if text.ends_with('\n') {
                RegKind::Linewise
            } else {
                RegKind::Charwise
            };
            Some(Reg { text, kind })
        };
        match name {
            None | Some('"') if unnamedplus => clip().or_else(|| self.unnamed.clone()),
            None | Some('"') => self.unnamed.clone(),
            Some('+' | '*') => clip(),
            Some('0') => self.yank.clone(),
            Some(c @ '1'..='9') => self.numbered[(c as u8 - b'1') as usize].clone(),
            Some('-') => self.small.clone(),
            Some(c @ 'a'..='z') => self.named[(c as u8 - b'a') as usize].clone(),
            Some(c @ 'A'..='Z') => {
                self.named[(c.to_ascii_lowercase() as u8 - b'a') as usize].clone()
            }
            Some('.') => Some(Reg {
                text: self.last_insert.clone(),
                kind: RegKind::Charwise,
            }),
            Some('/') => Some(Reg {
                text: self.last_search.clone(),
                kind: RegKind::Charwise,
            }),
            Some(':') => Some(Reg {
                text: self.last_cmd.clone(),
                kind: RegKind::Charwise,
            }),
            _ => None,
        }
    }

    /// Sets a named register's text directly (a recorded macro).
    pub fn set_named(&mut self, c: char, text: String) {
        let reg = Reg {
            text,
            kind: RegKind::Charwise,
        };
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() {
            self.named[(c as u8 - b'a') as usize] = Some(reg);
        }
    }

    /// Every non-empty register, for `:registers`.
    pub fn list(&self) -> Vec<(char, String)> {
        let mut out = Vec::new();
        let mut push = |c: char, r: &Option<Reg>| {
            if let Some(r) = r {
                out.push((c, r.text.clone()));
            }
        };
        push('"', &self.unnamed);
        push('0', &self.yank);
        for (i, r) in self.numbered.iter().enumerate() {
            push((b'1' + i as u8) as char, r);
        }
        push('-', &self.small);
        for (i, r) in self.named.iter().enumerate() {
            push((b'a' + i as u8) as char, r);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{Reg, RegKind, Registers, Why};

    fn r(t: &str, k: RegKind) -> Reg {
        Reg {
            text: t.into(),
            kind: k,
        }
    }

    #[test]
    fn numbered_small_named_and_append() {
        let mut regs = Registers::default();
        let none = || None;
        regs.store(None, r("a\n", RegKind::Linewise), Why::Delete, false);
        regs.store(None, r("b\n", RegKind::Linewise), Why::Delete, false);
        regs.store(None, r("w", RegKind::Charwise), Why::Delete, false);
        assert_eq!(regs.get(Some('1'), false, &none).unwrap().text, "b\n");
        assert_eq!(regs.get(Some('2'), false, &none).unwrap().text, "a\n");
        assert_eq!(regs.get(Some('-'), false, &none).unwrap().text, "w");
        regs.store(Some('a'), r("x", RegKind::Charwise), Why::Yank, false);
        regs.store(Some('A'), r("y", RegKind::Charwise), Why::Yank, false);
        assert_eq!(regs.get(Some('a'), false, &none).unwrap().text, "xy");
        assert_eq!(
            regs.store(Some('_'), r("z", RegKind::Charwise), Why::Delete, true),
            None
        );
        assert_eq!(regs.get(None, false, &none).unwrap().text, "xy");
    }

    #[test]
    fn unnamedplus_writes_and_reads_the_clipboard() {
        let mut regs = Registers::default();
        let out = regs.store(None, r("l\n", RegKind::Linewise), Why::Yank, true);
        assert_eq!(out.as_deref(), Some("l\n"));
        let clip = || Some("l\n".to_owned());
        assert_eq!(regs.get(None, true, &clip).unwrap().kind, RegKind::Linewise);
        let other = || Some("from elsewhere".to_owned());
        let got = regs.get(None, true, &other).unwrap();
        assert_eq!(
            (got.text.as_str(), got.kind),
            ("from elsewhere", RegKind::Charwise)
        );
    }
}

//! Program output as clean lines: ANSI and OSC escapes dropped across chunk boundaries, a
//! lone carriage return rewriting its line, tabs as four spaces (the console's rules, ADR
//! 0342), so lines compare equal to what the console shows.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Lex {
    #[default]
    Text,
    Escape,
    Csi,
    Osc,
    OscEscape,
}

/// Splits bytes into clean lines (any chunking). Complete lines are handed out by
/// [`push`](Self::push); [`finish`](Self::finish) gives the open last line.
#[derive(Debug, Default)]
pub struct Splitter {
    esc: Lex,
    carry: Vec<u8>,
    line: String,
    cr: bool,
}

impl Splitter {
    /// A splitter at the start of a stream.
    pub fn new() -> Splitter {
        Splitter::default()
    }

    /// Feeds `bytes`; calls `out` with each completed line (without its line break).
    pub fn push(&mut self, bytes: &[u8], mut out: impl FnMut(&str)) {
        let mut clean = std::mem::take(&mut self.carry);
        for &b in bytes {
            match self.esc {
                Lex::Text => match b {
                    0x1b => self.esc = Lex::Escape,
                    _ => clean.push(b),
                },
                Lex::Escape => {
                    self.esc = match b {
                        b'[' => Lex::Csi,
                        b']' => Lex::Osc,
                        _ => Lex::Text,
                    }
                }
                Lex::Csi => {
                    if (0x40..=0x7e).contains(&b) {
                        self.esc = Lex::Text;
                    }
                }
                Lex::Osc => match b {
                    0x07 => self.esc = Lex::Text,
                    0x1b => self.esc = Lex::OscEscape,
                    _ => {}
                },
                Lex::OscEscape => self.esc = if b == b'\\' { Lex::Text } else { Lex::Osc },
            }
        }
        let valid = match std::str::from_utf8(&clean) {
            Ok(_) => clean.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => clean.len(),
        };
        self.carry.extend_from_slice(&clean[valid..]);
        clean.truncate(valid);
        let s = String::from_utf8_lossy(&clean);
        for ch in s.chars() {
            if self.cr {
                self.cr = false;
                if ch != '\n' {
                    self.line.clear();
                }
            }
            match ch {
                '\r' => self.cr = true,
                '\n' => {
                    out(&self.line);
                    self.line.clear();
                }
                '\t' => self.line.push_str("    "),
                c if c.is_control() => {}
                c => self.line.push(c),
            }
        }
    }

    /// The open last line (no line break yet), if any text is in it.
    pub fn open_line(&self) -> &str {
        &self.line
    }

    /// Ends the stream: the open line, if not empty.
    pub fn finish(&mut self) -> Option<String> {
        let l = std::mem::take(&mut self.line);
        (!l.is_empty()).then_some(l)
    }
}

/// `bytes` (a whole capture, pasted text, a job's output) as clean lines; a last line
/// without a line break is included.
pub fn lines(bytes: &[u8]) -> Vec<String> {
    let mut s = Splitter::new();
    let mut out = Vec::new();
    s.push(bytes, |l| out.push(l.to_owned()));
    out.extend(s.finish());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_chunks() {
        let mut s = Splitter::new();
        let mut got = Vec::new();
        s.push(b"\x1b[90m\xe2\x86", |l| got.push(l.to_owned()));
        s.push(b"\xb3 at\x1b[0m\r\n50%\r100%\tx\n", |l| {
            got.push(l.to_owned())
        });
        assert_eq!(got, ["↳ at", "100%    x"]);
        assert_eq!(lines(b"a\nb"), ["a", "b"]);
    }
}

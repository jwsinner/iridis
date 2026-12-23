//! The console of a pipe-mode run (`mix run --no-halt`, `mix phx.server`): its stdout and
//! stderr as lines, appended on the reader threads and drawn by a virtualized list.
//!
//! Appending costs what arrived (no re-split of the whole buffer); ANSI escapes are dropped
//! (Logger colours) with a state machine that survives chunk boundaries; a carriage return
//! without a line feed rewrites the current line (progress output). The text is bounded by
//! [`LOG_CAP`]: past it the oldest half is dropped and counted.

/// Bytes of console text kept per run.
pub const LOG_CAP: usize = 4 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Lex {
    #[default]
    Text,
    /// After ESC.
    Escape,
    /// In `ESC [ …` until the final byte.
    Csi,
    /// In `ESC ] …` until BEL or ST.
    Osc,
    /// ESC seen inside an OSC (ST is `ESC \`).
    OscEscape,
}

/// See the module docs.
#[derive(Debug, Default)]
pub struct LogBuf {
    text: String,
    /// Start of each line in `text` (the last one is the open line).
    starts: Vec<u32>,
    esc: Lex,
    /// An incomplete UTF-8 sequence from the end of the last chunk.
    carry: Vec<u8>,
    /// A `\r` was seen: the next byte decides between CRLF and a line rewrite.
    cr: bool,
    dropped_lines: u64,
    scratch: Vec<u8>,
}

impl LogBuf {
    /// An empty console.
    pub fn new() -> LogBuf {
        LogBuf {
            starts: vec![0],
            ..LogBuf::default()
        }
    }

    /// Lines dropped from the front (cap).
    pub fn dropped_lines(&self) -> u64 {
        self.dropped_lines
    }

    /// Lines, including a non-empty open last line.
    pub fn len(&self) -> usize {
        let open_empty = self
            .starts
            .last()
            .is_some_and(|&s| s as usize == self.text.len());
        self.starts.len() - usize::from(open_empty)
    }

    /// Lines ended by a line break (the readable view takes only those; O-01).
    pub fn complete(&self) -> usize {
        self.starts.len() - 1
    }

    /// The open last line (no line break yet; empty when none).
    pub fn open_line(&self) -> &str {
        let a = self.starts.last().map_or(0, |&s| s as usize);
        &self.text[a.min(self.text.len())..]
    }

    /// Line `i` (without its line break).
    pub fn line(&self, i: usize) -> &str {
        let Some(&a) = self.starts.get(i) else {
            return "";
        };
        let b = self
            .starts
            .get(i + 1)
            .map_or(self.text.len(), |&e| e as usize - 1);
        &self.text[a as usize..b.max(a as usize)]
    }

    /// The whole retained text.
    #[cfg(test)]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Appends program output (any chunking).
    pub fn push(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut clean = std::mem::take(&mut self.scratch);
        clean.clear();
        clean.append(&mut self.carry);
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
        // Keep an incomplete UTF-8 sequence for the next chunk.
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
                    // A lone CR: the line is rewritten from its start.
                    let open = *self.starts.last().unwrap_or(&0) as usize;
                    self.text.truncate(open);
                }
            }
            match ch {
                '\r' => self.cr = true,
                '\n' => {
                    self.text.push('\n');
                    self.starts.push(self.text.len() as u32);
                }
                '\t' => self.text.push_str("    "),
                c if c.is_control() => {}
                c => self.text.push(c),
            }
        }
        drop(s);
        self.scratch = clean;
        if self.text.len() > LOG_CAP {
            self.trim();
        }
    }

    fn trim(&mut self) {
        let half = self.text.len() / 2;
        let k = self
            .starts
            .iter()
            .position(|&s| s as usize >= half)
            .unwrap_or(self.starts.len() - 1);
        let cut = self.starts[k];
        self.text.drain(..cut as usize);
        self.starts.drain(..k);
        for s in &mut self.starts {
            *s -= cut;
        }
        self.dropped_lines += k as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_across_chunks_without_ansi() {
        let mut l = LogBuf::new();
        assert_eq!(l.len(), 0);
        l.push(b"\x1b[32m[info]\x1b");
        l.push(b"[0m Running ");
        l.push(&"héllo".as_bytes()[..2]);
        l.push(&"héllo".as_bytes()[2..]);
        l.push(b"\r\nsecond\n");
        assert_eq!(l.len(), 2);
        assert_eq!(l.line(0), "[info] Running héllo");
        assert_eq!(l.line(1), "second");
        l.push(b"open");
        assert_eq!(l.len(), 3);
        assert_eq!(l.line(2), "open");
        // Lone CR rewrites the open line; OSC titles are dropped.
        l.push(b"\r50%\r100%\x1b]0;title\x07\n");
        assert_eq!(l.line(2), "100%");
        assert_eq!(l.len(), 3);
    }

    #[test]
    fn capped_with_dropped_lines_counted() {
        let mut l = LogBuf::new();
        let line = [b'x'; 1023];
        for _ in 0..(LOG_CAP / 1024 + 10) {
            l.push(&line);
            l.push(b"\n");
        }
        assert!(l.text().len() <= LOG_CAP);
        assert!(l.dropped_lines() > 0);
        assert_eq!(l.line(0).len(), 1023);
        assert_eq!(l.line(l.len() - 1).len(), 1023);
    }
}

//! The console of a pipe-mode run (`mix run --no-halt`, `mix phx.server`): its stdout and
//! stderr as lines, appended on the reader threads and drawn by a virtualized list.
//!
//! Appending costs what arrived (no re-split of the whole buffer); ANSI escapes are dropped
//! (Logger colours) with a state machine that survives chunk boundaries; a carriage return
//! without a line feed rewrites the current line (progress output), and so do the
//! redraws of multi-line progress: cursor up (`ESC [ n A`, `ESC [ n F`) rewrites the lines
//! it moves over, column 1 (`ESC [ G`) and erase line (`ESC [ 2 K`) act as a carriage
//! return (JB-31, ADR 1142). The text is bounded by [`LOG_CAP`]: past it the oldest half
//! is dropped and counted; one line is bounded by [`LINE_CAP`] (a longer one continues on
//! the next).

/// Bytes of console text kept per run.
pub const LOG_CAP: usize = 4 << 20;

/// Longest line kept (bytes); a program that never ends its line continues on a new one.
pub const LINE_CAP: usize = 64 << 10;

/// Marks a cursor-up in the cleaned bytes (a raw SUB in the output is dropped).
const UP: u8 = 0x1a;

/// Most lines one cursor-up moves over.
const MAX_UP: u32 = 1024;

/// Height of the screen a redraw may reach, in lines: as in a terminal, the cursor stops at
/// the top of the screen, so a line further up than this is never rewritten.
const SCREEN: usize = 100;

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
    /// The numeric parameter of the CSI sequence being read.
    csi_n: u32,
    /// Index in `starts` of the top line of the screen: cursor-up stops there.
    top: usize,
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
                    UP => {}
                    _ => clean.push(b),
                },
                Lex::Escape => {
                    self.esc = match b {
                        b'[' => {
                            self.csi_n = 0;
                            Lex::Csi
                        }
                        b']' => Lex::Osc,
                        _ => Lex::Text,
                    }
                }
                Lex::Csi => match b {
                    b';' => self.csi_n = 0,
                    b'0'..=b'9' => {
                        self.csi_n = (self.csi_n * 10 + u32::from(b - b'0')).min(MAX_UP);
                    }
                    b'A' | b'F' => {
                        clean.extend(std::iter::repeat_n(UP, self.csi_n.max(1) as usize));
                        self.esc = Lex::Text;
                    }
                    b'G' => {
                        clean.push(b'\r');
                        self.esc = Lex::Text;
                    }
                    b'K' if self.csi_n == 2 => {
                        clean.push(b'\r');
                        self.esc = Lex::Text;
                    }
                    0x40..=0x7e => self.esc = Lex::Text,
                    _ => {}
                },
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
                '\n' => self.newline(),
                '\t' => self.text.push_str("    "),
                '\u{1a}' => self.cursor_up(),
                c if c.is_control() => {}
                c => self.text.push(c),
            }
        }
        drop(s);
        // Checked once per chunk, not per character: the open line is at most one chunk
        // past the cap before it is cut.
        self.cap_open_line();
        self.scratch = clean;
        if self.text.len() > LOG_CAP {
            self.trim();
        }
    }

    /// Cuts an open line longer than [`LINE_CAP`] into lines of at most that length (at a
    /// character boundary); the rest stays open.
    fn cap_open_line(&mut self) {
        loop {
            let open = *self.starts.last().unwrap_or(&0) as usize;
            if self.text.len() - open < LINE_CAP {
                return;
            }
            let mut at = open + LINE_CAP;
            while !self.text.is_char_boundary(at) {
                at -= 1;
            }
            self.text.insert(at, '\n');
            self.starts.push(at as u32 + 1);
            self.top = self.top.max(self.starts.len().saturating_sub(SCREEN));
        }
    }

    fn newline(&mut self) {
        self.text.push('\n');
        self.starts.push(self.text.len() as u32);
        self.top = self.top.max(self.starts.len().saturating_sub(SCREEN));
    }

    /// The cursor moves up a line: that line is rewritten from its start (the text below
    /// it, about to be redrawn, goes). At the top of the screen the cursor stays where it
    /// is and the open line is rewritten.
    fn cursor_up(&mut self) {
        if self.starts.len() <= self.top + 1 {
            let open = *self.starts.last().unwrap_or(&0) as usize;
            self.text.truncate(open);
            return;
        }
        self.starts.pop();
        let prev = *self.starts.last().unwrap_or(&0) as usize;
        self.text.truncate(prev);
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
        self.top = self.top.saturating_sub(k);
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

#[cfg(test)]
mod hardening_m {
    use super::*;

    /// JB-31: a program that never ends its line (progress dots, a binary dump) stays
    /// within the cap instead of growing one line without bound.
    #[test]
    fn an_endless_line_stays_bounded() {
        let mut l = LogBuf::new();
        let chunk = [b'.'; 64 << 10];
        for _ in 0..(LOG_CAP / chunk.len() * 3) {
            l.push(&chunk);
        }
        assert!(l.text().len() <= LOG_CAP, "{} bytes kept", l.text().len());
        assert!(l.open_line().len() <= LINE_CAP);
    }

    /// JB-31: multi-line progress that moves the cursor up and redraws (`ESC [ n A`, erase
    /// line, column 1) leaves the last frame, not one copy per redraw.
    #[test]
    fn cursor_up_redraws_replace_their_lines() {
        let mut l = LogBuf::new();
        l.push(b"Compiling\n");
        for i in 0..1000 {
            if i > 0 {
                l.push(b"\x1b[2A");
            }
            l.push(format!("\x1b[2Kdep a {i}%\n\x1b[2Kdep b {i}%\n").as_bytes());
        }
        l.push(b"\x1b[1Gdone\n");
        assert_eq!(l.len(), 4, "{:?}", l.text());
        assert_eq!(l.line(0), "Compiling");
        assert_eq!(l.line(1), "dep a 999%");
        assert_eq!(l.line(2), "dep b 999%");
        assert_eq!(l.line(3), "done");
        // Moving up past the first line stops there.
        l.push(b"\x1b[99Aagain\n");
        assert_eq!(l.line(0), "again");
        assert_eq!(l.len(), 1);
        // A raw SUB byte in the output is dropped, not taken as a cursor move.
        l.push(b"a\x1ab\n");
        assert_eq!(l.line(1), "ab");

        // As in a terminal, the cursor stops at the top of the screen: lines further up
        // are never rewritten, however often a program moves up.
        let mut l = LogBuf::new();
        for i in 0..500 {
            l.push(format!("line {i}\n").as_bytes());
        }
        for _ in 0..5 {
            l.push(b"\x1b[1000A");
        }
        l.push(b"top\n");
        assert_eq!(l.line(0), "line 0");
        // The screen is the open line and the SCREEN - 1 lines above it.
        let top = 500 + 1 - SCREEN;
        assert_eq!(l.line(top), "top");
        assert_eq!(l.line(top - 1), format!("line {}", top - 1));
        assert_eq!(l.len(), top + 1);
    }
}
